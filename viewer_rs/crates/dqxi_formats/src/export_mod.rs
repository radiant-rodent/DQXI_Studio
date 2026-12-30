//! Turn a `mod/` workspace into Luma3DS LayeredFS, a 4 GiB `.3ds` image, or an installable `.cia`.
//! Port of `tools/export_mod.py`.

use crate::paths::Shown;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::check_armv6k;
use crate::ctr_cia;
use crate::game_version as gv;
use crate::luma_check;
use crate::romfs_write::{self, RomFsIndex};
use crate::tools::ToolOut;

pub const RETAIL_ROM_SHA256: &str = "0f04b51bc6dc145106fb7bc957fa41991cd02d89e0af2c8775db9d12a37a9b74";
pub const RETAIL_ROMFS_SHA256: &str = "8c108be136c23c57749fba24443038b71a30ffddf66f028d05f9252d1c4822bc";
pub const RETAIL_CODE_SHA256: &str = "dfcd1b7ad170eab3932abfaa702b694e6673dc0a8744bfc070765cc8c8cc24d8";
pub const RETAIL_CODE_SIZE: usize = 7_090_176;
pub const TARGET_ROM_SIZE: u64 = 4_294_967_296;
const MEDIA_UNIT: u64 = 0x200;
const NCCH0_OFFSET: u64 = 0x4000;
const CHUNK: usize = 16 * 1024 * 1024;
const CHANGE_RUN_GAP: usize = 8;
const IPS_MAX_RECORD: usize = 0xFFFF;

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

fn sha256_bytes(data: &[u8]) -> String {
    gv::sha(data)
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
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
    Ok(s)
}

fn sha256_region(f: &mut File, offset: u64, size: u64) -> Result<String, String> {
    f.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut left = size;
    while left > 0 {
        let take = left.min(CHUNK as u64) as usize;
        let n = f.read(&mut buf[..take]).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err(format!("unexpected end of file at 0x{:X}", offset + size - left));
        }
        h.update(&buf[..n]);
        left -= n as u64;
    }
    let d = h.finalize();
    let mut s = String::with_capacity(64);
    for b in d {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    Ok(s)
}

fn utc_now_iso() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let h = rem / 3600;
    let m = (rem % 3600) / 60;
    let s = rem % 60;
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
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

fn thousands(n: u64) -> String {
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

// --------------------------------------------------------------------------- IPS

pub fn make_ips(original: &[u8], patched: &[u8]) -> Result<Vec<u8>, String> {
    if original.len() != patched.len() {
        return Err("IPS patches need equal-length code images".into());
    }
    let mut out = b"PATCH".to_vec();
    let n = original.len();
    let mut i = 0usize;
    let mut records = 0usize;
    while i < n {
        if original[i] == patched[i] {
            i += 1;
            continue;
        }
        let start = i;
        let mut last = i;
        let mut j = i + 1;
        while j < n && j - start < IPS_MAX_RECORD {
            if original[j] != patched[j] {
                last = j;
            } else if j - last > CHANGE_RUN_GAP {
                break;
            }
            j += 1;
        }
        let end = last + 1;
        let len = end - start;
        out.push(((start >> 16) & 0xFF) as u8);
        out.push(((start >> 8) & 0xFF) as u8);
        out.push((start & 0xFF) as u8);
        out.push(((len >> 8) & 0xFF) as u8);
        out.push((len & 0xFF) as u8);
        out.extend_from_slice(&patched[start..end]);
        records += 1;
        i = end;
    }
    if records == 0 {
        return Err("no code differences; refusing to write an empty IPS".into());
    }
    out.extend_from_slice(b"EOF");
    Ok(out)
}

pub fn apply_ips(original: &[u8], ips: &[u8]) -> Result<Vec<u8>, String> {
    if ips.len() < 5 || &ips[..5] != b"PATCH" {
        return Err("not an IPS patch (missing PATCH magic)".into());
    }
    let mut data = original.to_vec();
    let mut pos = 5usize;
    while pos < ips.len() {
        if ips.get(pos..pos + 3) == Some(b"EOF") {
            return Ok(data);
        }
        if pos + 5 > ips.len() {
            return Err("truncated IPS record header".into());
        }
        let offset = ((ips[pos] as usize) << 16) | ((ips[pos + 1] as usize) << 8) | (ips[pos + 2] as usize);
        let size = u16::from_be_bytes([ips[pos + 3], ips[pos + 4]]) as usize;
        pos += 5;
        if size == 0 {
            return Err("RLE IPS records are not used by this exporter".into());
        }
        if offset + size > data.len() || pos + size > ips.len() {
            return Err("IPS record runs past the end of code.bin".into());
        }
        data[offset..offset + size].copy_from_slice(&ips[pos..pos + size]);
        pos += size;
    }
    Err("IPS patch has no EOF marker".into())
}

// --------------------------------------------------------------------------- mod loading

struct ModFile {
    path: String,
    source: PathBuf,
    rel: PathBuf,
}

struct ModCode {
    path: PathBuf,
    changed: bool,
    size: usize,
    sha256: Option<String>,
}

struct LoadedMod {
    name: String,
    version: String,
    author: String,
    description: String,
    romfs_files: Vec<ModFile>,
    code: ModCode,
}

fn walk_sorted(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk_sorted(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

fn load_mod(root: &Path, mod_dir: &Path, log: &dyn Fn(String)) -> Result<LoadedMod, String> {
    let mut name = String::new();
    let mut version = String::new();
    let mut author = String::new();
    let mut description = String::new();

    let meta_file = mod_dir.join("mod.json");
    if meta_file.is_file() {
        let text = fs::read_to_string(&meta_file).map_err(|e| format!("cannot read {}: {e}", meta_file.shown()))?;
        let raw: Value = serde_json::from_str(&text).map_err(|e| format!("cannot read {}: {e}", meta_file.shown()))?;
        let obj = raw.as_object().ok_or("mod/mod.json must contain a JSON object")?;
        let read_str = |k: &str| -> Result<String, String> {
            match obj.get(k) {
                None | Some(Value::Null) => Ok(String::new()),
                Some(Value::String(s)) => Ok(s.trim().to_string()),
                Some(Value::Number(n)) => Ok(n.to_string()),
                Some(_) => Err(format!("mod.json field '{k}' must be a string")),
            }
        };
        name = read_str("name")?;
        version = read_str("version")?;
        author = read_str("author")?;
        description = read_str("description")?;
        let known = ["name", "version", "author", "description", "title_id"];
        let mut unknown: Vec<&str> = obj.keys().map(String::as_str).filter(|k| !known.contains(k)).collect();
        unknown.sort();
        if !unknown.is_empty() {
            log(format!("  note: ignoring unknown mod.json keys: {}", unknown.join(", ")));
        }
    } else if mod_dir.is_dir() {
        log("  note: the mod has no name yet (it gets one when you share it)".into());
    }

    let romfs_root = mod_dir.join("romfs");
    let mut mod_files = Vec::new();
    if romfs_root.is_dir() {
        let mut all = Vec::new();
        walk_sorted(&romfs_root, &mut all);
        all.sort();
        for src in all {
            let rel = src.strip_prefix(&romfs_root).unwrap().to_path_buf();
            let path = format!("/{}", rel.to_string_lossy().replace('\\', "/"));
            mod_files.push(ModFile { path, source: src, rel });
        }
    }

    let code_file = mod_dir.join("code").join("code.bin");
    let mut code = ModCode { path: code_file.clone(), changed: false, size: 0, sha256: None };
    if code_file.is_file() {
        let size = fs::metadata(&code_file).map_err(|e| e.to_string())?.len() as usize;
        if size != RETAIL_CODE_SIZE {
            return Err(format!(
                "mod/code/code.bin is {} bytes; a native replacement must keep the retail decompressed size ({}) because the ExHeader code-set sizes are not rewritten.",
                thousands(size as u64),
                thousands(RETAIL_CODE_SIZE as u64)
            ));
        }
        let digest = sha256_file(&code_file)?;
        code.changed = digest != RETAIL_CODE_SHA256;
        code.size = size;
        code.sha256 = Some(digest);
    }

    // Active non-retail game version base
    let gv_name = gv::active(root);
    if gv_name != gv::ORIGINAL {
        let overrides = gv::romfs_overrides(root, Some(&gv_name));
        let vcode = gv::code_path(root, Some(&gv_name));
        let retail_code = gv::retail_code_path(root);
        let vcode_opt = if vcode != retail_code && vcode.is_file() { Some(vcode) } else { None };
        let have: BTreeSet<String> = mod_files.iter().map(|m| m.path.clone()).collect();
        let mut added = 0usize;
        for (path, blob) in overrides {
            if !have.contains(&path) {
                let rel = PathBuf::from(path.trim_start_matches('/'));
                mod_files.push(ModFile { path, source: blob, rel });
                added += 1;
            }
        }
        mod_files.sort_by(|a, b| a.path.cmp(&b.path));
        if !code.changed
            && let Some(ref vc) = vcode_opt {
                let digest = sha256_file(vc)?;
                let sz = fs::metadata(vc).map_err(|e| e.to_string())?.len() as usize;
                code.path = vc.clone();
                code.changed = digest != RETAIL_CODE_SHA256;
                code.size = sz;
                code.sha256 = Some(digest);
            }
        let which = if vcode_opt.as_ref().is_some_and(|v| *v == code.path) { "its" } else { "the mod" };
        log(format!("  game version '{gv_name}': {added} RomFS file(s) and {which} code.bin come from the version base"));
    }

    Ok(LoadedMod { name, version, author, description, romfs_files: mod_files, code })
}

/// Whose translation the exported game contains, for the README files that travel with a mod.
fn base_credit(version: &str) -> String {
    match version {
        crate::wtt::NAME => format!(
            "Contains the English translation by the World Tree Translation team ({}), {}. They did not make this mod.\n",
            crate::wtt::TEAM,
            crate::wtt::PAGE
        ),
        "en" => "Contains the mostly AI-assisted English translation by radiant-rodent.\n".into(),
        _ => String::new(),
    }
}

struct Change {
    path: String,
    rel: PathBuf,
    size: u64,
    original_size: u64,
    offset: Option<u64>,
    add: bool,
    sha256: String,
    data: Vec<u8>,
}

fn collect_changes(m: &LoadedMod, index: &RomFsIndex, log: &dyn Fn(String)) -> Result<Vec<Change>, String> {
    let mut changes = Vec::new();
    let mut f = File::open(&index.path).map_err(|e| e.to_string())?;
    for item in &m.romfs_files {
        let data = fs::read(&item.source).map_err(|e| format!("{}: {e}", item.source.shown()))?;
        match index.files.get(&item.path) {
            None => {
                log(format!("  new file: {} (added to the RomFS tree)", item.path));
                changes.push(Change {
                    path: item.path.clone(),
                    rel: item.rel.clone(),
                    size: data.len() as u64,
                    original_size: 0,
                    offset: None,
                    add: true,
                    sha256: sha256_bytes(&data),
                    data,
                });
            }
            Some(entry) => {
                f.seek(SeekFrom::Start(index.data_start() + entry.offset)).map_err(|e| e.to_string())?;
                let mut orig = vec![0u8; entry.size as usize];
                f.read_exact(&mut orig).map_err(|_| format!("short read for retail RomFS file {}", item.path))?;
                if orig == data {
                    log(format!("  unchanged: {} (not copied)", item.path));
                    continue;
                }
                changes.push(Change {
                    path: item.path.clone(),
                    rel: item.rel.clone(),
                    size: data.len() as u64,
                    original_size: entry.size,
                    offset: Some(entry.offset),
                    add: false,
                    sha256: sha256_bytes(&data),
                    data,
                });
            }
        }
    }
    Ok(changes)
}

// --------------------------------------------------------------------------- targets

fn build_luma(
    root: &Path,
    m: &LoadedMod,
    changes: &[Change],
    out_dir: &Path,
    title_id: &str,
    code_mode: &str,
    allow_new: bool,
) -> Result<Value, String> {
    let luma_root = out_dir.join("luma");
    let adds: Vec<&str> = changes.iter().filter(|c| c.add).map(|c| c.path.as_str()).collect();
    if !adds.is_empty() && !allow_new {
        let sample: Vec<&str> = adds.into_iter().take(8).collect();
        return Err(format!(
            "Luma3DS LayeredFS can only replace RomFS paths that already exist; it never mounts added ones. New file(s) not supported on this target: {}. Export with --target 3ds or cia instead to add files.",
            sample.join(", ")
        ));
    }
    if luma_root.exists() {
        fs::remove_dir_all(&luma_root).map_err(|e| e.to_string())?;
    }
    let title_root = luma_root.join("titles").join(title_id);
    let romfs_root = title_root.join("romfs");
    fs::create_dir_all(&romfs_root).map_err(|e| e.to_string())?;

    let mut written = Vec::new();
    for c in changes {
        let target = romfs_root.join(&c.rel);
        if let Some(p) = target.parent() {
            fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        fs::write(&target, &c.data).map_err(|e| e.to_string())?;
        written.push(json!({
            "path": c.path,
            "file": target.to_string_lossy(),
            "size": c.data.len(),
            "sha256": c.sha256,
        }));
    }

    let mut native = json!({"changed": m.code.changed, "format": Value::Null, "file": Value::Null, "bytes": 0});
    if m.code.changed {
        let retail = fs::read(gv::retail_code_path(root)).map_err(|e| e.to_string())?;
        let patched = fs::read(&m.code.path).map_err(|e| e.to_string())?;
        let exheader = fs::read(root.join("original").join("exheader.bin")).map_err(|e| e.to_string())?;
        let problems = luma_check::check(&patched, &retail, &exheader)?;
        if !problems.is_empty() {
            return Err(format!(
                "this code.bin would crash a real 3DS with Luma's game patching: {}. Move the code cave (see tools/luma_check.py).",
                problems.join("; ")
            ));
        }
        if code_mode == "bin" {
            let target = title_root.join("code.bin");
            fs::copy(&m.code.path, &target).map_err(|e| e.to_string())?;
            native = json!({
                "changed": true,
                "format": "bin",
                "file": target.to_string_lossy(),
                "bytes": patched.len(),
                "sha256": m.code.sha256,
            });
        } else {
            let ips = make_ips(&retail, &patched)?;
            let target = title_root.join("code.ips");
            fs::write(&target, &ips).map_err(|e| e.to_string())?;
            let rebuilt = apply_ips(&retail, &ips)?;
            if rebuilt != patched {
                return Err("the generated code.ips does not reproduce mod/code/code.bin".into());
            }
            let diffs = retail.iter().zip(patched.iter()).filter(|(a, b)| a != b).count();
            native = json!({
                "changed": true,
                "format": "ips",
                "file": target.to_string_lossy(),
                "bytes": ips.len(),
                "sha256": sha256_bytes(&ips),
                "changed_bytes": diffs,
            });
        }
    }

    let name = if m.name.is_empty() { "unnamed mod" } else { &m.name };
    let version = if m.version.is_empty() { "?" } else { &m.version };
    let author = if m.author.is_empty() { "?" } else { &m.author };
    let base = base_credit(&gv::active(root));
    let readme = format!(
        "{name} {version} by {author}\n{base}\
         Exported for Luma3DS LayeredFS, title ID {title_id}.\n\n\
         Installation:\n\
         1. Copy the whole 'luma' folder to the root of your SD card and merge it.\n\
         \x20  Result: /luma/titles/{title_id}/romfs/ and, if present, code.ips.\n\
         2. Power on while holding SELECT, enable 'Enable game patching', press START.\n\
         3. Launch Dragon Quest XI.\n\n\
         code.ips/code.bin replace the *decompressed* native executable; never keep\n\
         both files in the title folder.  LayeredFS cannot add new RomFS paths;\n\
         only existing files are replaced here.  To add files use the full-image\n\
         targets (out/3ds/DQXI_modded.3ds or the CIA), which rebuild the RomFS.\n"
    );
    crate::extract::write_text(&luma_root.join("README.txt"), &readme).map_err(|e| e.to_string())?;

    // Round-trip check
    let mut expected_set = BTreeSet::new();
    for item in &written {
        let fpath = Path::new(item["file"].as_str().unwrap());
        let back = fs::read(fpath).map_err(|e| e.to_string())?;
        if sha256_bytes(&back) != item["sha256"].as_str().unwrap() {
            return Err(format!("Luma output {} does not round-trip", fpath.shown()));
        }
        expected_set.insert(item["path"].as_str().unwrap().to_string());
    }
    let mut actual_files = Vec::new();
    walk_sorted(&romfs_root, &mut actual_files);
    let actual_set: BTreeSet<String> = actual_files
        .iter()
        .map(|p| format!("/{}", p.strip_prefix(&romfs_root).unwrap().to_string_lossy().replace('\\', "/")))
        .collect();
    if expected_set != actual_set {
        return Err("Luma output contains files that are not in the change list".into());
    }
    if title_root.join("code.bin").exists() && title_root.join("code.ips").exists() {
        return Err("Luma output has both code.bin and code.ips".into());
    }

    Ok(json!({
        "dir": luma_root.to_string_lossy(),
        "title_dir": title_root.to_string_lossy(),
        "files": written,
        "code": native,
        "valid": true,
    }))
}

fn validate_3ds(
    path: &Path,
    expected_files: &BTreeMap<&str, &[u8]>,
    code_sha256: Option<&str>,
    expect_retail: bool,
    romfs_copy: Option<&Path>,
) -> Result<Value, String> {
    let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size != TARGET_ROM_SIZE {
        return Err(format!("{}: size {size} != {TARGET_ROM_SIZE}", path.shown()));
    }
    let rom_sha = sha256_file(path)?;
    if expect_retail && rom_sha != RETAIL_ROM_SHA256 {
        return Err(format!("an empty mod must reproduce the retail image; got {rom_sha}, expected {RETAIL_ROM_SHA256}"));
    }
    if !expect_retail && rom_sha == RETAIL_ROM_SHA256 {
        return Err("image is byte-identical to retail but the mod has changes".into());
    }

    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let mut ncsd_head = [0u8; 0x200];
    f.read_exact(&mut ncsd_head).map_err(|e| e.to_string())?;
    if &ncsd_head[0x100..0x104] != b"NCSD" {
        return Err("output is not an NCSD (.3ds) image".into());
    }
    let mut parts = Vec::new();
    let mut used = 0u64;
    for i in 0..8 {
        let off = u32le(&ncsd_head, 0x120 + i * 8) as u64 * MEDIA_UNIT;
        let sz = u32le(&ncsd_head, 0x124 + i * 8) as u64 * MEDIA_UNIT;
        if sz != 0 {
            if off < used {
                return Err("NCSD partitions overlap".into());
            }
            if off + sz > size {
                return Err("NCSD partition runs past the end of the image".into());
            }
            used = off + sz;
            parts.push(json!({"index": i, "offset": off, "size": sz}));
        }
    }
    if parts.is_empty() || parts[0]["index"].as_u64() != Some(0) {
        return Err("NCSD partition 0 is missing".into());
    }

    f.seek(SeekFrom::Start(NCCH0_OFFSET)).map_err(|e| e.to_string())?;
    let mut ncch_head = [0u8; 0x200];
    f.read_exact(&mut ncch_head).map_err(|e| e.to_string())?;
    if &ncch_head[0x100..0x104] != b"NCCH" {
        return Err("no NCCH magic at 0x4100".into());
    }
    let content_size = u32le(&ncch_head, 0x104) as u64 * MEDIA_UNIT;
    let program_id = u64le(&ncch_head, 0x118);
    if NCCH0_OFFSET + content_size > size || content_size != parts[0]["size"].as_u64().unwrap() {
        return Err("NCCH content size disagrees with NCSD partition 0".into());
    }
    let exheader_size = u32le(&ncch_head, 0x180) as usize;
    let logo_offset = u32le(&ncch_head, 0x198) as u64 * MEDIA_UNIT;
    let logo_size = u32le(&ncch_head, 0x19C) as usize * MEDIA_UNIT as usize;
    let exefs_offset = u32le(&ncch_head, 0x1A0) as u64 * MEDIA_UNIT;
    let exefs_size = u32le(&ncch_head, 0x1A4) as u64 * MEDIA_UNIT;
    let exefs_hash_size = u32le(&ncch_head, 0x1A8) as usize * MEDIA_UNIT as usize;
    let romfs_offset = u32le(&ncch_head, 0x1B0) as u64 * MEDIA_UNIT;
    let romfs_size = u32le(&ncch_head, 0x1B4) as u64 * MEDIA_UNIT;
    let romfs_hash_size = u32le(&ncch_head, 0x1B8) as u64 * MEDIA_UNIT;

    let mut exheader = vec![0u8; exheader_size];
    f.seek(SeekFrom::Start(NCCH0_OFFSET + 0x200)).map_err(|e| e.to_string())?;
    f.read_exact(&mut exheader).map_err(|e| e.to_string())?;
    if Sha256::digest(&exheader).as_slice() != &ncch_head[0x160..0x180] {
        return Err("NCCH ExHeader SHA-256 mismatch".into());
    }
    let mut logo = vec![0u8; logo_size];
    f.seek(SeekFrom::Start(NCCH0_OFFSET + logo_offset)).map_err(|e| e.to_string())?;
    f.read_exact(&mut logo).map_err(|e| e.to_string())?;
    if Sha256::digest(&logo).as_slice() != &ncch_head[0x130..0x150] {
        return Err("NCCH logo SHA-256 mismatch".into());
    }

    // ExeFS
    let exefs_base = NCCH0_OFFSET + exefs_offset;
    let mut exefs_head = [0u8; 0x200];
    f.seek(SeekFrom::Start(exefs_base)).map_err(|e| e.to_string())?;
    f.read_exact(&mut exefs_head).map_err(|e| e.to_string())?;
    if Sha256::digest(&exefs_head[..exefs_hash_size]).as_slice() != &ncch_head[0x1C0..0x1E0] {
        return Err("NCCH ExeFS superblock SHA-256 mismatch".into());
    }
    let mut code_img_opt = None;
    for i in 0..10 {
        let raw = &exefs_head[i * 16..(i + 1) * 16];
        let end = raw[..8].iter().position(|&b| b == 0).unwrap_or(8);
        let ename = String::from_utf8_lossy(&raw[..end]).into_owned();
        let eoff = u32le(raw, 8) as u64;
        let esz = u32le(raw, 12) as usize;
        if ename.is_empty() || esz == 0 {
            continue;
        }
        if 0x200 + eoff + esz as u64 > exefs_size {
            return Err(format!("ExeFS entry {ename} runs past the ExeFS region"));
        }
        let mut data = vec![0u8; esz];
        f.seek(SeekFrom::Start(exefs_base + 0x200 + eoff)).map_err(|e| e.to_string())?;
        f.read_exact(&mut data).map_err(|e| e.to_string())?;
        let stored = &exefs_head[0x1E0 - i * 0x20..0x200 - i * 0x20];
        if Sha256::digest(&data).as_slice() != stored {
            return Err(format!("ExeFS entry {ename} SHA-256 mismatch"));
        }
        if ename == ".code" {
            code_img_opt = Some(crate::blz::decompress(&data).map_err(|e| e.to_string())?);
        }
    }
    let code_img = code_img_opt.ok_or("ExeFS has no .code entry")?;
    if code_img.len() != RETAIL_CODE_SIZE {
        return Err("rebuilt code.bin changed the uncompressed code size".into());
    }
    let code_uncomp_sha = sha256_bytes(&code_img);
    if let Some(want) = code_sha256
        && code_uncomp_sha != want {
            return Err("the rebuilt image does not contain the requested code.bin".into());
        }

    // RomFS superblock + full IVFC
    let romfs_base = NCCH0_OFFSET + romfs_offset;
    let sb = sha256_region(&mut f, romfs_base, romfs_hash_size)?;
    let sb_want: String = ncch_head[0x1E0..0x200].iter().map(|b| format!("{b:02x}")).collect();
    if sb != sb_want {
        return Err("NCCH RomFS superblock SHA-256 mismatch".into());
    }
    let ivfc = romfs_write::verify_ivfc_at(&mut f, romfs_base)?;
    if !ivfc.ok {
        return Err("RomFS IVFC hashes are invalid".into());
    }
    if let Some(rc) = romfs_copy {
        let rc_sha = sha256_file(rc)?;
        let img_sha = sha256_region(&mut f, romfs_base, romfs_size)?;
        if img_sha != rc_sha {
            return Err("image RomFS differs from the validated romfs.bin".into());
        }
    }
    if !expected_files.is_empty() {
        let idx = RomFsIndex::open(path, romfs_base)?;
        for (&rpath, &want_data) in expected_files {
            let actual = idx.read(rpath)?;
            if actual != want_data {
                return Err(format!("rebuilt RomFS content mismatch for {rpath}"));
            }
        }
    }

    Ok(json!({
        "path": path.to_string_lossy(),
        "size": size,
        "sha256": rom_sha,
        "title_id": format!("{program_id:016X}"),
        "content_size": content_size,
        "code_uncompressed_size": code_img.len(),
        "code_uncompressed_sha256": code_uncomp_sha,
        "exheader_hash_ok": true,
        "logo_hash_ok": true,
        "romfs_superblock_ok": true,
        "ivfc": ivfc,
        "ok": true,
    }))
}

fn build_3ds(
    root: &Path,
    changes: &[Change],
    code: &ModCode,
    out_dir: &Path,
    no_rom: bool,
    log: &dyn Fn(String),
) -> Result<Value, String> {
    let dir_3ds = out_dir.join("3ds");
    fs::create_dir_all(&dir_3ds).map_err(|e| e.to_string())?;
    let romfs_out = dir_3ds.join("romfs.bin");
    let orig_dir = root.join("original");
    let orig_romfs = orig_dir.join("romfs.bin");

    let mut placements = Vec::new();
    if !changes.is_empty() {
        log("Building patched RomFS ...".into());
        let src_sha = sha256_file(&orig_romfs)?;
        if src_sha != RETAIL_ROMFS_SHA256 {
            return Err(format!("original/romfs.bin hash {src_sha} is not the retail baseline"));
        }
        let sz = fs::metadata(&orig_romfs).map_err(|e| e.to_string())?.len();
        log(format!("  copying original/romfs.bin ({:.2} GB) ...", sz as f64 / 1e9));
        fs::copy(&orig_romfs, &romfs_out).map_err(|e| e.to_string())?;

        for c in changes {
            if c.add {
                continue;
            }
            let pl = romfs_write::write_romfs_file(&romfs_out, c.offset.unwrap(), c.original_size, &c.data)?;
            let note = if pl.relocated { " (appended at the end of the RomFS)" } else { "" };
            log(format!(
                "  wrote {}: {} -> {} bytes{note}",
                c.path,
                thousands(c.original_size),
                thousands(c.data.len() as u64)
            ));
            placements.push(json!({"path": c.path, "offset": pl.offset, "size": pl.size, "relocated": pl.relocated}));
        }
        let additions: Vec<(String, Vec<u8>)> = changes.iter().filter(|c| c.add).map(|c| (c.path.clone(), c.data.clone())).collect();
        if !additions.is_empty() {
            if changes.iter().any(|c| !c.add) {
                log("  rebuilding RomFS IVFC hash tree for the grown files ...".into());
                romfs_write::rebuild_ivfc(&romfs_out)?;
            }
            log(format!("  adding {} new file(s): rebuilding the Level-3 metadata/hash tables ...", additions.len()));
            let (added_pl, _) = romfs_write::rebuild_metadata(&romfs_out, &additions)?;
            for p in added_pl {
                placements.push(json!({"path": p.path, "offset": p.offset, "size": p.size, "relocated": true}));
            }
        } else {
            log("  rebuilding RomFS IVFC hash tree ...".into());
            let rep = romfs_write::rebuild_ivfc(&romfs_out)?;
            let chk = romfs_write::verify_ivfc(&romfs_out)?;
            if !chk.ok {
                return Err("patched RomFS failed IVFC verification".into());
            }
            log(format!("  IVFC OK ({} data blocks)", thousands(rep.data_blocks)));
        }
    } else {
        log("No RomFS changes: copying the retail RomFS unchanged ...".into());
        fs::copy(&orig_romfs, &romfs_out).map_err(|e| e.to_string())?;
        if sha256_file(&romfs_out)? != RETAIL_ROMFS_SHA256 {
            return Err("retail RomFS copy does not hash to the baseline".into());
        }
    }

    let romfs_sha = sha256_file(&romfs_out)?;
    let retail_identical = changes.is_empty() && !code.changed;
    if no_rom {
        if !changes.is_empty() {
            let idx = RomFsIndex::open(&romfs_out, 0)?;
            for c in changes {
                if idx.read(&c.path)? != c.data {
                    return Err(format!("patched romfs.bin does not contain {}", c.path));
                }
            }
        }
        return Ok(json!({
            "romfs": romfs_out.to_string_lossy(),
            "romfs_sha256": romfs_sha,
            "placements": placements,
            "rom": Value::Null,
            "retail_identical": retail_identical,
            "valid": true,
            "note": "--no-rom: only the validated out/3ds/romfs.bin was produced",
        }));
    }

    let out_rom = dir_3ds.join("DQXI_modded.3ds");
    log("Repacking cartridge ...".into());
    let custom_code = if code.changed { Some(code.path.as_path()) } else { None };
    ctr_cia::repack_rom(&orig_dir, &out_rom, custom_code, !changes.is_empty(), Some(&romfs_out), log)?;

    let expected: BTreeMap<&str, &[u8]> = changes.iter().map(|c| (c.path.as_str(), c.data.as_slice())).collect();
    let want_code = if code.changed { code.sha256.as_deref() } else { Some(RETAIL_CODE_SHA256) };
    let val = validate_3ds(&out_rom, &expected, want_code, retail_identical, Some(&romfs_out))?;
    Ok(json!({
        "romfs": romfs_out.to_string_lossy(),
        "romfs_sha256": romfs_sha,
        "placements": placements,
        "rom": out_rom.to_string_lossy(),
        "rom_sha256": val["sha256"],
        "rom_bytes": val["size"],
        "retail_identical": retail_identical,
        "validation": val,
        "valid": true,
    }))
}

fn build_cia_target(
    root: &Path,
    m: &LoadedMod,
    changes: &[Change],
    out_dir: &Path,
    title_id: &str,
    built_3ds: Option<&Value>,
    log: &dyn Fn(String),
) -> Result<Value, String> {
    let cia_dir = out_dir.join("cia");
    fs::create_dir_all(&cia_dir).map_err(|e| e.to_string())?;
    let stale = cia_dir.join("BLOCKED.md");
    if stale.exists() {
        let _ = fs::remove_file(&stale);
    }
    let owned_3ds;
    let image = match built_3ds {
        Some(v) => v,
        None => {
            log("Building the .3ds image the CIA is made from ...".into());
            owned_3ds = build_3ds(root, changes, &m.code, out_dir, false, log)?;
            &owned_3ds
        }
    };
    let rom = PathBuf::from(image["rom"].as_str().ok_or("missing .3ds rom path")?);
    let cia_path = cia_dir.join("DQXI_modded.cia");
    if cia_path.exists() {
        let _ = fs::remove_file(&cia_path);
    }
    let rom_sz = fs::metadata(&rom).map_err(|e| e.to_string())?.len();
    log(format!("Building CIA from {} ({:.2} GB) ...", rom.file_name().unwrap().to_string_lossy(), rom_sz as f64 / 1e9));
    let res = ctr_cia::build_cia(root, &rom, &cia_path, log)?;

    let name = if m.name.is_empty() { "unnamed mod" } else { &m.name };
    let version = if m.version.is_empty() { "?" } else { &m.version };
    let author = if m.author.is_empty() { "?" } else { &m.author };
    let base = base_credit(&gv::active(root));
    let readme = format!(
        "{name} {version} by {author}\n{base}\
         Installable CIA for Dragon Quest XI (3DS), title ID {title_id}.\n\n\
         Size: {} bytes.  Built from: {}\n",
        thousands(res.size),
        rom.file_name().unwrap().to_string_lossy()
    );
    fs::write(cia_dir.join("README.txt"), readme.as_bytes()).map_err(|e| e.to_string())?;

    Ok(json!({
        "status": "ok",
        "dir": cia_dir.to_string_lossy(),
        "cia": res.path,
        "size": res.size,
        "sha256": res.sha256,
        "title_id": res.title_id,
        "cert_size": res.cert_size,
        "ticket_size": res.ticket_size,
        "tmd_size": res.tmd_size,
        "meta_size": res.meta_size,
        "content_size": res.content_size,
        "contents": res.contents,
        "source_rom": rom.to_string_lossy(),
        "source_rom_sha256": image["rom_sha256"],
        "signed": false,
        "note": "fakesigned CIA: contents are unencrypted, RSA signatures are blank; install on a Luma3DS console with FBI",
        "valid": true,
    }))
}

// --------------------------------------------------------------------------- driver & CLI

pub fn read_title_id(root: &Path) -> Result<String, String> {
    let p = root.join("original").join("ncch0_header.bin");
    let head = fs::read(&p).map_err(|_| format!("missing {}; run dqxi extract-rom first", p.shown()))?;
    if head.len() < 0x120 || &head[0x100..0x104] != b"NCCH" {
        return Err("original/ncch0_header.bin has no NCCH magic at 0x100".into());
    }
    let pid = u64le(&head, 0x118);
    if pid >> 32 != 0x0004_0000 {
        return Err(format!("unexpected NCCH program id {pid:016X} (not a game title)"));
    }
    Ok(format!("{pid:016X}"))
}

pub fn export(
    root: &Path,
    mod_dir: &Path,
    out_dir: &Path,
    target: &str,
    code_mode: &str,
    no_rom: bool,
    allow_new: bool,
    log: &dyn Fn(String),
) -> Result<Value, String> {
    let started = Instant::now();
    let orig_romfs = root.join("original").join("romfs.bin");
    let retail_code = gv::retail_code_path(root);
    for needed in [&orig_romfs, &retail_code] {
        if !needed.is_file() {
            return Err(format!("missing {}; run dqxi extract-rom first", needed.shown()));
        }
    }
    if no_rom && matches!(target, "cia" | "all") {
        return Err("--no-rom cannot be combined with the CIA target: a CIA is made from the full .3ds image, not from romfs.bin alone.".into());
    }
    let title_id = read_title_id(root)?;
    let m = load_mod(root, mod_dir, log)?;
    log(format!(
        "Mod: {} {} by {}",
        if m.name.is_empty() { "(unnamed)" } else { &m.name },
        m.version,
        if m.author.is_empty() { "(unknown)" } else { &m.author }
    ));
    log(format!("Title ID: {title_id}"));

    let index = RomFsIndex::open(&orig_romfs, 0)?;
    let changes = collect_changes(&m, &index, log)?;
    log(format!("RomFS changes: {} file(s)", changes.len()));

    let mut arm_report = Value::Null;
    if m.code.changed {
        log("Checking changed native code for ARMv7 / VFPv3 instructions ...".into());
        let orig_bytes = fs::read(&retail_code).map_err(|e| e.to_string())?;
        let mod_bytes = fs::read(&m.code.path).map_err(|e| e.to_string())?;
        let arm = check_armv6k::check_code(&orig_bytes, &mod_bytes, false)?;
        let real: Vec<&check_armv6k::Hit> = arm.hits.iter().filter(|h| !h.data).collect();
        arm_report = json!({
            "changed_words": arm.changed_words,
            "ok": arm.ok,
            "violations": real.iter().map(|h| json!({
                "address": format!("0x{:08X}", h.address),
                "word": format!("0x{:08X}", h.word),
                "name": h.name,
            })).collect::<Vec<_>>(),
            "literal_words_skipped": arm.hits.len() - real.len(),
        });
        if !arm.ok {
            let detail: Vec<String> = real
                .iter()
                .take(10)
                .map(|h| format!("  0x{:08X}  {:08X}  {}", h.address, h.word, h.name))
                .collect();
            return Err(format!(
                "the edited code contains instructions a real 3DS/2DS cannot execute ({} changed instruction(s)):\n{}\nUse ARMv6K/VFPv2 code only.",
                real.len(),
                detail.join("\n")
            ));
        }
        if !arm.hits.is_empty() {
            log(format!(
                "  {} changed words; literal-pool words skipped: {}",
                arm.changed_words,
                arm.hits.len() - real.len()
            ));
        }
        log("  ARMv6K/VFPv2 check OK".into());
    }

    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let mut targets = Map::new();
    let mut built_3ds: Option<Value> = None;

    if matches!(target, "luma" | "all") {
        log("Exporting Luma3DS LayeredFS folder ...".into());
        let res = build_luma(root, &m, &changes, out_dir, &title_id, code_mode, allow_new)?;
        log(format!("  -> {} (validated)", res["title_dir"].as_str().unwrap_or("")));
        targets.insert("luma".into(), res);
    }
    if matches!(target, "3ds" | "all") {
        log("Exporting .3ds image ...".into());
        let res = build_3ds(root, &changes, &m.code, out_dir, no_rom, log)?;
        if no_rom {
            log(format!(
                "  -> {} (validated: {})",
                res["romfs"].as_str().unwrap_or(""),
                res["romfs_sha256"].as_str().unwrap_or("")
            ));
        } else {
            log(format!("  -> {} (validated)", res["rom"].as_str().unwrap_or("")));
            built_3ds = Some(res.clone());
        }
        targets.insert("3ds".into(), res);
    }
    if matches!(target, "cia" | "all") {
        log("Exporting installable CIA ...".into());
        let res = build_cia_target(root, &m, &changes, out_dir, &title_id, built_3ds.as_ref(), log)?;
        log(format!(
            "  -> {} ({} bytes, validated)",
            res["cia"].as_str().unwrap_or(""),
            thousands(res["size"].as_u64().unwrap_or(0))
        ));
        targets.insert("cia".into(), res);
    }

    let elapsed = (started.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    let report = json!({
        "generated_at": utc_now_iso(),
        "title_id": title_id,
        "mod": {
            "dir": mod_dir.to_string_lossy(),
            "name": m.name,
            "version": m.version,
            "author": m.author,
            "description": m.description,
        },
        "code": {
            "changed": m.code.changed,
            "size": m.code.size,
            "sha256": m.code.sha256,
        },
        "armv6k": arm_report,
        "romfs_changes": changes.iter().map(|c| json!({
            "path": c.path,
            "size": c.size,
            "original_size": c.original_size,
            "sha256": c.sha256,
        })).collect::<Vec<_>>(),
        "targets": Value::Object(targets),
        "elapsed_seconds": elapsed,
        "ok": true,
    });
    let report_path = out_dir.join("EXPORT_REPORT.json");
    let text = format!("{}\n", serde_json::to_string_pretty(&report).unwrap());
    fs::write(&report_path, text.as_bytes()).map_err(|e| e.to_string())?;
    log(format!("Report: {}", report_path.shown()));
    Ok(report)
}

pub fn run_cli(root: &Path, args: &[String]) -> ToolOut {
    let mut target = "luma".to_string();
    let mut mod_dir = root.join("mod");
    let mut out_dir = root.join("out");
    let mut code_mode = "ips".to_string();
    let mut no_rom = false;
    let mut allow_new = false;
    let mut stage_table: Option<String> = None;
    let mut stage_pack: Option<String> = None;
    let mut member: Option<String> = None;
    let mut replacement: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--target" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    target = v.clone();
                }
            }
            "--mod" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    let p = PathBuf::from(v);
                    mod_dir = if p.is_absolute() { p } else { root.join(p) };
                }
            }
            "--out" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    let p = PathBuf::from(v);
                    out_dir = if p.is_absolute() { p } else { root.join(p) };
                }
            }
            "--code" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    code_mode = v.clone();
                }
            }
            "--no-rom" => no_rom = true,
            "--allow-new-files" => allow_new = true,
            "--stage-table" => {
                i += 1;
                stage_table = args.get(i).cloned();
            }
            "--stage-pack" => {
                i += 1;
                stage_pack = args.get(i).cloned();
            }
            "--member" => {
                i += 1;
                member = args.get(i).cloned();
            }
            "--replacement" => {
                i += 1;
                replacement = args.get(i).map(|v| {
                    let p = PathBuf::from(v);
                    if p.is_absolute() { p } else { root.join(p) }
                });
            }
            other => {
                return ToolOut {
                    stdout: String::new(),
                    stderr: format!("usage: export_mod.py\nexport_mod.py: error: unrecognized argument: {other}\n"),
                    code: 2,
                };
            }
        }
        i += 1;
    }

    let mut lines = Vec::new();
    let sep = "=".repeat(78);
    lines.push(sep.clone());
    lines.push(" DQXI 3DS mod export".into());
    lines.push(sep.clone());

    if stage_table.is_some() || stage_pack.is_some() {
        let Some(rep_path) = replacement else {
            return ToolOut { stdout: lines.join("\n") + "\n", stderr: "ERROR: --stage-table/--stage-pack need --replacement\n".into(), code: 2 };
        };
        let res = (|| -> Result<(String, PathBuf, usize, usize), String> {
            let (pack_rel, mem) = if let Some(ref tbl) = stage_table {
                let schemas_path = root.join("tools").join("table_schemas.json");
                let text = fs::read_to_string(&schemas_path).map_err(|e| e.to_string())?;
                let doc: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
                let key = tbl.replace('\\', "/");
                let key = key.trim_start_matches('/');
                let entry = doc["tables"].get(key).ok_or_else(|| format!("{tbl} is not in tools/table_schemas.json"))?;
                let pk = entry["pack"].as_str().ok_or_else(|| format!("{tbl} has no 'pack' entry"))?;
                let fname = Path::new(key).file_name().unwrap().to_string_lossy().into_owned();
                let mem = if let Some(s) = fname.strip_suffix(".json") { format!("{s}.bxon") } else { fname };
                (pk.to_string(), mem)
            } else {
                let pk = stage_pack.unwrap();
                let mem = member.ok_or("--stage-pack needs --member")?;
                (pk, mem)
            };
            let pack_rel = pack_rel.replace('\\', "/").trim_start_matches('/').to_string();
            let orig_pack = root.join("game_data").join("romfs").join(&pack_rel);
            if !orig_pack.is_file() {
                return Err(format!("no retail pack at game_data/romfs/{pack_rel}"));
            }
            let target = mod_dir.join("romfs").join(&pack_rel);
            let base = if target.is_file() { &target } else { &orig_pack };
            let orig_bytes = fs::read(base).map_err(|e| e.to_string())?;
            let rep_bytes = fs::read(&rep_path).map_err(|e| e.to_string())?;
            let built = crate::pack::rebuild(&orig_bytes, &mem, &rep_bytes)?;
            if let Some(p) = target.parent() {
                fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            fs::write(&target, &built).map_err(|e| e.to_string())?;
            let orig_sz = fs::metadata(&orig_pack).map_err(|e| e.to_string())?.len() as usize;
            Ok((stage_table.unwrap_or(mem), target, built.len(), orig_sz))
        })();
        return match res {
            Ok((label, target, sz, osz)) => {
                lines.push(format!("  staged {label} -> {}", target.shown()));
                lines.push(format!("  pack {} bytes (retail {})", thousands(sz as u64), thousands(osz as u64)));
                lines.push(sep.clone());
                lines.push(" STAGED OK — run the exporter again to build the mod".into());
                lines.push(sep);
                ToolOut { stdout: lines.join("\n") + "\n", stderr: String::new(), code: 0 }
            }
            Err(e) => ToolOut { stdout: lines.join("\n") + "\n", stderr: format!("ERROR: {e}\n"), code: 2 },
        };
    }

    let log_buf = std::sync::Mutex::new(lines);
    let res = export(root, &mod_dir, &out_dir, &target, &code_mode, no_rom, allow_new, &|l| {
        if let Ok(mut g) = log_buf.lock() {
            g.push(l);
        }
    });
    let mut out_lines = log_buf.into_inner().unwrap();
    match res {
        Ok(_) => {
            out_lines.push(sep.clone());
            out_lines.push(" EXPORT OK".into());
            out_lines.push(sep);
            ToolOut { stdout: out_lines.join("\n") + "\n", stderr: String::new(), code: 0 }
        }
        Err(e) => ToolOut {
            stdout: out_lines.join("\n") + "\n",
            stderr: format!("ERROR: {e}\n"),
            code: 2,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ips_make_and_apply_round_trip() {
        let orig = vec![0u8; 64];
        let mut patched = orig.clone();
        patched[4] = 0xAA;
        patched[6] = 0xBB; // gap of 1 <= 8 -> merged into one record
        patched[40] = 0xCC; // separate record
        let ips = make_ips(&orig, &patched).unwrap();
        assert_eq!(&ips[..5], b"PATCH");
        assert_eq!(&ips[ips.len() - 3..], b"EOF");
        let got = apply_ips(&orig, &ips).unwrap();
        assert_eq!(got, patched);
    }
}
