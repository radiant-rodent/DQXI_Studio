//! Game versions: work on the retail game or on a patched one (the English translation).
//! Port of `tools/game_version.py`.

use crate::paths::Shown;
use crate::program;
use crate::merge::Clash;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use capstone::arch::arm::ArchMode;
use capstone::prelude::*;
use flate2::read::{DeflateDecoder, GzDecoder};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::paths;
use crate::tools::ToolOut;

pub const ORIGINAL: &str = "original";
pub const EN_LABEL: &str = "AI-assisted English";
pub const BASE: u32 = 0x0010_0000;
const MOD_STASHED: [&str; 3] = ["romfs", "code", "edits"];
/// Folders of `build/` that belong to those edits, so to a version too.
const MOD_BUILD: [&str; 7] = ["text_edits", "npc_structure", "npc_conditions", "mod_tables", "table_edits", "script_edits", "edit_state"];
const PAD_SEGMENTS: [(&str, u32, usize); 3] = [
    ("text", 0x0072_403C, 4036),
    ("rodata", 0x0079_AA18, 1512),
    ("data", 0x007C_2D24, 732),
];

// --------------------------------------------------------------------------- small helpers

pub fn sha(data: &[u8]) -> String {
    let d = Sha256::digest(data);
    let mut s = String::with_capacity(64);
    for b in d {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

pub fn sha_file(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let mut f = fs::File::open(path).ok()?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let d = h.finalize();
    let mut s = String::with_capacity(64);
    for b in d {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    Some(s)
}

pub(crate) fn now_iso() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let h = rem / 3600;
    let m = (rem % 3600) / 60;
    let s = rem % 60;
    // Howard Hinnant's civil_from_days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}")
}

pub fn read_json(path: &Path) -> Option<Value> {
    let s = fs::read_to_string(path).ok()?;
    serde_json::from_str(&s).ok()
}

pub fn to_json_indent1(value: &Value) -> String {
    let mut buf = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    value.serialize(&mut ser).unwrap();
    String::from_utf8(buf).unwrap()
}

pub fn write_json_indent1(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_file_name(format!("{}.tmp", path.file_name().unwrap().to_string_lossy()));
    let mut text = to_json_indent1(value);
    text.push('\n');
    fs::write(&tmp, text.as_bytes()).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(())
}

fn versions_dir(root: &Path) -> PathBuf {
    root.join("versions")
}

fn store_dir(root: &Path) -> PathBuf {
    versions_dir(root).join("_store")
}

fn state_path(root: &Path) -> PathBuf {
    versions_dir(root).join("active.json")
}

fn sources_path(root: &Path) -> PathBuf {
    versions_dir(root).join("sources.json")
}

pub fn retail_code_path(root: &Path) -> PathBuf {
    root.join("original").join("exefs").join("code.decompressed.bin")
}

fn retail_code_z_path(root: &Path) -> PathBuf {
    root.join("original").join("exefs").join("code.bin")
}

pub fn blob_path(root: &Path, digest: &str) -> PathBuf {
    store_dir(root).join(&digest[..2]).join(digest)
}

pub fn put_blob(root: &Path, data: &[u8]) -> Result<String, String> {
    let digest = sha(data);
    let path = blob_path(root, &digest);
    if !path.is_file() {
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        // several threads may store the same content
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let tmp = path.with_extension(format!("{}.tmp", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        fs::write(&tmp, data).map_err(|e| e.to_string())?;
        if let Err(e) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            if !path.is_file() {
                return Err(e.to_string());
            }
        }
    }
    Ok(digest)
}

/// Whether the file holds exactly `data`; one of another size is not even opened.
fn is_content(path: &Path, data: &[u8]) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == data.len() as u64) && fs::read(path).is_ok_and(|b| b == data)
}

fn place(root: &Path, rel: &str, digest: Option<&str>) -> Result<(), String> {
    let dst = root.join(rel);
    match digest {
        None => {
            if dst.is_file() {
                fs::remove_file(&dst).map_err(|e| e.to_string())?;
            }
            Ok(())
        }
        Some(d) => {
            let src = blob_path(root, d);
            if !src.is_file() {
                return Err(format!("version store is missing blob {d} for {rel}"));
            }
            if let Some(p) = dst.parent() {
                fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            let tmp = dst.with_file_name(format!("{}.gvtmp", dst.file_name().unwrap().to_string_lossy()));
            fs::copy(&src, &tmp).map_err(|e| e.to_string())?;
            fs::rename(&tmp, &dst).map_err(|e| e.to_string())?;
            Ok(())
        }
    }
}

/// `work` for every item on all cores, results in order; `phase` is shown as the progress.
fn in_parallel<T: Sync, R: Send>(phase: &str, items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let done = AtomicUsize::new(0);
    set_progress(phase, 0, items.len());
    crate::extract::par_in_order(items, |item| {
        let r = work(item);
        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_multiple_of(64) {
            set_progress(phase, n, items.len());
        }
        r
    })
}

fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

// --------------------------------------------------------------------------- state

pub fn sources(root: &Path) -> Map<String, Value> {
    let translate = paths::translate(root);
    let mut cfg = Map::new();
    cfg.insert(
        "en".into(),
        json!({
            "label": EN_LABEL,
            "source": translate.join("docs").join("patch").join("DQXI_EN.dq11patch").to_string_lossy().into_owned(),
            "repo": translate.to_string_lossy().into_owned(),
        }),
    );
    cfg.insert(crate::wtt::NAME.into(), json!({"label": crate::wtt::LABEL}));
    if let Some(Value::Object(m)) = read_json(&sources_path(root)) {
        for (k, mut v) in m {
            if k == "en" && v["label"].as_str() == Some("English translation") {
                v["label"] = EN_LABEL.into(); // the name before there was a second English patch
            }
            cfg.insert(k, v);
        }
    }
    cfg
}

/// Who made a version's patch and how, shown wherever the version can be picked. `None` for the retail
/// game and for patches the user imported themself.
pub fn origin(name: &str) -> Option<&'static str> {
    match name {
        "en" => Some("Mostly AI-assisted translation, by radiant-rodent (the author of DQXI Studio)"),
        crate::wtt::NAME => Some("Made by human translators, no AI: the World Tree Translation team (not affiliated with DQXI Studio)"),
        _ => None,
    }
}

/// The same in two words, for a mark beside the name.
pub fn made_by(name: &str) -> Option<&'static str> {
    match name {
        "en" => Some("mostly AI"),
        crate::wtt::NAME => Some("human-made"),
        _ => None,
    }
}

pub fn manifest_path(root: &Path, name: &str) -> PathBuf {
    versions_dir(root).join(name).join("version.json")
}

pub fn load_manifest(root: &Path, name: &str) -> Result<Value, String> {
    if name == ORIGINAL {
        let mut m = match read_json(&manifest_path(root, ORIGINAL)) {
            Some(Value::Object(o)) => o,
            _ => Map::new(),
        };
        m.entry("name").or_insert_with(|| Value::String(ORIGINAL.into()));
        m.entry("label").or_insert_with(|| Value::String("Original (retail Japanese)".into()));
        m.entry("files").or_insert_with(|| Value::Object(Map::new()));
        return Ok(Value::Object(m));
    }
    read_json(&manifest_path(root, name))
        .ok_or_else(|| format!("version '{name}' is not imported (dqxi tool game_version import {name})"))
}

pub fn installed(root: &Path) -> Vec<String> {
    let mut names = vec![ORIGINAL.to_string()];
    let vdir = versions_dir(root);
    if let Ok(rd) = fs::read_dir(&vdir) {
        let mut found: Vec<String> = rd
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                if n != ORIGINAL && n != "_store" && e.path().join("version.json").is_file() {
                    Some(n)
                } else {
                    None
                }
            })
            .collect();
        found.sort();
        names.extend(found);
    }
    names
}

pub fn state(root: &Path) -> Map<String, Value> {
    let mut s = match read_json(&state_path(root)) {
        Some(Value::Object(o)) => o,
        _ => Map::new(),
    };
    s.entry("active").or_insert_with(|| Value::String(ORIGINAL.into()));
    s
}

pub fn active(root: &Path) -> String {
    if let Ok(env) = std::env::var("DQXI_GAME_VERSION")
        && !env.is_empty() {
            return env;
        }
    state(root)
        .get("active")
        .and_then(|v| v.as_str())
        .unwrap_or(ORIGINAL)
        .to_string()
}

pub fn code_path(root: &Path, name: Option<&str>) -> PathBuf {
    let owned;
    let n = match name {
        Some(s) => s,
        None => {
            owned = active(root);
            &owned
        }
    };
    if n == ORIGINAL {
        return retail_code_path(root);
    }
    let p = versions_dir(root).join(n).join("code").join("code.decompressed.bin");
    if p.is_file() { p } else { retail_code_path(root) }
}

pub fn code_changes(root: &Path, name: Option<&str>) -> Value {
    let owned;
    let n = match name {
        Some(s) => s,
        None => {
            owned = active(root);
            &owned
        }
    };
    if n == ORIGINAL {
        return Value::Object(Map::new());
    }
    read_json(&versions_dir(root).join(n).join("code_changes.json")).unwrap_or_else(|| Value::Object(Map::new()))
}

/// RomFS path (`"/a/b.pack"`) -> blob file holding the version's bytes (for exporters).
pub fn romfs_overrides(root: &Path, name: Option<&str>) -> BTreeMap<String, PathBuf> {
    let owned;
    let n = match name {
        Some(s) => s,
        None => {
            owned = active(root);
            &owned
        }
    };
    let mut out = BTreeMap::new();
    if n == ORIGINAL {
        return out;
    }
    let Ok(m) = load_manifest(root, n) else { return out };
    if let Some(files) = m.get("files").and_then(|v| v.as_object()) {
        for (rel, dig) in files {
            if let (Some(rest), Some(d)) = (rel.strip_prefix("game_data/romfs/"), dig.as_str()) {
                out.insert(format!("/{rest}"), blob_path(root, d));
            }
        }
    }
    out
}

// --------------------------------------------------------------------------- code helpers

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FuncEntry {
    pub address: u32,
    pub size: u32,
    pub name: String,
    pub mode: String,
    pub file: String,
    /// a named place, not a function
    #[serde(default)]
    pub place: bool,
}

/// The project's list of functions, with those it misses (`program::complete`) and with sizes that end where the next
/// one starts.
pub fn functions(root: &Path) -> Vec<FuncEntry> {
    let path = root.join("decomp").join("ghidra").join("functions_merged.jsonl");
    let mut out = Vec::new();

    if let Ok(text) = fs::read_to_string(&path) {
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            let Some(addr_s) = v.get("address").and_then(|x| x.as_str()) else { continue };
            let Ok(addr) = u32::from_str_radix(addr_s.trim_start_matches("0x").trim_start_matches("0X"), 16) else { continue };
            let size = v.get("size").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            let name = v
                .get("name")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .map(String::from)
                .unwrap_or_else(|| format!("func_{addr_s}"));
            let mode = v.get("mode").and_then(|x| x.as_str()).unwrap_or("arm").to_string();
            let file = v.get("file").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let place = v.get("symbol_type").is_some_and(|t| t == "label" || t == "data");
            out.push(FuncEntry { address: addr, size, name, mode, file, place });
        }
    }
    if let Ok(code) = fs::read(retail_code_path(root)) {
        let list: Vec<program::Func> = out.iter().filter(|f| !f.place).map(|f| program::Func { address: f.address, size: f.size, thumb: f.mode == "thumb" }).collect();
        let (all, found) = program::complete(&code, &list, program::TEXT_END);
        let at = |a: u32| all.binary_search_by_key(&a, |f| f.address).ok().map(|i| all[i]);
        let mut known = std::collections::HashSet::new();
        for f in &mut out {
            known.insert(f.address);
            if let Some(n) = at(f.address) {
                (f.size, f.place) = (n.size, false);
            }
        }
        out.extend(found.iter().filter(|a| !known.contains(a)).filter_map(|a| at(*a)).map(|f| FuncEntry { address: f.address, size: f.size, name: program::no_name(f.address), mode: if f.thumb { "thumb" } else { "arm" }.into(), file: String::new(), place: false }));
    }
    out.sort_by_key(|f| f.address);
    out
}

fn segment(addr: u32) -> &'static str {
    if addr < 0x0072_403C {
        "text"
    } else if addr < 0x0072_5000 {
        "text_tail"
    } else if addr < 0x0079_AA18 {
        "rodata"
    } else if addr < 0x0079_B000 {
        "rodata_tail"
    } else {
        "data"
    }
}

pub fn runs(a: &[u8], b: &[u8], gap: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let n = a.len().min(b.len());
    let mut i = 0usize;
    while i < n {
        if a[i] == b[i] {
            let j = i & !0xFFF;
            let end = (j + 0x1000).min(n);
            if a[j..end] == b[j..end] {
                i = end;
                continue;
            }
            i += 1;
            continue;
        }
        let s = i;
        let mut last = i;
        while i < n && i - last <= gap {
            if a[i] != b[i] {
                last = i;
            }
            i += 1;
        }
        out.push((s, last + 1));
    }
    out
}

pub fn disasm_range(code: &[u8], addr: u32, size: usize, mode: &str) -> Result<Vec<String>, String> {
    let cs = Capstone::new()
        .arm()
        .mode(if mode == "thumb" { ArchMode::Thumb } else { ArchMode::Arm })
        .build()
        .map_err(|e| e.to_string())?;
    let off = (addr.saturating_sub(BASE)) as usize;
    let end = (off + size).min(code.len());
    let blob = if off < end { &code[off..end] } else { &[] };
    let mut out = Vec::new();
    let mut pos = 0usize;
    let step = if mode == "thumb" { 2 } else { 4 };
    while pos < blob.len() {
        let mut got = false;
        if let Ok(insns) = cs.disasm_all(&blob[pos..], (addr as usize + pos) as u64) {
            for insn in insns.iter() {
                let bytes_hex: String = insn.bytes().iter().map(|b| format!("{b:02x}")).collect();
                let mn = insn.mnemonic().unwrap_or("");
                let op = insn.op_str().unwrap_or("");
                let line = format!("{:08X}  {:<8}  {} {}", insn.address(), bytes_hex, mn, op);
                out.push(line.trim_end().to_string());
                pos += insn.len();
                got = true;
            }
        }
        if pos < blob.len() {
            let wend = (pos + step).min(blob.len());
            let word = &blob[pos..wend];
            let bytes_hex: String = word.iter().map(|b| format!("{b:02x}")).collect();
            let mut val = 0u32;
            for (k, &b) in word.iter().enumerate() {
                val |= (b as u32) << (k * 8);
            }
            let width = word.len() * 2;
            out.push(format!("{:08X}  {:<8}  .word 0x{val:0width$X}", addr as usize + pos, bytes_hex));
            pos += step;
        }
        if !got && pos >= blob.len() {
            break;
        }
    }
    Ok(out)
}

// --------------------------------------------------------------------------- switching

fn manifest_file<'a>(m: &'a Value, rel: &str) -> Option<Option<&'a str>> {
    m.get("files")?
        .as_object()?
        .get(rel)
        .map(|v| v.as_str())
}

pub(crate) fn expected<'a>(rel: &str, name: &str, manifests: &'a HashMap<String, Value>) -> Option<&'a str> {
    if let Some(opt) = manifest_file(&manifests[name], rel) {
        return opt;
    }
    manifest_file(&manifests[ORIGINAL], rel).flatten()
}

/// What a running switch or import is doing, for a progress display: (phase, done, total).
/// `total` 0 means the phase has no count. The editor reads it each frame while the job runs.
static PROGRESS: std::sync::Mutex<Option<(String, usize, usize)>> = std::sync::Mutex::new(None);

pub fn progress() -> Option<(String, usize, usize)> {
    PROGRESS.lock().ok().and_then(|g| g.clone())
}

/// With `DQXI_TIMING` set, says on stderr how long each part took.
pub(crate) fn timing(part: &str) {
    static LAST: std::sync::Mutex<Option<(String, std::time::Instant)>> = std::sync::Mutex::new(None);
    if std::env::var_os("DQXI_TIMING").is_none() {
        return;
    }
    let Ok(mut last) = LAST.lock() else { return };
    if last.as_ref().is_some_and(|(p, _)| p == part) {
        return;
    }
    if let Some((p, t)) = last.replace((part.to_string(), std::time::Instant::now())) {
        eprintln!("[{:7.2}s] {p}", t.elapsed().as_secs_f64());
    }
}

fn set_progress(phase: &str, done: usize, total: usize) {
    timing(phase);
    if let Ok(mut g) = PROGRESS.lock() {
        *g = Some((phase.to_string(), done, total));
    }
}

/// Clears the progress slot when the job ends, whatever way it ends.
pub fn clear_progress() {
    if let Ok(mut g) = PROGRESS.lock() {
        *g = None;
    }
}

/// What a switch does with game files that were changed outside the editor.
#[derive(Clone, Copy, PartialEq)]
pub enum OnChange {
    Refuse,
    Overwrite,
    /// copies them to `versions/<name>/changed_by_hand/` first
    SetAside,
}

fn aside_dir(root: &Path, name: &str) -> PathBuf {
    versions_dir(root).join(name).join("changed_by_hand")
}

pub fn switch(root: &Path, target: &str, force: bool, quiet: bool) -> Result<(String, usize), String> {
    let on = if force { OnChange::Overwrite } else { OnChange::Refuse };
    switch_with(root, target, on, quiet).map(|(msg, n, _)| (msg, n))
}

/// Returns the message, the number of files swapped and the files that were set aside.
pub fn switch_with(root: &Path, target: &str, on: OnChange, quiet: bool) -> Result<(String, usize, Vec<String>), String> {
    let st = state(root);
    let there = active(root) == target && st.get("switching_to").is_none();
    let mut res = swap_files(root, target, on, quiet)?;
    if !there {
        res.0.insert_str(0, &renew_names(root, quiet));
    }
    Ok(res)
}

/// The name lists for the version in place; returns a warning when that failed.
fn renew_names(root: &Path, quiet: bool) -> String {
    match refresh_derived(root) {
        Err(e) if !quiet => format!("warning: not regenerated: {e}\n"),
        _ => String::new(),
    }
}

/// [`switch_with`] without the name lists, for an import: it puts another version in place at the end.
fn swap_files(root: &Path, target: &str, on: OnChange, quiet: bool) -> Result<(String, usize, Vec<String>), String> {
    let names = installed(root);
    if !names.iter().any(|n| n == target) {
        return Err(format!("unknown version '{target}'; installed: {}", names.join(", ")));
    }
    let st = state(root);
    let current = st.get("active").and_then(|v| v.as_str()).unwrap_or(ORIGINAL).to_string();
    let resuming = st.get("switching_to").and_then(|v| v.as_str()).map(String::from);

    let mut need: BTreeSet<String> = BTreeSet::new();
    need.insert(ORIGINAL.into());
    need.insert(current.clone());
    need.insert(target.into());
    if let Some(ref r) = resuming {
        need.insert(r.clone());
    }
    let mut manifests = HashMap::new();
    for n in need {
        manifests.insert(n.clone(), load_manifest(root, &n)?);
    }
    if current == target && resuming.is_none() {
        let msg = if quiet { String::new() } else { format!("already on '{target}'\n") };
        return Ok((msg, 0, Vec::new()));
    }

    let mut tracked: BTreeSet<String> = BTreeSet::new();
    for n in [ORIGINAL, current.as_str(), target] {
        if let Some(files) = manifests[n].get("files").and_then(|v| v.as_object()) {
            for k in files.keys() {
                tracked.insert(k.clone());
            }
        }
    }

    let tracked: Vec<String> = tracked.into_iter().collect();
    let have = in_parallel("Checking the game files", &tracked, |rel| sha_file(&root.join(rel)));
    let mut conflicts = Vec::new();
    for (rel, have) in tracked.iter().zip(&have) {
        let e_cur = expected(rel, &current, &manifests);
        let e_tgt = expected(rel, target, &manifests);
        let e_res = resuming.as_deref().map(|r| expected(rel, r, &manifests));
        let ok = have.as_deref() == e_cur
            || have.as_deref() == e_tgt
            || e_res.is_some_and(|r| have.as_deref() == r);
        if !ok {
            conflicts.push(rel.clone());
        }
    }
    let mut aside = Vec::new();
    if on == OnChange::SetAside {
        let stamp = now_iso().replace(':', "-");
        // a file that is gone is only put back
        for rel in conflicts.iter().filter(|rel| root.join(rel).is_file()) {
            let to = aside_dir(root, &current).join(&stamp).join(rel);
            fs::create_dir_all(to.parent().unwrap_or(root)).map_err(|e| e.to_string())?;
            fs::copy(root.join(rel), &to).map_err(|e| format!("{rel}: {e}"))?;
            aside.push(rel.clone());
        }
    }
    if !conflicts.is_empty() && on == OnChange::Refuse {
        let shown: Vec<&str> = conflicts.iter().take(40).map(String::as_str).collect();
        let more = if conflicts.len() > 40 {
            format!("\n  ... and {} more", conflicts.len() - 40)
        } else {
            String::new()
        };
        return Err(format!(
            "{} tracked file(s) were changed since version '{}' was put in place:\n  {}{}\nRegenerate them, put your edits in mod/, or rerun with --set-aside (keeps a copy) or --force (overwrites them).",
            conflicts.len(),
            current,
            shown.join("\n  "),
            more
        ));
    }

    let mut mid = st.clone();
    mid.insert("active".into(), Value::String(current.clone()));
    mid.insert("switching_to".into(), Value::String(target.into()));
    mid.insert("since".into(), Value::String(now_iso()));
    write_json_indent1(&state_path(root), &Value::Object(mid))?;

    let swap: Vec<(&String, Option<&str>)> = tracked
        .iter()
        .zip(&have)
        .filter_map(|(rel, have)| {
            let want = expected(rel, target, &manifests);
            (have.as_deref() != want).then_some((rel, want))
        })
        .collect();
    in_parallel("Swapping the game files", &swap, |(rel, want)| place(root, rel, *want)).into_iter().collect::<Result<Vec<()>, _>>()?;
    let changed = swap.len();
    set_progress("Swapping the mod workspace", 0, 0);
    swap_mod(root, &current, target)?;
    write_json_indent1(&state_path(root), &json!({"active": target, "since": now_iso()}))?;

    let mut out = String::new();
    timing("switched");
    if !quiet {
        out.push_str(&format!(
            "switched '{current}' -> '{target}': {} file(s) swapped, mod workspace swapped\n",
            thousands(changed)
        ));
    }
    if !quiet {
        for f in &aside {
            out.push_str(&format!("  changed by hand, copied to versions/{current}/changed_by_hand: {f}\n"));
        }
    }
    Ok((out, changed, aside))
}

/// Adds the pictures of the files each imported version changed, for versions imported before the import wrote
/// them. The original's pictures must be in place; the active version's are put there at the end.
pub(crate) fn add_pictures(root: &Path, is_model: &dyn Fn(&str) -> bool) -> Result<usize, String> {
    let mut original = load_manifest(root, ORIGINAL)?;
    let mut added = 0;
    for name in installed(root).into_iter().filter(|n| n != ORIGINAL) {
        let mut manifest = load_manifest(root, &name)?;
        let Some(files) = manifest.get_mut("files").and_then(Value::as_object_mut) else { continue };
        let changed: Vec<(String, PathBuf)> = files
            .iter()
            .filter_map(|(rel, d)| Some((rel.strip_prefix("game_data/")?, d.as_str()?)))
            .filter(|(rel, _)| rel.to_ascii_lowercase().ends_with(".bch") && !is_model(rel))
            .map(|(rel, d)| (rel.to_string(), blob_path(root, d)))
            .collect();
        let tmp = versions_dir(root).join(format!("_tmp_pictures_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        crate::pictures::export_changed(&changed, &tmp.join("game_assets"));
        let mut out = Vec::new();
        walk_files(&tmp, &mut out);
        let orig_files = original.get_mut("files").and_then(Value::as_object_mut).ok_or("the original version has no file list")?;
        for f in &out {
            let rel = f.strip_prefix(&tmp).unwrap_or(f).to_string_lossy().replace('\\', "/");
            // `export_all` has just written the original's own picture there
            let live = root.join(&rel);
            let was = if live.is_file() { Value::String(put_blob(root, &fs::read(&live).map_err(|e| e.to_string())?)?) } else { Value::Null };
            orig_files.insert(rel.clone(), was);
            files.insert(rel, Value::String(put_blob(root, &fs::read(f).map_err(|e| e.to_string())?)?));
            added += usize::from(f.extension().is_some_and(|e| e == "png"));
        }
        let _ = fs::remove_dir_all(&tmp);
        write_json_indent1(&manifest_path(root, ORIGINAL), &original)?;
        write_json_indent1(&manifest_path(root, &name), &manifest)?;
    }
    let now = active(root);
    if now != ORIGINAL {
        let manifest = load_manifest(root, &now)?;
        for (rel, d) in manifest["files"].as_object().into_iter().flatten().filter(|(r, _)| r.starts_with("game_assets/textures/")) {
            place(root, rel, d.as_str())?;
        }
    }
    Ok(added)
}

/// Rebuilds the files made from the game's text after the text changed (a switch or an import):
/// what NPCs say, then the name catalogs (areas, models, items, levels, tables, layouts), which the
/// setup builds once from the version active at that time.
fn refresh_derived(root: &Path) -> Result<(), String> {
    set_progress("Updating what NPCs say", 0, 0);
    let o = crate::tools::run(root, "npc_talk", &[], None);
    if o.code != 0 {
        let tail = if !o.stderr.is_empty() { &o.stderr } else { &o.stdout };
        let start = tail.len().saturating_sub(300);
        return Err(format!("npc_talks.json: {}", &tail[start..]));
    }
    set_progress("Updating names of areas, models and items", 0, 0);
    crate::catalogs::build_model_names(root, &|_| {}).map_err(|e| format!("model_names.json: {e}"))?;
    crate::editor_index::item_catalog(root, None).map_err(|e| format!("item_catalog.json: {e}"))?;
    set_progress("Updating level names", 0, 0);
    crate::map_index::entity_models(root).map_err(|e| format!("entity_models.json: {e}"))?;
    crate::map_index::level_labels(root).map_err(|e| format!("level_labels.json: {e}"))?;
    let music = crate::tools::run(root, "level_music", &["bgm-list".into()], None);
    if music.code != 0 {
        return Err(format!("bgm_names.json: {}", music.stderr.trim()));
    }
    set_progress("Updating table and layout names", 0, 0);
    crate::table_titles::build(root).map_err(|e| format!("table_titles.json: {e}"))?;
    timing("layout catalog");
    crate::layout_catalog::build(root).map_err(|e| format!("layout_catalog.json: {e}"))?;
    Ok(())
}

fn dir_has_any_entry(dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(dir) else { return false };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_file() || (p.is_dir() && dir_has_any_entry(&p)) {
            return true;
        }
    }
    false
}

fn swap_mod(root: &Path, current: &str, target: &str) -> Result<(), String> {
    if current == target {
        return Ok(());
    }
    let _edits = crate::edits::EDIT_FILES.lock().unwrap_or_else(|e| e.into_inner());
    let mod_dir = root.join("mod");
    let out_dir = versions_dir(root).join(current).join("mod");
    let in_dir = versions_dir(root).join(target).join("mod");
    let build = |n: &str| versions_dir(root).join(n).join("mod_build");
    let parts = MOD_STASHED.iter().map(|p| (mod_dir.join(p), out_dir.join(p), in_dir.join(p)));
    let work = MOD_BUILD.iter().map(|p| (root.join("build").join(p), build(current).join(p), build(target).join(p)));
    for (live, dst, src) in parts.chain(work) {
        if live.exists() && dir_has_any_entry(&live) {
            if dst.exists() {
                fs::remove_dir_all(&dst).map_err(|e| e.to_string())?;
            }
            if let Some(p) = dst.parent() {
                fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            fs::rename(&live, &dst).map_err(|e| e.to_string())?;
        } else if live.exists() {
            fs::remove_dir_all(&live).map_err(|e| e.to_string())?;
        }
        if src.exists() {
            if let Some(p) = live.parent() {
                fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            fs::rename(&src, &live).map_err(|e| e.to_string())?;
        }
    }
    fs::create_dir_all(mod_dir.join("romfs")).map_err(|e| e.to_string())?;
    crate::modfs::refresh_mirror(root)
}

// --------------------------------------------------------------------------- reading a patch

fn apply_delta(src: &[u8], ops: &[u8], size: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(size);
    let mut pos = 0usize;
    let mut prev_end: i64 = 0;

    let read_varint = |pos: &mut usize| -> Result<u64, String> {
        let mut v = 0u64;
        let mut shift = 0u32;
        loop {
            let b = *ops.get(*pos).ok_or_else(|| "truncated delta varint".to_string())?;
            *pos += 1;
            v |= ((b & 0x7F) as u64) << shift;
            shift += 7;
            if b < 0x80 {
                return Ok(v);
            }
        }
    };

    while out.len() < size {
        let v = read_varint(&mut pos)?;
        let len = (v >> 1) as usize;
        if v & 1 != 0 {
            let end = pos + len;
            if end > ops.len() {
                return Err("truncated delta literal".into());
            }
            out.extend_from_slice(&ops[pos..end]);
            pos = end;
        } else {
            let z = read_varint(&mut pos)?;
            let delta = if z & 1 != 0 { -(((z + 1) >> 1) as i64) } else { (z >> 1) as i64 };
            let start = (prev_end + delta) as usize;
            let end = start + len;
            if end > src.len() {
                return Err("delta copy out of range".into());
            }
            out.extend_from_slice(&src[start..end]);
            prev_end = end as i64;
        }
    }
    Ok(out)
}

fn read_dq11patch(root: &Path, path: &Path) -> Result<(BTreeMap<String, Vec<u8>>, Option<Vec<u8>>, Map<String, Value>), String> {
    let f = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut gz = GzDecoder::new(f);
    let mut raw = Vec::new();
    gz.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    if raw.len() < 12 || &raw[..8] != b"DQ11PTCH" {
        return Err(format!("{} is not a .dq11patch", path.shown()));
    }
    let hl = u32::from_le_bytes(raw[8..12].try_into().unwrap()) as usize;
    if 12 + hl > raw.len() {
        return Err("truncated .dq11patch header".into());
    }
    let header: Value = serde_json::from_slice(&raw[12..12 + hl]).map_err(|e| e.to_string())?;
    let data = &raw[12 + hl..];
    if header.get("format").and_then(|v| v.as_i64()) != Some(1) {
        return Err(format!("unsupported .dq11patch format {:?}", header.get("format")));
    }
    let entries = header.get("files").and_then(|v| v.as_array()).ok_or("missing files array")?;
    let romfs = root.join("game_data").join("romfs");
    let mut files = BTreeMap::new();
    let mut code = None;
    for e in entries {
        let p = e["path"].as_str().ok_or("missing path")?;
        let src_file = if p == "exefs:.code" {
            retail_code_z_path(root)
        } else if p.starts_with("exefs:") {
            return Err(format!("patch changes {p}; only .code is supported"));
        } else {
            romfs.join(p.trim_start_matches('/'))
        };
        let mut src = if src_file.is_file() { fs::read(&src_file).map_err(|e| e.to_string())? } else { Vec::new() };
        let src_size = e["src_size"].as_u64().unwrap_or(0);
        if src_size != 0 && sha(&src) != e["src_sha256"].as_str().unwrap_or("") {
            return Err(format!("{p}: your extracted file is not the retail one this patch expects"));
        }
        if e["src_dec"].as_str() == Some("blz") {
            src = if p == "exefs:.code" {
                fs::read(retail_code_path(root)).map_err(|e| e.to_string())?
            } else {
                crate::blz::decompress(&src).map_err(|e| e.to_string())?
            };
        }
        let off = e["off"].as_u64().unwrap_or(0) as usize;
        let len = e["len"].as_u64().unwrap_or(0) as usize;
        let dst_dec_size = e["dst_dec_size"].as_u64().unwrap_or(0) as usize;
        let dec = apply_delta(&src, &data[off..off + len], dst_dec_size)?;
        if p == "exefs:.code" {
            code = Some(dec);
            continue;
        }
        let dst_enc = e["dst_enc"].as_str().unwrap_or("raw");
        let out = match dst_enc {
            "raw" => dec,
            "blz" => crate::blz::compress_toolkit(&dec).ok_or_else(|| format!("{p}: blz compress failed"))?,
            "paca" => {
                let mut v = dec[..8].to_vec();
                v.extend_from_slice(&crate::blz::compress_toolkit(&dec[8..]).ok_or_else(|| format!("{p}: paca compress failed"))?);
                v
            }
            other => return Err(format!("{p}: unknown encoding {other}")),
        };
        if sha(&out) != e["dst_sha256"].as_str().unwrap_or("") {
            return Err(format!("{p}: rebuilt file does not match the patch's checksum"));
        }
        files.insert(p.to_string(), out);
    }
    let mut info = Map::new();
    info.insert("kind".into(), Value::String("dq11patch".into()));
    info.insert("name".into(), header.get("name").cloned().unwrap_or(Value::Null));
    info.insert("patch_version".into(), header.get("version").cloned().unwrap_or(Value::Null));
    Ok((files, code, info))
}

pub(crate) fn apply_ips(base: &[u8], patch: &[u8]) -> Result<Vec<u8>, String> {
    if patch.len() < 8 || &patch[..5] != b"PATCH" {
        return Err("invalid IPS header".into());
    }
    let mut out = base.to_vec();
    let mut pos = 5usize;
    while pos + 3 <= patch.len() {
        if &patch[pos..pos + 3] == b"EOF" {
            break;
        }
        let off = ((patch[pos] as usize) << 16) | ((patch[pos + 1] as usize) << 8) | (patch[pos + 2] as usize);
        pos += 3;
        if pos + 2 > patch.len() {
            return Err("truncated IPS record".into());
        }
        let size = u16::from_be_bytes([patch[pos], patch[pos + 1]]) as usize;
        pos += 2;
        if size == 0 {
            if pos + 3 > patch.len() {
                return Err("truncated IPS RLE record".into());
            }
            let rle_len = u16::from_be_bytes([patch[pos], patch[pos + 1]]) as usize;
            let val = patch[pos + 2];
            pos += 3;
            if off + rle_len > out.len() {
                out.resize(off + rle_len, 0);
            }
            out[off..off + rle_len].fill(val);
        } else {
            if pos + size > patch.len() {
                return Err("truncated IPS data".into());
            }
            if off + size > out.len() {
                out.resize(off + size, 0);
            }
            out[off..off + size].copy_from_slice(&patch[pos..pos + size]);
            pos += size;
        }
    }
    Ok(out)
}

/// Minimal pure-Rust ZIP reader (Stored + Deflate) for LayeredFS `.zip` archives.
pub fn read_zip_entries(raw: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    // Locate End of Central Directory (PK\x05\x06)
    let min_eocd = raw.len().saturating_sub(65557);
    let mut eocd = None;
    let mut i = raw.len().saturating_sub(22);
    loop {
        if raw.get(i..i + 4) == Some(b"PK\x05\x06") {
            eocd = Some(i);
            break;
        }
        if i <= min_eocd {
            break;
        }
        i -= 1;
    }
    let eocd = eocd.ok_or("not a valid zip file (no EOCD)")?;
    let total = u16::from_le_bytes([raw[eocd + 10], raw[eocd + 11]]) as usize;
    let cd_off = u32::from_le_bytes(raw[eocd + 16..eocd + 20].try_into().unwrap()) as usize;

    let mut pos = cd_off;
    let mut out = Vec::with_capacity(total);
    for _ in 0..total {
        if raw.get(pos..pos + 4) != Some(b"PK\x01\x02") {
            return Err("corrupt zip central directory".into());
        }
        let method = u16::from_le_bytes([raw[pos + 10], raw[pos + 11]]);
        let comp_size = u32::from_le_bytes(raw[pos + 20..pos + 24].try_into().unwrap()) as usize;
        let name_len = u16::from_le_bytes([raw[pos + 28], raw[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([raw[pos + 30], raw[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([raw[pos + 32], raw[pos + 33]]) as usize;
        let lh_off = u32::from_le_bytes(raw[pos + 42..pos + 46].try_into().unwrap()) as usize;
        // some Windows tools write backslashes, for folders too (Azahar's own release zip)
        let name = String::from_utf8_lossy(&raw[pos + 46..pos + 46 + name_len]).replace('\\', "/");
        pos += 46 + name_len + extra_len + comment_len;
        if name.ends_with('/') {
            continue;
        }
        if raw.get(lh_off..lh_off + 4) != Some(b"PK\x03\x04") {
            return Err("corrupt zip local header".into());
        }
        let lh_name = u16::from_le_bytes([raw[lh_off + 26], raw[lh_off + 27]]) as usize;
        let lh_extra = u16::from_le_bytes([raw[lh_off + 28], raw[lh_off + 29]]) as usize;
        let data_start = lh_off + 30 + lh_name + lh_extra;
        let slice = raw.get(data_start..data_start + comp_size).ok_or("truncated zip entry")?;
        let data = match method {
            0 => slice.to_vec(),
            8 => {
                let mut dec = DeflateDecoder::new(slice);
                let mut buf = Vec::new();
                dec.read_to_end(&mut buf).map_err(|e| e.to_string())?;
                buf
            }
            m => return Err(format!("unsupported zip compression method {m}")),
        };
        out.push((name, data));
    }
    Ok(out)
}

pub(crate) fn find_layeredfs_prefix(names: &[String]) -> Option<String> {
    for n in names {
        let s = n.replace('\\', "/");
        if let Some(idx) = s.find("luma/titles/") {
            let after = &s[idx + "luma/titles/".len()..];
            if after.len() >= 17 && after.as_bytes()[16] == b'/' && after[..16].chars().all(|c| c.is_ascii_hexdigit()) {
                return Some(s[..idx + "luma/titles/".len() + 17].to_string());
            }
        }
    }
    None
}

pub(crate) fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk_files(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

fn read_layeredfs(root: &Path, path: &Path) -> Result<(BTreeMap<String, Vec<u8>>, Option<Vec<u8>>, Map<String, Value>), String> {
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    if path.is_dir() {
        let mut all = Vec::new();
        walk_files(path, &mut all);
        for p in all {
            let rel = p.strip_prefix(path).unwrap_or(&p).to_string_lossy().replace('\\', "/");
            entries.push((rel, fs::read(&p).map_err(|e| e.to_string())?));
        }
    } else {
        let raw = fs::read(path).map_err(|e| e.to_string())?;
        entries = read_zip_entries(&raw)?;
    }
    let names: Vec<String> = entries.iter().map(|(n, _)| n.clone()).collect();
    let prefix = find_layeredfs_prefix(&names)
        .ok_or_else(|| format!("{}: no luma/titles/<title id>/ folder", path.shown()))?;
    let mut files = BTreeMap::new();
    let mut code = None;
    for (n, data) in entries {
        let n2 = n.replace('\\', "/");
        let Some(rest) = n2.strip_prefix(&prefix) else { continue };
        if let Some(r) = rest.strip_prefix("romfs/") {
            files.insert(format!("/{r}"), data);
        } else if rest == "code.bin" {
            code = Some(data);
        } else if rest == "code.ips" {
            let orig = fs::read(retail_code_path(root)).map_err(|e| e.to_string())?;
            code = Some(apply_ips(&orig, &data)?);
        }
    }
    let mut info = Map::new();
    info.insert("kind".into(), Value::String("layeredfs".into()));
    Ok((files, code, info))
}

fn read_3ds(root: &Path, path: &Path) -> Result<(BTreeMap<String, Vec<u8>>, Option<Vec<u8>>, Map<String, Value>), String> {
    let img = crate::ctr::Image::open(path).map_err(|e| e.to_string())?;
    let romfs = img.ncch.romfs().map_err(|e| e.to_string())?.ok_or("no RomFS in .3ds")?;
    let romfs_dir = root.join("game_data").join("romfs");
    let mut files = BTreeMap::new();
    for rf in &romfs.files {
        let mine = romfs_dir.join(rf.path.trim_start_matches('/'));
        let data = romfs.read_file(rf).map_err(|e| e.to_string())?;
        if mine.is_file() && fs::metadata(&mine).map(|m| m.len()).unwrap_or(0) == rf.size
            && sha_file(&mine).as_deref() == Some(sha(&data).as_str()) {
                continue;
            }
        files.insert(rf.path.clone(), data);
    }
    let exefs = img.ncch.exefs().map_err(|e| e.to_string())?.ok_or("no ExeFS in .3ds")?;
    let mut code = exefs.read(".code").map_err(|e| e.to_string())?;
    let retail_len = fs::metadata(retail_code_path(root)).map(|m| m.len() as usize).unwrap_or(0);
    if code.len() != retail_len {
        code = crate::blz::decompress(&code).map_err(|e| e.to_string())?;
    }
    let mut info = Map::new();
    info.insert("kind".into(), Value::String("3ds".into()));
    Ok((files, Some(code), info))
}

fn read_source(root: &Path, path: &Path) -> Result<(BTreeMap<String, Vec<u8>>, Option<Vec<u8>>, Map<String, Value>), String> {
    if !path.exists() {
        return Err(format!("patch source not found: {}", path.shown()));
    }
    let low = path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    let (files, mut code, mut info) = if low.ends_with(".dq11patch") {
        read_dq11patch(root, path)?
    } else if low.ends_with(".zip") || low.ends_with(".dqxipatch") {
        let entries = read_zip_entries(&fs::read(path).map_err(|e| e.to_string())?)?;
        if crate::wtt::is_package(&entries) {
            crate::wtt::read_package(root, entries, &|i, n| set_progress("Applying the patch to your game files", i, n))?
        } else {
            read_layeredfs(root, path)?
        }
    } else if low.ends_with(".3ds") || low.ends_with(".cci") {
        read_3ds(root, path)?
    } else {
        read_layeredfs(root, path)?
    };
    let romfs = root.join("game_data").join("romfs");
    let mut kept = BTreeMap::new();
    for (p, data) in files {
        let mine = romfs.join(p.trim_start_matches('/'));
        if !mine.is_file() {
            return Err(format!("{p}: new RomFS files cannot be added (LayeredFS keeps the retail file table)"));
        }
        if sha_file(&mine).as_deref() != Some(sha(&data).as_str()) {
            kept.insert(p, data);
        }
    }
    if let Some(ref c) = code
        && let Ok(retail) = fs::read(retail_code_path(root))
            && *c == retail {
                code = None;
            }
    info.insert("source".into(), Value::String(path.to_string_lossy().into_owned()));
    info.insert(
        "source_sha256".into(),
        if path.is_file() {
            sha_file(path).map(Value::String).unwrap_or(Value::Null)
        } else {
            Value::Null
        },
    );
    if path.is_file()
        && let Ok(st) = fs::metadata(path) {
            info.insert("source_size".into(), Value::from(st.len()));
            if let Ok(mt) = st.modified()
                && let Ok(d) = mt.duration_since(UNIX_EPOCH) {
                    info.insert("source_mtime".into(), Value::from(d.as_secs()));
                }
        }
    Ok((kept, code, info))
}

// --------------------------------------------------------------------------- deriving

fn safe_rel_posix(name: &str) -> String {
    paths::safe_parts(name).join("/")
}

struct Changes {
    new: BTreeMap<String, Option<Vec<u8>>>,
}

impl Changes {
    fn new() -> Self {
        Self { new: BTreeMap::new() }
    }

    fn set(&mut self, root: &Path, rel: &str, data: Option<Vec<u8>>) {
        let rel = rel.replace('\\', "/");
        let old = root.join(&rel);
        match data {
            None => {
                if !old.exists() {
                    return;
                }
                self.new.insert(rel, None);
            }
            Some(d) => {
                if is_content(&old, &d) {
                    self.new.remove(&rel);
                    return;
                }
                self.new.insert(rel, Some(d));
            }
        }
    }
}

fn pack_members(data: &[u8]) -> Result<(crate::pack::Pack, BTreeMap<String, Vec<u8>>), String> {
    let p = crate::pack::Pack::parse(data)?;
    let mut m = BTreeMap::new();
    for e in &p.entries {
        m.insert(safe_rel_posix(&e.name), p.raw[e.payload_offset..e.payload_offset + e.size].to_vec());
    }
    Ok((p, m))
}

fn derive_arc(root: &Path, member_rel: &str, old: Option<&[u8]>, new: Option<&[u8]>, ch: &mut Changes) -> Result<(), String> {
    let rel = member_rel.strip_prefix("game_data/packs/").unwrap_or(member_rel);
    let stem = rel.strip_suffix(".arc").unwrap_or(rel);
    let target = format!("game_data/arcs/{stem}");

    let explode = |raw: Option<&[u8]>| -> Result<Vec<(String, Vec<u8>)>, String> {
        let Some(r) = raw else { return Ok(Vec::new()) };
        let s = crate::sarc::Sarc::parse(r)?;
        Ok(s.nodes
            .iter()
            .map(|n| {
                let lo = (s.data_offset + n.start) as usize;
                let hi = (s.data_offset + n.end) as usize;
                (safe_rel_posix(&n.name), r[lo..hi].to_vec())
            })
            .collect())
    };
    let a_list = explode(old)?;
    let b_list = explode(new)?;
    let a: HashMap<&str, &[u8]> = a_list.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect();
    let b: HashMap<&str, &[u8]> = b_list.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect();
    let mut keys: BTreeSet<&str> = BTreeSet::new();
    keys.extend(a.keys().copied());
    keys.extend(b.keys().copied());
    for name in keys {
        if a.get(name) != b.get(name) {
            ch.set(root, &format!("{target}/{name}"), b.get(name).map(|v| v.to_vec()));
        }
    }
    let meta_file = root.join(&target).join("_arc.json");
    if let (Some(Value::Object(mut meta)), Some(_)) = (read_json(&meta_file), new) {
        let members: Vec<Value> = b_list
            .iter()
            .map(|(n, d)| {
                let magic: String = d.iter().take(4).map(|x| format!("{x:02x}")).collect();
                json!({"name": n, "size": d.len(), "magic": magic, "path": format!("{target}/{n}")})
            })
            .collect();
        meta.insert("members".into(), Value::Array(members));
        let txt = serde_json::to_string_pretty(&Value::Object(meta)).unwrap();
        ch.set(root, &format!("{target}/_arc.json"), Some(txt.into_bytes()));
    }
    Ok(())
}

fn derive_game_data(
    root: &Path,
    files: &BTreeMap<String, Vec<u8>>,
    ch: &mut Changes,
    report: &mut Map<String, Value>,
) -> Result<Vec<String>, String> {
    let romfs = root.join("game_data").join("romfs");
    let files: Vec<(&String, &Vec<u8>)> = files.iter().collect();
    let parts = in_parallel("Comparing with the original game", &files, |(p, data)| -> Result<(Changes, Vec<String>), String> {
        let (mut changes, mut members_changed) = (Changes::new(), Vec::new());
        let ch = &mut changes;
        let rel = safe_rel_posix(p);
        let romfs_rel = format!("game_data/romfs/{rel}");
        ch.set(root, &romfs_rel, Some(data.to_vec()));
        if !p.ends_with(".pack") {
            members_changed.push(romfs_rel);
            return Ok((changes, members_changed));
        }
        let stem = rel.strip_suffix(".pack").unwrap_or(&rel);
        let target = format!("game_data/packs/{stem}");
        let old_bytes = fs::read(romfs.join(&rel)).map_err(|e| e.to_string())?;
        let (_, old_m) = pack_members(&old_bytes)?;
        let (new_p, new_m) = pack_members(data)?;
        let mut names: BTreeSet<&String> = BTreeSet::new();
        names.extend(old_m.keys());
        names.extend(new_m.keys());
        for name in names {
            if old_m.get(name) == new_m.get(name) {
                continue;
            }
            let member_rel = format!("{target}/{name}");
            ch.set(root, &member_rel, new_m.get(name).cloned());
            members_changed.push(member_rel.clone());
            if name.ends_with(".arc") {
                derive_arc(
                    root,
                    &member_rel,
                    old_m.get(name).map(Vec::as_slice),
                    new_m.get(name).map(Vec::as_slice),
                    ch,
                )?;
            }
        }
        let meta_file = root.join(&target).join("_pack.json");
        if let Some(Value::Object(mut meta)) = read_json(&meta_file) {
            meta.insert("size".into(), Value::from(data.len()));
            meta.insert("compressed".into(), Value::from(new_p.compressed));
            meta.insert("members".into(), Value::from(new_p.entries.len()));
            let txt = serde_json::to_string_pretty(&Value::Object(meta)).unwrap();
            ch.set(root, &format!("{target}/_pack.json"), Some(txt.into_bytes()));
        }
        Ok((changes, members_changed))
    });
    let mut members_changed = Vec::new();
    for part in parts {
        let (changes, members) = part?;
        ch.new.extend(changes.new);
        members_changed.extend(members);
    }
    report.insert("members_changed".into(), Value::from(members_changed.len()));
    Ok(members_changed)
}

fn derive_assets(root: &Path, member_paths: &[String], tmp: &Path, report: &mut Map<String, Value>) {
    let mut errors: Vec<String> = Vec::new();
    let mut done: BTreeMap<String, usize> = BTreeMap::new();
    let maps_cache: std::sync::OnceLock<Result<crate::bch::Maps, String>> = std::sync::OnceLock::new();
    let level_changed = std::sync::Mutex::new(BTreeSet::new());

    // every source has files of its own to write
    let mut seen = HashSet::new();
    let sources: Vec<&String> = member_paths.iter().filter(|p| seen.insert(p.as_str())).collect();
    let results = in_parallel("Converting the changed assets", &sources, |rel| {
        let rel = rel.as_str();
        let src = root.join(rel);
        if !src.is_file() {
            return Ok(None);
        }
        let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let drel = rel.strip_prefix("game_data/").unwrap_or(rel);
        let drel_path = Path::new(drel);
        let res: Result<Option<&'static str>, String> = (|| match ext.as_str() {
            "bflim" => {
                let raw = fs::read(&src).map_err(|e| e.to_string())?;
                let out = tmp.join("game_assets/textures").join(drel_path).with_extension("png");
                if let Some(p) = out.parent() {
                    fs::create_dir_all(p).map_err(|e| e.to_string())?;
                }
                crate::bflim::to_png(&raw, &out)?;
                Ok(Some("textures"))
            }
            "bflyt" | "bflan" => {
                let raw = fs::read(&src).map_err(|e| e.to_string())?;
                let data = if ext == "bflyt" { crate::layout::parse_bflyt(&raw)? } else { crate::layout::parse_bflan(&raw)? };
                let out = tmp.join("game_assets/layouts").join(format!("{drel}.json"));
                if let Some(p) = out.parent() {
                    fs::create_dir_all(p).map_err(|e| e.to_string())?;
                }
                fs::write(&out, crate::json::dumps_indent2_utf8(&data).as_bytes()).map_err(|e| e.to_string())?;
                Ok(Some("layouts"))
            }
            "cnut" => {
                let raw = fs::read(&src).map_err(|e| e.to_string())?;
                let out = tmp.join("game_assets/scripts").join(drel_path).with_extension("nut");
                if let Some(p) = out.parent() {
                    fs::create_dir_all(p).map_err(|e| e.to_string())?;
                }
                let func = crate::cnut::parse(&raw)?;
                let dis = crate::cnut::disasm(&func, "")?;
                fs::write(&out, dis.as_bytes()).map_err(|e| e.to_string())?;
                let (text, _) = crate::squirrel::decompile_bytes(&raw, drel)?;
                let stem_rel = drel.strip_suffix(".cnut").unwrap_or(drel);
                let out2 = tmp.join("game_assets/scripts").join(format!("{stem_rel}.src.nut"));
                fs::write(&out2, text.as_bytes()).map_err(|e| e.to_string())?;
                Ok(Some("scripts"))
            }
            "bxon" => {
                let raw = fs::read(&src).map_err(|e| e.to_string())?;
                let table = crate::bxon::Bxon::parse(&raw)?;
                let payload = if matches!(table.type_name.as_str(), "Level3DBin" | "Level2DBin" | "LevelDMapBin") {
                    if let Ok(mut l) = level_changed.lock() {
                        l.insert(rel.to_string());
                    }
                    crate::json::dumps_indent2_utf8(&table.to_py())
                } else {
                    crate::json::dumps_indent2_utf8(&crate::bxon::StructDecoder::new(&raw)?.decode()?)
                };
                let out = tmp.join("game_assets/tables").join(drel_path).with_extension("json");
                if let Some(p) = out.parent() {
                    fs::create_dir_all(p).map_err(|e| e.to_string())?;
                }
                fs::write(&out, payload.as_bytes()).map_err(|e| e.to_string())?;
                Ok(Some("tables"))
            }
            "bch" => {
                let maps = maps_cache.get_or_init(|| crate::bch::Maps::load(&root.join("game_assets").join("models"))).as_ref()?;
                let data_dir = root.join("game_data");
                let assets_dir = tmp.join("game_assets");
                if crate::convert::convert_model(root, &data_dir, &assets_dir, &src, maps)?.is_some() {
                    return Ok(Some("models"));
                }
                let raw = fs::read(&src).map_err(|e| e.to_string())?;
                Ok((crate::pictures::export(&raw, drel, &assets_dir)? > 0).then_some("textures"))
            }
            "bffnt" => {
                let out_dir = tmp.join("game_assets/fonts");
                fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
                crate::catalogs::export_font(&src, &out_dir)?;
                Ok(Some("fonts"))
            }
            _ => Ok(None),
        })();
        res
    });
    for (rel, res) in sources.iter().zip(results) {
        match res {
            Ok(Some(kind)) => *done.entry(kind.into()).or_insert(0) += 1,
            Ok(None) => {}
            Err(e) => errors.push(format!("{rel}: {e}")),
        }
    }
    let level_changed = level_changed.into_inner().unwrap_or_default();
    if !level_changed.is_empty() {
        let w = report.entry("warnings").or_insert_with(|| Value::Array(Vec::new())).as_array_mut().unwrap();
        w.extend(level_changed.iter().map(|rel| Value::String(format!("{rel}: level data changed; maps/ not regenerated"))));
    }
    let done_map: Map<String, Value> = done.into_iter().map(|(k, v)| (k, Value::from(v))).collect();
    report.insert("assets".into(), Value::Object(done_map));
    if !errors.is_empty() {
        let w = report.entry("warnings").or_insert_with(|| Value::Array(Vec::new())).as_array_mut().unwrap();
        for e in errors.into_iter().take(200) {
            w.push(Value::String(e));
        }
    }
}

fn derive_text(root: &Path, tmp: &Path, report: &mut Map<String, Value>) -> Result<(), String> {
    if crate::text::all_banks(root, None).is_empty() {
        report.insert("text".into(), Value::Array(Vec::new()));
        return Ok(());
    }
    let text_dir = tmp.join("game_assets").join("text");
    let lines = std::sync::Mutex::new(Vec::<String>::new());
    crate::text::cmd_export(root, None, false, Some(&text_dir), &|l| {
        if let Ok(mut g) = lines.lock() {
            g.push(l);
        }
    })?;
    let first: Vec<Value> = lines.into_inner().unwrap_or_default().into_iter().take(1).map(Value::String).collect();
    report.insert("text".into(), Value::Array(first));
    Ok(())
}

fn pad_source(seg: &str, start: u32, blob: &[u8]) -> Result<String, String> {
    let cs = Capstone::new().arm().mode(ArchMode::Arm).build().map_err(|e| e.to_string())?;
    let mut lines = vec![
        format!("@ {seg} page padding 0x{start:08X}-0x{:08X}: written by the game version's patch", start as usize + blob.len()),
        "@ (tools/game_version.py); the /* address: bytes */ tags are what tools.build assembles".into(),
        String::new(),
    ];
    for off in (0..blob.len()).step_by(4) {
        let end = (off + 4).min(blob.len());
        let word = &blob[off..end];
        let addr = start + off as u32;
        let w = if word.len() == 4 { u32::from_le_bytes(word.try_into().unwrap()) } else { 0 };
        let mut text = format!(".word   0x{w:08X}");
        if seg == "text" && word != [0, 0, 0, 0]
            && let Ok(insns) = cs.disasm_count(word, addr as u64, 1)
                && let Some(insn) = insns.iter().next() {
                    text = format!("{:<8} {}", insn.mnemonic().unwrap_or(""), insn.op_str().unwrap_or("")).trim_end().to_string();
                }
        let hex: String = word.iter().map(|b| format!("{b:02x}")).collect();
        lines.push(format!("    /* 0x{addr:08X}: {hex} */  {text}"));
    }
    Ok(lines.join("\n") + "\n")
}

fn derive_asm(root: &Path, code: &[u8], ch: &mut Changes, report: &mut Map<String, Value>) -> Result<(), String> {
    let td = versions_dir(root).join(format!("_tmp_asm_{}", std::process::id()));
    let _ = fs::remove_dir_all(&td);
    fs::create_dir_all(&td).map_err(|e| e.to_string())?;
    let res = (|| -> Result<(), String> {
        let patched_bin = td.join("patched.bin");
        fs::write(&patched_bin, code).map_err(|e| e.to_string())?;
        let dir_a = td.join("a");
        let dir_b = td.join("b");
        let run = |code: &Path, out: &Path| crate::disasm::disassemble(code, out, &|_| {}).map_err(|e| e.to_string());
        let (a, b) = rayon::join(|| run(&retail_code_path(root), &dir_a), || run(&patched_bin, &dir_b));
        a.and(b)?;
        let mut files_b = Vec::new();
        walk_files(&dir_b, &mut files_b);
        let mut n = 0usize;
        for f in files_b {
            if f.extension().and_then(|e| e.to_str()) != Some("s") {
                continue;
            }
            let rel = f.strip_prefix(&dir_b).unwrap();
            let a = dir_a.join(rel);
            let fb = fs::read(&f).map_err(|e| e.to_string())?;
            if a.is_file() && fs::read(&a).ok().as_deref() == Some(fb.as_slice()) {
                continue;
            }
            ch.set(root, &format!("asm/{}", rel.to_string_lossy().replace('\\', "/")), Some(fb));
            n += 1;
        }
        for (seg, start, size) in PAD_SEGMENTS {
            let off = (start - BASE) as usize;
            let blob = &code[off..off + size];
            if blob.iter().any(|&b| b != 0) {
                let src = pad_source(seg, start, blob)?;
                ch.set(root, &format!("asm/pad/{seg}_tail.s"), Some(src.into_bytes()));
                n += 1;
            }
        }
        report.insert("asm_files".into(), Value::from(n));
        Ok(())
    })();
    let _ = fs::remove_dir_all(&td);
    res
}

// --------------------------------------------------------------------------- code analysis

fn find_hex_addrs(s: &str) -> Vec<u32> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i + 2 < b.len() {
        if b[i] == b'0' && (b[i + 1] == b'x' || b[i + 1] == b'X') {
            let mut j = i + 2;
            while j < b.len() && b[j].is_ascii_hexdigit() {
                j += 1;
            }
            let len = j - (i + 2);
            if (5..=6).contains(&len) && (j == b.len() || !b[j].is_ascii_alphanumeric() && b[j] != b'_')
                && let Ok(v) = u32::from_str_radix(&s[i + 2..j], 16) {
                    out.push(v);
                }
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

fn extract_py_docstring(text: &str) -> String {
    let mut s = text;
    // Skip leading comments / blank lines / from __future__ imports
    loop {
        let trimmed = s.trim_start();
        if trimmed.starts_with('#') {
            if let Some(nl) = trimmed.find('\n') {
                s = &trimmed[nl + 1..];
                continue;
            }
            return String::new();
        }
        s = trimmed;
        break;
    }
    for delim in ["\"\"\"", "'''"] {
        let rest = if let Some(r) = s.strip_prefix(delim) {
            Some(r)
        } else if let Some(r) = s.strip_prefix(&format!("r{delim}")).or_else(|| s.strip_prefix(&format!("R{delim}"))) {
            Some(r)
        } else {
            None
        };
        if let Some(r) = rest
            && let Some(end) = r.find(delim) {
                return r[..end].to_string();
            }
    }
    String::new()
}

fn doc_notes(repo: &Path) -> (Vec<(u32, u32, String)>, Vec<(String, String)>, BTreeMap<u32, String>) {
    let mut raw_caves: Vec<(u32, Option<u32>, String)> = Vec::new();
    let mut lines: Vec<(String, String)> = Vec::new();
    let mut why: BTreeMap<u32, String> = BTreeMap::new();

    let guide = repo.join("docs").join("AGENT_GUIDE.md");
    if let Ok(text) = fs::read_to_string(&guide) {
        for line in text.lines() {
            let t = line.trim();
            if t.starts_with('|') && t.ends_with('|') {
                let cols: Vec<&str> = t.trim_matches('|').split('|').map(str::trim).collect();
                if cols.len() == 2 {
                    let addrs = find_hex_addrs(cols[0]);
                    if let Some(&start) = addrs.first()
                        && start >= 0x72_403C && cols[0].starts_with("0x") {
                            let end = if cols[0].contains('-') { addrs.last().copied().filter(|&x| x != start) } else { None };
                            raw_caves.push((start, end, cols[1].to_string()));
                            continue;
                        }
                }
            }
            if !find_hex_addrs(line).is_empty() {
                lines.push(("AGENT_GUIDE.md".into(), t.to_string()));
            }
        }
    }
    // Parse dq11tool/codefix.py INSTRUCTIONS = [(off, ..., ..., "reason"), ...]
    let codefix = repo.join("dq11tool").join("codefix.py");
    if let Ok(text) = fs::read_to_string(&codefix)
        && let Some(idx) = text.find("INSTRUCTIONS") {
            let sub = &text[idx..];
            if let Some(lb) = sub.find('[') {
                let mut depth = 0i32;
                let mut end = sub.len();
                for (i, ch) in sub[lb..].char_indices() {
                    if ch == '[' {
                        depth += 1;
                    } else if ch == ']' {
                        depth -= 1;
                        if depth == 0 {
                            end = lb + i + 1;
                            break;
                        }
                    }
                }
                for row_line in sub[lb..end].lines() {
                    let t = row_line.trim();
                    if let Some(rest) = t.strip_prefix('(') {
                        let addrs = find_hex_addrs(rest);
                        if let Some(&off) = addrs.first() {
                            // 4th tuple element is a quoted string
                            if let Some(q1) = rest.find('"')
                                && let Some(q2) = rest[q1 + 1..].find('"') {
                                    why.insert(off + BASE, rest[q1 + 1..q1 + 1 + q2].to_string());
                                }
                        }
                    }
                }
            }
        }
    // Module docstrings of dq11tool/*.py
    if let Ok(rd) = fs::read_dir(repo.join("dq11tool")) {
        let mut mods: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("py"))
            .collect();
        mods.sort();
        for m in mods {
            if let Ok(text) = fs::read_to_string(&m) {
                let doc = extract_py_docstring(&text);
                let fname = m.file_name().unwrap().to_string_lossy().into_owned();
                for line in doc.lines() {
                    if !find_hex_addrs(line).is_empty() {
                        lines.push((format!("dq11tool/{fname}"), line.trim().to_string()));
                    }
                }
            }
        }
    }
    raw_caves.sort_by_key(|c| c.0);
    let mut caves = Vec::with_capacity(raw_caves.len());
    for i in 0..raw_caves.len() {
        let (a, b, ref t) = raw_caves[i];
        let end = b.unwrap_or_else(|| if i + 1 < raw_caves.len() { raw_caves[i + 1].0 } else { 0x72_5000 });
        caves.push((a, end, t.clone()));
    }
    (caves, lines, why)
}

fn mentions(lines: &[(String, String)], lo: u32, hi: u32) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (src, line) in lines {
        let mut hit = false;
        for v in find_hex_addrs(line) {
            for addr in [v, v.saturating_add(BASE)] {
                if addr >= lo && addr < hi {
                    hit = true;
                    break;
                }
            }
            if hit {
                break;
            }
        }
        if hit {
            let entry = format!("{src}: {line}");
            if seen.insert(entry.clone()) {
                out.push(entry);
                if out.len() >= 8 {
                    break;
                }
            }
        }
    }
    out
}

fn utf16_preview(data: &[u8]) -> String {
    let len = data.len() & !1;
    if len == 0 {
        return String::new();
    }
    let units: Vec<u16> = data[..len].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let text = String::from_utf16_lossy(&units);
    let total = text.chars().count();
    if total == 0 {
        return String::new();
    }
    let good = text
        .chars()
        .filter(|&ch| {
            ch == '\0'
                || ch == '\n'
                || (' '..='~').contains(&ch)
                || ('\u{3000}'..='\u{30ff}').contains(&ch)
                || ('\u{4e00}'..='\u{9fff}').contains(&ch)
                || ('\u{ff00}'..='\u{ffef}').contains(&ch)
                || ('\u{2010}'..='\u{2026}').contains(&ch)
        })
        .count();
    if (good as f64) < 0.9 * (total as f64) {
        return String::new();
    }
    let joined: String = text.split('\0').filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" | ");
    joined.chars().take(160).collect()
}

fn extract_branch_target(line: &str) -> Option<u32> {
    let idx = line.find("#0x")?;
    let before = line[..idx].trim_end();
    let mn = before.split_whitespace().last()?;
    let is_branch = matches!(mn, "b" | "bl" | "blx") || (mn.starts_with('b') && mn.len() == 3 && mn.chars().all(|c| c.is_ascii_lowercase()));
    if !is_branch {
        return None;
    }
    let hex_part = &line[idx + 3..];
    let end = hex_part.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(hex_part.len());
    u32::from_str_radix(&hex_part[..end], 16).ok()
}

fn analyse_code(root: &Path, code: &[u8], repo: &Path, prefix: &str) -> Result<Value, String> {
    let orig = fs::read(retail_code_path(root)).map_err(|e| e.to_string())?;
    if code.len() != orig.len() {
        return Err("patched code.bin has a different size; code-set sizes are not supported".into());
    }
    let funcs = functions(root);
    let starts: Vec<u32> = funcs.iter().map(|f| f.address).collect();
    let (caves, doc_lines, why) = doc_notes(repo);
    let diff_runs = runs(&orig, code, 8);

    let func_at = |addr: u32| -> Option<&FuncEntry> {
        let i = starts.partition_point(|&s| s <= addr);
        if i == 0 {
            return None;
        }
        let f = &funcs[i - 1];
        if addr >= f.address && addr < f.address + f.size.max(4) { Some(f) } else { None }
    };

    let mut fn_ranges: BTreeMap<u32, (&FuncEntry, Vec<[u32; 2]>)> = BTreeMap::new();
    let mut cave_entries: BTreeMap<u32, u32> = BTreeMap::new();
    let mut data_runs: Vec<Value> = Vec::new();

    for &(s, e) in &diff_runs {
        let addr = BASE + s as u32;
        let end_addr = BASE + e as u32;
        let seg = segment(addr);
        if seg == "text" {
            let mut pos = addr;
            while pos < end_addr {
                if let Some(f) = func_at(pos) {
                    let hi = end_addr.min(f.address + f.size.max(4));
                    fn_ranges.entry(f.address).or_insert_with(|| (f, Vec::new())).1.push([pos, hi]);
                    pos = hi;
                } else {
                    let k = pos & !3;
                    let ent = cave_entries.entry(k).or_insert(k);
                    *ent = (*ent).max(end_addr);
                    break;
                }
            }
        } else if seg == "text_tail" {
            let k = addr & !3;
            let ent = cave_entries.entry(k).or_insert(addr);
            *ent = (*ent).max(end_addr);
        } else {
            let lo = s & !1;
            let hi = (e + 1).min(orig.len());
            data_runs.push(json!({
                "address": addr,
                "size": e - s,
                "segment": seg,
                "old": utf16_preview(&orig[lo..hi]),
                "new": utf16_preview(&code[lo..hi]),
            }));
        }
    }

    let mut cave_list: Vec<Map<String, Value>> = Vec::new();
    for (lo, end_raw) in cave_entries {
        let hi = (end_raw + 3) & !3;
        let mut cuts: BTreeSet<u32> = BTreeSet::from([lo, hi]);
        for &(a, b, _) in &caves {
            if a > lo && a < hi {
                cuts.insert(a);
            }
            if b > lo && b < hi {
                cuts.insert(b);
            }
        }
        let cuts: Vec<u32> = cuts.into_iter().collect();
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            let label = caves.iter().find(|&&(ca, cb, _)| a >= ca && a < cb).map(|x| x.2.clone()).unwrap_or_default();
            let mod_name = {
                let head = label.split('(').next().unwrap_or("");
                let mut found = None;
                for tok in head.split(|c: char| !c.is_ascii_lowercase() && c != '_' && c != '.') {
                    let t = tok.trim_end_matches(".py");
                    if !t.is_empty() && t.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
                        found = Some(t.to_string());
                        break;
                    }
                }
                found.unwrap_or_else(|| if segment(a) == "text_tail" { "cave".into() } else { "patch".into() })
            };
            let patched = disasm_range(code, a, (b - a) as usize, "arm")?;
            let mut notes = Vec::new();
            if !label.is_empty() {
                notes.push(format!("cave map: {label}"));
            }
            notes.extend(mentions(&doc_lines, a, b));
            let mut m = Map::new();
            m.insert("address".into(), Value::from(a));
            m.insert("size".into(), Value::from(b - a));
            m.insert("name".into(), Value::String(format!("{prefix}_{mod_name}_{a:08X}")));
            m.insert("mode".into(), Value::String("arm".into()));
            m.insert("kind".into(), Value::String("cave".into()));
            m.insert("note".into(), Value::String(label));
            m.insert("original".into(), Value::Array(Vec::new()));
            m.insert("patched".into(), Value::Array(patched.into_iter().map(Value::String).collect()));
            m.insert("notes".into(), Value::Array(notes.into_iter().map(Value::String).collect()));
            cave_list.push(m);
        }
    }

    let cave_ranges: Vec<(u32, u32, String)> = cave_list
        .iter()
        .map(|c| {
            let a = c["address"].as_u64().unwrap() as u32;
            let sz = c["size"].as_u64().unwrap() as u32;
            (a, a + sz, c["name"].as_str().unwrap().to_string())
        })
        .collect();

    let mut out_funcs: Vec<Map<String, Value>> = Vec::new();
    for (_addr, (f, ranges)) in fn_ranges {
        let size = f.size.max(4) as usize;
        let orig_dis = disasm_range(&orig, f.address, size, &f.mode)?;
        let patch_dis = disasm_range(code, f.address, size, &f.mode)?;
        let mut hooks = Vec::new();
        for line in &patch_dis {
            if let Some(tgt) = extract_branch_target(line) {
                for (lo, hi, cname) in &cave_ranges {
                    if tgt >= *lo && tgt < *hi
                        && let Ok(at) = u32::from_str_radix(&line[..8], 16) {
                            hooks.push(json!({"at": at, "target": tgt, "cave": cname}));
                        }
                }
            }
        }
        let changed_bytes: u32 = ranges.iter().map(|r| r[1] - r[0]).sum();
        let mut notes: Vec<String> = why
            .range(f.address..f.address + size as u32)
            .map(|(_, r)| format!("codefix.py: {r}"))
            .collect();
        notes.extend(mentions(&doc_lines, f.address, f.address + size as u32));
        let mut m = Map::new();
        m.insert("address".into(), Value::from(f.address));
        m.insert("size".into(), Value::from(f.size));
        m.insert("name".into(), Value::String(f.name.clone()));
        m.insert("mode".into(), Value::String(f.mode.clone()));
        m.insert("file".into(), Value::String(f.file.clone()));
        m.insert("kind".into(), Value::String(if hooks.is_empty() { "modified" } else { "hook" }.into()));
        m.insert("ranges".into(), json!(ranges));
        m.insert("original".into(), Value::Array(orig_dis.into_iter().map(Value::String).collect()));
        m.insert("patched".into(), Value::Array(patch_dis.into_iter().map(Value::String).collect()));
        if !hooks.is_empty() {
            m.insert("hooks".into(), Value::Array(hooks));
        }
        m.insert("changed_bytes".into(), Value::from(changed_bytes));
        m.insert("notes".into(), Value::Array(notes.into_iter().map(Value::String).collect()));
        out_funcs.push(m);
    }

    for c in &mut cave_list {
        let cname = c["name"].as_str().unwrap().to_string();
        let mut called = Vec::new();
        for f in &out_funcs {
            if let Some(hooks) = f.get("hooks").and_then(|v| v.as_array()) {
                for h in hooks {
                    if h["cave"].as_str() == Some(cname.as_str()) {
                        called.push(json!({
                            "function": f["name"],
                            "address": f["address"],
                            "at": h["at"],
                        }));
                    }
                }
            }
        }
        c.insert("called_from".into(), Value::Array(called));
    }

    let total_changed: usize = diff_runs.iter().map(|(s, e)| e - s).sum();
    Ok(json!({
        "generated_at": now_iso(),
        "changed_bytes": total_changed,
        "functions": out_funcs.into_iter().map(Value::Object).collect::<Vec<_>>(),
        "caves": cave_list.into_iter().map(Value::Object).collect::<Vec<_>>(),
        "data": data_runs,
    }))
}

// --------------------------------------------------------------------------- import

fn gc_store(root: &Path) {
    let mut keep = HashSet::new();
    for n in installed(root) {
        if let Ok(m) = load_manifest(root, &n)
            && let Some(files) = m.get("files").and_then(|v| v.as_object()) {
                for v in files.values() {
                    if let Some(d) = v.as_str() {
                        keep.insert(d.to_string());
                    }
                }
            }
    }
    let sdir = store_dir(root);
    if !sdir.is_dir() {
        return;
    }
    let mut all = Vec::new();
    walk_files(&sdir, &mut all);
    all.retain(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| !keep.contains(n)));
    crate::extract::par_in_order(&all, |p| fs::remove_file(p).is_ok());
}

/// The newest released patch file of a version; without a connection the last one downloaded.
fn fetch_online(root: &Path, name: &str, label: &str) -> Result<PathBuf, String> {
    set_progress(&format!("Looking for the newest {label} patch"), 0, 0);
    let what = format!("Downloading the {label} patch (KB)");
    let step = |a: u64, b: u64| set_progress(&what, (a >> 10) as usize, (b >> 10) as usize);
    match crate::online::check(root, name) {
        Ok(r) => crate::online::fetch(root, name, &r, &step),
        Err(e) => match sources(root).get(name).and_then(|s| s["source"].as_str()).map(PathBuf::from) {
            Some(p) if p.is_file() => Ok(p),
            _ => Err(e),
        },
    }
}

/// Whether importing `name` without a file downloads its newest release. The translation tool's own checkout
/// (its author's working copy) wins over the release.
pub fn from_release(root: &Path, name: &str) -> bool {
    let local = || {
        let src = sources(root).get(name).and_then(|s| s["source"].as_str()).map(PathBuf::from);
        src.is_some_and(|p| p.is_file() && !p.starts_with(crate::online::dir(root)))
    };
    crate::online::repo(name).is_some() && (name == crate::wtt::NAME || !local())
}

/// What an update of a patch did with the user's work (`versions/<name>/last_update.json`).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct UpdateReport {
    pub from: String,
    pub to: String,
    /// edited files that got the new patch's changes
    pub carried: Vec<String>,
    /// what both sides changed: the user's version was kept
    pub kept: Vec<Clash>,
    /// game files changed outside the editor, now in `aside`
    pub changed_by_hand: Vec<String>,
    /// folders (from the project root) with the files as they were; empty when there are none
    pub backup: String,
    pub aside: String,
}

impl UpdateReport {
    fn path(root: &Path, name: &str) -> PathBuf {
        versions_dir(root).join(name).join("last_update.json")
    }

    pub fn load(root: &Path, name: &str) -> Option<UpdateReport> {
        serde_json::from_value(read_json(&Self::path(root, name))?).ok()
    }

    /// Whether there is something the user should look at.
    pub fn needs_a_look(&self) -> bool {
        !self.kept.is_empty() || !self.changed_by_hand.is_empty()
    }

    fn lines(&self) -> Vec<String> {
        let mut out: Vec<String> = self.carried.iter().map(|f| format!("carried over: {f}")).collect();
        out.extend(self.kept.iter().map(|c| match c.what.as_str() {
            "" => format!("both changed a text in {}, yours was kept: {:?} (new patch: {:?})", c.file, c.yours, c.theirs),
            what => format!("both changed {what} ({}), yours was kept", c.file),
        }));
        out.extend(self.changed_by_hand.iter().map(|f| format!("changed by hand, now in {}: {f}", self.aside)));
        out
    }
}

/// Carries the edits in a version's stashed mod/ over to a newer patch: a file edited on the old patch gets
/// the parts the new patch changed, unless both changed the same part (then the edit stays and is reported).
fn rebase_mod(root: &Path, name: &str, old: &Value, old_code: Option<&[u8]>, files: &BTreeMap<String, Vec<u8>>, code: Option<&[u8]>, report: &mut UpdateReport) {
    let dir = versions_dir(root).join(name).join("mod");
    let mut edits = Vec::new();
    let romfs = dir.join("romfs");
    walk_files(&romfs, &mut edits);
    let backup = versions_dir(root).join(name).join("mod_before_update").join(now_iso().replace(':', "-"));
    let shown = backup.strip_prefix(root).unwrap_or(&backup).to_string_lossy().replace('\\', "/");
    let save = |rel: &Path, old: &[u8], new: &[u8]| -> Result<(), String> {
        let keep = backup.join(rel);
        fs::create_dir_all(keep.parent().unwrap_or(&backup)).map_err(|e| e.to_string())?;
        fs::write(&keep, old).map_err(|e| e.to_string())?;
        fs::write(dir.join(rel), new).map_err(|e| e.to_string())
    };
    let mut merged_packs = Vec::new();
    for p in edits {
        let rel = p.strip_prefix(&romfs).unwrap_or(&p).to_string_lossy().replace('\\', "/");
        let key = format!("game_data/romfs/{rel}");
        let retail = || fs::read(root.join(&key)).ok(); // the retail tree is in place during an import
        let was = match manifest_file(old, &key).flatten() {
            Some(d) => fs::read(blob_path(root, d)).ok(),
            None => retail(),
        };
        let now = files.get(&format!("/{rel}")).cloned().or_else(retail);
        let (Some(was), Some(now), Ok(edit)) = (was, now, fs::read(&p)) else { continue };
        if was == now {
            continue;
        }
        let mut clash = Vec::new();
        let data = match crate::pack::merge(&was, &edit, &now, &mut clash) {
            Ok(data) => data,
            Err(_) => {
                clash = vec![Clash::new("the whole file")];
                edit.clone()
            }
        };
        if data != edit {
            if let Err(e) = save(&Path::new("romfs").join(&rel), &edit, &data) {
                clash = vec![Clash::new(format!("the file, which could not be written ({e})"))];
            } else {
                report.carried.push(rel.clone());
                report.backup = shown.clone();
                merged_packs.push((rel.clone(), data));
            }
        }
        report.kept.extend(clash.into_iter().map(|c| Clash { file: if c.file.is_empty() { rel.clone() } else { format!("{rel}: {}", c.file) }, ..c }));
    }
    renew_working_copies(&versions_dir(root).join(name).join("mod_build"), &backup, &merged_packs);

    let file = dir.join("code").join("code.bin");
    if let Ok(edit) = fs::read(&file) {
        let retail = fs::read(retail_code_path(root)).unwrap_or_default();
        let (was, now) = (old_code.unwrap_or(&retail), code.unwrap_or(&retail));
        if was != now {
            let mine = runs(was, &edit, 0);
            let sizes = was.len() == edit.len() && now.len() == edit.len();
            if sizes && mine.iter().all(|&(a, b)| was[a..b] == now[a..b]) {
                let mut merged = now.to_vec();
                for (a, b) in mine {
                    merged[a..b].copy_from_slice(&edit[a..b]);
                }
                if let Err(e) = save(Path::new("code/code.bin"), &edit, &merged) {
                    report.kept.push(Clash { file: "code.bin".into(), ..Clash::new(format!("the file, which could not be written ({e})")) });
                } else {
                    report.carried.push("code.bin".into());
                    report.backup = shown;
                    // the edits now belong to the new patch's code
                    let list = dir.join("code").join("edits.json");
                    if let Some(Value::Object(mut e)) = read_json(&list) {
                        e.insert("base_sha256".into(), Value::String(sha(now)));
                        let _ = write_json_indent1(&list, &Value::Object(e));
                    }
                }
            } else {
                report.kept.push(Clash {
                    file: "code.bin".into(),
                    ..Clash::new("the same game code. Your code.bin still has the old patch's code: redo your code edits to get the new one")
                });
            }
        }
    }
}

/// The editor's working copies of what is in the mod (`build/`) follow the merged packs.
pub(crate) fn renew_working_copies(build: &Path, backup: &Path, packs: &[(String, Vec<u8>)]) {
    let Some(first) = MOD_BUILD.first() else { return };
    // kept only to look at: the editor reads the texts from the mod
    let texts = build.join(first);
    if !packs.is_empty() && texts.is_dir() {
        let _ = fs::create_dir_all(backup);
        let _ = fs::rename(&texts, backup.join(first));
    }
    for (rel, data) in packs {
        let Ok(p) = crate::pack::Pack::parse(data) else { continue };
        let stem = rel.trim_end_matches(".pack");
        for e in &p.entries {
            let table = build.join("table_edits").join(stem).join(&e.name);
            if table.is_file() {
                let _ = fs::write(&table, p.data(e));
            }
            let models = build.join("npc_structure").join(format!("{}_{}.json", stem.replace('/', "_"), e.name.trim_end_matches(".bxon")));
            if e.name == "npc_ie.bxon" && let Ok(old) = crate::json::load_file(&models) {
                let mut new = crate::json::Py::dict();
                for (c, model) in old.items() {
                    let now = c.parse::<usize>().ok().and_then(|c| crate::text::dump_char(p.data(e), c).ok());
                    new.set(c, now.unwrap_or_else(|| model.clone()));
                }
                let _ = fs::write(&models, crate::json::dumps_compact(&new, false));
            }
        }
    }
}

/// Imports a patch as version `name`, or its newer release over the one that is there. If that fails, the
/// version that was active before is put back.
pub fn import_version(root: &Path, name: &str, source: Option<&Path>, label: Option<&str>, use_after: bool) -> Result<String, String> {
    let before = active(root);
    import_inner(root, name, source, label, use_after).map_err(|e| {
        if before == ORIGINAL || active(root) == before {
            return e;
        }
        match switch(root, &before, false, true) {
            Ok(_) => e,
            Err(back) => format!("{e}\n(and going back to '{before}' failed: {back})"),
        }
    })
}

fn import_inner(
    root: &Path,
    name: &str,
    source: Option<&Path>,
    label: Option<&str>,
    use_after: bool,
) -> Result<String, String> {
    if name == ORIGINAL || name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
        return Err("version names are lower-case letters, digits and _ (not 'original')".into());
    }
    let fetched = if source.is_none() && from_release(root, name) {
        let shown = sources(root).get(name).and_then(|s| s["label"].as_str().map(String::from)).unwrap_or_default();
        Some(fetch_online(root, name, &shown)?)
    } else {
        None
    };
    let source = source.or(fetched.as_deref());
    let mut cfg = sources(root);
    let mut entry = cfg
        .get(name)
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    if let Some(src) = source {
        let abs = std::path::absolute(src).unwrap_or_else(|_| src.to_path_buf());
        entry.insert("source".into(), Value::String(abs.to_string_lossy().into_owned()));
    }
    if let Some(lbl) = label {
        entry.insert("label".into(), Value::String(lbl.into()));
    }
    let src_str = entry
        .get("source")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("no source for '{name}'; pass --from"))?
        .to_string();
    let repo = entry
        .get("repo")
        .and_then(|v| v.as_str())
        .map(PathBuf::from)
        .unwrap_or_default(); // only the toolkit's own patch has notes about its code

    let mut out = String::new();
    let mut done = UpdateReport::default();
    let previous = active(root);
    if previous != ORIGINAL || state(root).get("switching_to").is_some() {
        out.push_str(&format!("switching to 'original' first (was '{previous}')\n"));
        let (msg, _, hand) = swap_files(root, ORIGINAL, OnChange::SetAside, false)?;
        out.push_str(&msg);
        if !hand.is_empty() {
            done.aside = aside_dir(root, &previous).strip_prefix(root).unwrap_or(root).to_string_lossy().replace('\\', "/");
            done.changed_by_hand = hand;
        }
    }
    out.push_str(&format!("reading {src_str} ...\n"));
    set_progress("Reading the patch", 0, 0);
    let (files, code, mut info) = read_source(root, Path::new(&src_str))?;
    // a patch the user brought may say what it is called
    let own = info.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(name).to_string();
    entry.entry("label").or_insert(Value::String(own));
    out.push_str(&format!(
        "  {} RomFS file(s) changed, code.bin {}\n",
        files.len(),
        if code.is_some() { "changed" } else { "unchanged" }
    ));
    timing("compare packs");
    let mut report = Map::new();
    let mut ch = Changes::new();
    let members = derive_game_data(root, &files, &mut ch, &mut report)?;
    out.push_str(&format!(
        "  {} pack/arc member(s) changed\n",
        report["members_changed"].as_u64().unwrap_or(0)
    ));

    timing("hash and store");
    let changes: Vec<(&String, &Option<Vec<u8>>)> = ch.new.iter().collect();
    // the original stays in the store, so that it can be put back whatever happens
    let base_files: Vec<(String, Option<String>)> = in_parallel("Storing the changed files", &changes, |(rel, _)| {
        let p = root.join(rel);
        let d = if p.is_file() { Some(put_blob(root, &fs::read(&p).map_err(|e| format!("{rel}: {e}"))?)?) } else { None };
        Ok(((*rel).clone(), d))
    })
    .into_iter()
    .collect::<Result<_, String>>()?;
    let staged: Vec<(String, Option<String>)> = in_parallel("Storing the changed files", &changes, |(rel, d)| {
        Ok(((*rel).clone(), d.as_ref().map(|bytes| put_blob(root, bytes)).transpose()?))
    })
    .into_iter()
    .collect::<Result<_, String>>()?;

    let mut original_m = load_manifest(root, ORIGINAL)?;
    let old_m = read_json(&manifest_path(root, name));
    let old_code = fs::read(versions_dir(root).join(name).join("code").join("code.decompressed.bin")).ok();
    {
        let orig_files = original_m.get_mut("files").and_then(|v| v.as_object_mut()).unwrap();
        for (rel, d) in &base_files {
            if !orig_files.contains_key(rel) {
                orig_files.insert(rel.clone(), d.clone().map_or(Value::Null, Value::String));
            }
        }
    }
    write_json_indent1(&manifest_path(root, ORIGINAL), &original_m)?;
    write_json_indent1(
        &state_path(root),
        &json!({"active": ORIGINAL, "switching_to": name, "since": now_iso(), "importing": true}),
    )?;

    let td = versions_dir(root).join(format!("_tmp_assets_{}", std::process::id()));
    let _ = fs::remove_dir_all(&td);
    fs::create_dir_all(&td).map_err(|e| e.to_string())?;

    let mut ch2 = Changes::new();
    let derive_res = (|| -> Result<(), String> {
        timing("put patched files in place");
        in_parallel("Preparing the changed files", &staged, |(rel, dig)| place(root, rel, dig.as_deref())).into_iter().collect::<Result<Vec<()>, _>>()?;
        out.push_str("  converting changed assets ...\n");
        set_progress("Converting the changed assets", 0, 0);
        let mut all_members = members.clone();
        for k in ch.new.keys() {
            if k.starts_with("game_data/arcs/") {
                all_members.push(k.clone());
            }
        }
        derive_assets(root, &all_members, &td, &mut report);
        out.push_str("  exporting text banks ...\n");
        set_progress("Exporting the text banks", 0, 0);
        derive_text(root, &td, &mut report)?;
        Ok(())
    })();

    timing("put original files back");
    // Always restore retail game_data
    in_parallel("Putting the original files back", &base_files, |(rel, _)| {
        let _ = place(root, rel, manifest_file(&original_m, rel).flatten());
    });
    write_json_indent1(&state_path(root), &json!({"active": ORIGINAL, "since": now_iso()}))?;

    if derive_res.is_ok() {
        let mut tmp_files = Vec::new();
        walk_files(&td, &mut tmp_files);
        let made = in_parallel("Comparing the converted files", &tmp_files, |f| {
            let rel = f.strip_prefix(&td).unwrap().to_string_lossy().replace('\\', "/");
            let data = fs::read(f).map_err(|e| e.to_string())?;
            let same = is_content(&root.join(&rel), &data);
            Ok::<_, String>((rel, (!same).then_some(data)))
        });
        for r in made {
            if let (rel, Some(data)) = r? {
                ch2.new.insert(rel, Some(data));
            }
        }
    }
    let _ = fs::remove_dir_all(&td);
    derive_res?;
    ch.new.extend(ch2.new);

    let mut code_meta = Value::Null;
    if let Some(ref code_bytes) = code {
        out.push_str("  analysing the native code changes ...\n");
        set_progress("Analysing the code changes", 0, 0);
        let vdir = versions_dir(root).join(name).join("code");
        fs::create_dir_all(&vdir).map_err(|e| e.to_string())?;
        fs::write(vdir.join("code.decompressed.bin"), code_bytes).map_err(|e| e.to_string())?;
        let changes = analyse_code(root, code_bytes, &repo, &name.to_uppercase())?;
        write_json_indent1(&versions_dir(root).join(name).join("code_changes.json"), &changes)?;
        out.push_str("  disassembling (asm/) ...\n");
        set_progress("Disassembling the patched code", 0, 0);
        derive_asm(root, code_bytes, &mut ch, &mut report)?;
        code_meta = json!({
            "sha256": sha(code_bytes),
            "size": code_bytes.len(),
            "functions": changes["functions"].as_array().map(|a| a.len()).unwrap_or(0),
            "caves": changes["caves"].as_array().map(|a| a.len()).unwrap_or(0),
            "data_runs": changes["data"].as_array().map(|a| a.len()).unwrap_or(0),
            "changed_bytes": changes["changed_bytes"].as_u64().unwrap_or(0),
        });
    }

    timing("store results");
    let mut files_m = Map::new();
    {
        let orig_files = original_m.get_mut("files").and_then(|v| v.as_object_mut()).unwrap();
        let changes: Vec<(&String, &Option<Vec<u8>>, bool)> = ch.new.iter().map(|(rel, d)| (rel, d, orig_files.contains_key(rel))).collect();
        let stored = in_parallel("Storing the results", &changes, |(rel, d, known)| -> Result<(Value, Option<Value>), String> {
            let new = d.as_ref().map(|bytes| put_blob(root, bytes)).transpose()?.map_or(Value::Null, Value::String);
            let p = root.join(rel);
            let was = match known {
                true => None,
                false if p.is_file() => Some(Value::String(put_blob(root, &fs::read(&p).map_err(|e| e.to_string())?)?)),
                false => Some(Value::Null),
            };
            Ok((new, was))
        });
        for ((rel, _, _), r) in changes.iter().zip(stored) {
            let (new, was) = r?;
            files_m.insert((*rel).clone(), new);
            if let Some(was) = was {
                orig_files.insert((*rel).clone(), was);
            }
        }
    }
    write_json_indent1(&manifest_path(root, ORIGINAL), &original_m)?;

    let mut release_tag = String::new();
    info.insert("path".into(), Value::String(src_str.clone()));
    if fetched.is_some() && let Some(k) = crate::online::known(root, name) {
        release_tag = k.release.tag.clone();
        info.insert("release_tag".into(), k.release.tag.into());
    }
    let mut manifest = Map::new();
    manifest.insert("name".into(), Value::String(name.into()));
    manifest.insert("label".into(), entry["label"].clone());
    manifest.insert("imported_at".into(), Value::String(now_iso()));
    manifest.insert("source".into(), Value::Object(info));
    manifest.insert(
        "romfs_changed".into(),
        Value::Array(files.keys().cloned().map(Value::String).collect()),
    );
    manifest.insert("code".into(), code_meta.clone());
    manifest.insert("report".into(), Value::Object(report.clone()));
    let tracked_count = files_m.len();
    manifest.insert("files".into(), Value::Object(files_m));
    if let Some(old_files) = old_m.as_ref().and_then(|m| m.get("files")).and_then(|v| v.as_object()) {
        let cur_files = manifest["files"].as_object().unwrap();
        let gone = old_files.keys().filter(|k| !cur_files.contains_key(*k)).count();
        manifest.insert("dropped_since_last_import".into(), Value::from(gone));
    }
    write_json_indent1(&manifest_path(root, name), &Value::Object(manifest))?;
    cfg.insert(name.into(), Value::Object(entry));
    write_json_indent1(&sources_path(root), &Value::Object(cfg))?;

    let code_note = if let Some(cm) = code_meta.as_object() {
        format!(
            ", {} function(s) + {} cave(s) changed",
            cm["functions"].as_u64().unwrap_or(0),
            cm["caves"].as_u64().unwrap_or(0)
        )
    } else {
        String::new()
    };
    out.push_str(&format!("imported '{name}': {} tracked file(s){code_note}\n", thousands(tracked_count)));
    if let Some(ws) = report.get("warnings").and_then(|v| v.as_array()) {
        for w in ws.iter().take(10) {
            if let Some(s) = w.as_str() {
                out.push_str(&format!("  warning: {s}\n"));
            }
        }
    }
    timing("carry edits over");
    // the retail tree is in place and the old patch's files are still in the store
    if let Some(old) = &old_m {
        rebase_mod(root, name, old, old_code.as_deref(), &files, code.as_deref(), &mut done);
        done.from = old["source"]["release_tag"].as_str().unwrap_or_default().into();
    }
    done.to = release_tag;
    for l in done.lines() {
        out.push_str(&format!("  your edits: {l}\n"));
    }
    write_json_indent1(&UpdateReport::path(root, name), &serde_json::to_value(&done).map_err(|e| e.to_string())?)?;
    set_progress("Tidying up", 0, 0);
    gc_store(root);
    if use_after || previous == name {
        let (msg, _) = switch(root, name, false, false)?;
        out.push_str(&msg);
    } else if previous != ORIGINAL {
        out.push_str(&renew_names(root, false));
    }
    Ok(out)
}

// --------------------------------------------------------------------------- status & CLI

pub fn status_dict(root: &Path) -> Result<Value, String> {
    let st = state(root);
    let inst = installed(root);
    let cfg = sources(root);
    let mut order: Vec<String> = inst.clone();
    for k in cfg.keys() {
        if !order.contains(k) {
            order.push(k.clone());
        }
    }
    let mut versions = Vec::new();
    for n in order {
        let is_inst = inst.contains(&n);
        let mut item = Map::new();
        item.insert("name".into(), Value::String(n.clone()));
        item.insert("installed".into(), Value::Bool(is_inst));
        if n == ORIGINAL {
            item.insert("label".into(), Value::String("Original (retail Japanese)".into()));
        } else if is_inst {
            let m = load_manifest(root, &n)?;
            item.insert(
                "label".into(),
                cfg.get(&n).map(|c| c["label"].clone()).filter(Value::is_string).unwrap_or_else(|| n.as_str().into()),
            );
            item.insert("imported_at".into(), m.get("imported_at").cloned().unwrap_or(Value::Null));
            item.insert(
                "files".into(),
                Value::from(m.get("files").and_then(|v| v.as_object()).map(|o| o.len()).unwrap_or(0)),
            );
            item.insert(
                "romfs".into(),
                Value::from(m.get("romfs_changed").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0)),
            );
            item.insert("code".into(), m.get("code").cloned().unwrap_or(Value::Null));
            item.insert(
                "patch_version".into(),
                m.get("source").and_then(|s| s.get("patch_version")).cloned().unwrap_or(Value::Null),
            );
            let src_s = m.get("source").and_then(|s| s.get("path")).and_then(|v| v.as_str()).unwrap_or("");
            let src = Path::new(src_s);
            let cur = if src.is_file() { sha_file(src) } else { None };
            let exp_sha = m.get("source").and_then(|s| s.get("source_sha256")).and_then(|v| v.as_str());
            item.insert("source".into(), Value::String(src_s.to_string()));
            item.insert("outdated".into(), Value::Bool(cur.is_some() && cur.as_deref() != exp_sha));
        } else {
            let c = cfg.get(&n).and_then(|v| v.as_object());
            let lbl = c.and_then(|o| o.get("label")).and_then(|v| v.as_str()).unwrap_or(&n);
            let src = c.and_then(|o| o.get("source")).and_then(|v| v.as_str());
            item.insert("label".into(), Value::String(lbl.to_string()));
            item.insert("source".into(), src.map(|s| Value::String(s.to_string())).unwrap_or(Value::Null));
            item.insert("available".into(), Value::Bool(src.is_some_and(|s| Path::new(s).exists())));
        }
        versions.push(Value::Object(item));
    }
    Ok(json!({
        "active": active(root),
        "switching_to": st.get("switching_to").cloned().unwrap_or(Value::Null),
        "versions": versions,
    }))
}

pub fn run_cli(root: &Path, args: &[String]) -> ToolOut {
    let cmd = args.first().map(String::as_str).unwrap_or("status");
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };
    let res: Result<String, String> = (|| match cmd {
        "status" => {
            let as_json = rest.iter().any(|a| a == "--json");
            let st = status_dict(root)?;
            if as_json {
                return Ok(format!("{}\n", to_json_indent1(&st)));
            }
            let mut lines = Vec::new();
            let sw = st["switching_to"]
                .as_str()
                .map(|s| format!("  (unfinished switch to '{s}': run `use` again)"))
                .unwrap_or_default();
            lines.push(format!("active: {}{sw}", st["active"].as_str().unwrap_or(ORIGINAL)));
            for v in st["versions"].as_array().unwrap() {
                let name = v["name"].as_str().unwrap_or("");
                let mark = if Some(name) == st["active"].as_str() { "*" } else { " " };
                let label = v["label"].as_str().unwrap_or("");
                let mut line = format!(" {mark} {name:<10} {label}");
                let is_inst = v["installed"].as_bool().unwrap_or(false);
                if is_inst && name != ORIGINAL {
                    let c = v.get("code").and_then(|x| x.as_object());
                    let fns = c.and_then(|o| o.get("functions")).and_then(|x| x.as_u64()).unwrap_or(0);
                    let cvs = c.and_then(|o| o.get("caves")).and_then(|x| x.as_u64()).unwrap_or(0);
                    line.push_str(&format!(
                        "  [{} RomFS files, {} tracked files, {fns} functions + {cvs} caves changed; imported {}]",
                        v["romfs"].as_u64().unwrap_or(0),
                        v["files"].as_u64().unwrap_or(0),
                        v["imported_at"].as_str().unwrap_or("")
                    ));
                    if v["outdated"].as_bool().unwrap_or(false) {
                        line.push_str(&format!("\n              patch file changed since the import: run `import {name}`"));
                    }
                } else if !is_inst {
                    let avail = if v["available"].as_bool().unwrap_or(false) { "found" } else { "missing" };
                    let src = v["source"].as_str().unwrap_or("None");
                    if avail == "missing" && crate::online::SOURCES.iter().any(|s| s.0 == name) {
                        line.push_str(&format!("  (not imported; `import {name}` downloads it)"));
                    } else {
                        line.push_str(&format!("  (not imported; source {avail}: {src})"));
                    }
                }
                lines.push(line);
            }
            Ok(format!("{}\n", lines.join("\n")))
        }
        "active" => Ok(format!("{}\n", active(root))),
        "use" => {
            let mut name = None;
            let mut on = OnChange::Refuse;
            for a in rest {
                if a == "--force" {
                    on = OnChange::Overwrite;
                } else if a == "--set-aside" {
                    on = OnChange::SetAside;
                } else if !a.starts_with('-') && name.is_none() {
                    name = Some(a.as_str());
                }
            }
            let target = name.ok_or("missing version name")?;
            let (msg, ..) = switch_with(root, target, on, false)?;
            Ok(msg)
        }
        "import" => {
            let mut name = None;
            let mut source: Option<PathBuf> = None;
            let mut label: Option<String> = None;
            let mut use_after = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--from" => {
                        i += 1;
                        source = rest.get(i).map(PathBuf::from);
                    }
                    "--label" => {
                        i += 1;
                        label = rest.get(i).cloned();
                    }
                    "--use" => use_after = true,
                    s if !s.starts_with('-') && name.is_none() => name = Some(s),
                    other => return Err(format!("unrecognized argument: {other}")),
                }
                i += 1;
            }
            let target = name.ok_or("missing version name")?;
            import_version(root, target, source.as_deref(), label.as_deref(), use_after)
        }
        "functions" => {
            let mut name = None;
            let mut as_json = false;
            for a in rest {
                if a == "--json" {
                    as_json = true;
                } else if !a.starts_with('-') && name.is_none() {
                    name = Some(a.as_str());
                }
            }
            let act = active(root);
            let target = name.unwrap_or_else(|| if act != ORIGINAL { act.as_str() } else { "en" });
            let ch = code_changes(root, Some(target));
            if as_json {
                return Ok(format!("{}\n", to_json_indent1(&ch)));
            }
            let mut lines = Vec::new();
            let fns = ch.get("functions").and_then(|v| v.as_array());
            let cvs = ch.get("caves").and_then(|v| v.as_array());
            let dat = ch.get("data").and_then(|v| v.as_array());
            if let Some(arr) = fns {
                for f in arr {
                    lines.push(format!(
                        "{:08X} {:<8} {:>5} B  {}",
                        f["address"].as_u64().unwrap_or(0),
                        f["kind"].as_str().unwrap_or(""),
                        f["changed_bytes"].as_u64().unwrap_or(0),
                        f["name"].as_str().unwrap_or("")
                    ));
                }
            }
            if let Some(arr) = cvs {
                for c in arr {
                    lines.push(format!(
                        "{:08X} cave     {:>5} B  {}  {}",
                        c["address"].as_u64().unwrap_or(0),
                        c["size"].as_u64().unwrap_or(0),
                        c["name"].as_str().unwrap_or(""),
                        c.get("note").and_then(|v| v.as_str()).unwrap_or("")
                    ));
                }
            }
            lines.push(format!(
                "{} functions, {} caves, {} data runs",
                fns.map(|a| a.len()).unwrap_or(0),
                cvs.map(|a| a.len()).unwrap_or(0),
                dat.map(|a| a.len()).unwrap_or(0)
            ));
            Ok(format!("{}\n", lines.join("\n")))
        }
        other => Err(format!("unknown subcommand '{other}'")),
    })();
    match res {
        Ok(stdout) => ToolOut { stdout, stderr: String::new(), code: 0 },
        Err(msg) => ToolOut { stdout: String::new(), stderr: format!("error: {msg}\n"), code: 1 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_and_ips_round_trip() {
        // IPS: write "HI" at offset 2, RLE '!' x3 at offset 5
        let base = b"0123456789";
        let mut ips = b"PATCH".to_vec();
        ips.extend_from_slice(&[0, 0, 2, 0, 2, b'H', b'I']);
        ips.extend_from_slice(&[0, 0, 5, 0, 0, 0, 3, b'!']);
        ips.extend_from_slice(b"EOF");
        let got = apply_ips(base, &ips).unwrap();
        assert_eq!(&got, b"01HI4!!!89");
    }

    #[test]
    fn runs_merges_within_gap() {
        let a = vec![0u8; 32];
        let mut b = a.clone();
        b[2] = 1;
        b[6] = 2; // within gap=8
        b[20] = 3; // separate run
        assert_eq!(runs(&a, &b, 8), vec![(2, 7), (20, 21)]);
    }
}
