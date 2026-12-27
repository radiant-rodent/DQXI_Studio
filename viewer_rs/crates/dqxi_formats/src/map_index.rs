//! Level Editor indexes under `game_assets/maps/` built from the converted game data (setup step `map_index`):
//!
//! * `free_flags.json` (`tools/free_flags.py`): global game flags no area script names, for the flag picker.
//! * `npc_usage.json` (`tools/npc_usage.py`): which levels place each character row of each region.
//! * `encounters.json` (`tools/encounters.py`): `gamecmn/encount_table` rows with their level users.
//! * `entity_models.json` (`tools/entity_table.py`): actor id -> model, map names, level regions, fixed drops.
//! * `level_labels.json` (`tools/level_labels.py`): a readable name for every decoded level.
//!
//! Each output is byte-identical to the Python tool's.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::extract::write_text;
use crate::json::{dumps_compact, dumps_utf8_with_indent, load_each, load_file, Py};
use crate::table::{Schemas, Table, Val};

fn maps(root: &Path) -> PathBuf {
    root.join("game_assets").join("maps")
}

fn packs(root: &Path) -> PathBuf {
    root.join("game_data").join("packs")
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

/// Python `str(v)` for a JSON scalar.
fn py_str(v: &Py) -> String {
    match v {
        Py::Null => "None".into(),
        Py::Bool(b) => if *b { "True" } else { "False" }.into(),
        Py::Int(i) => i.to_string(),
        Py::Float(f) => crate::json::py_float(*f),
        Py::Str(s) => s.clone(),
        other => dumps_compact(other, false),
    }
}

/// The int a JSON value equals as a Python number (5, 5.0, True), if any.
fn py_int(v: &Py) -> Option<i64> {
    match v {
        Py::Int(i) => Some(*i),
        Py::Bool(b) => Some(*b as i64),
        Py::Float(f) if f.fract() == 0.0 && f.is_finite() => Some(*f as i64),
        _ => None,
    }
}

/// `sorted(MAPS.glob("*/scene.json"))`: level names in path order.
fn scene_levels(root: &Path) -> Vec<String> {
    let dir = maps(root);
    let mut v: Vec<String> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("scene.json").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort_by_key(|s| s.to_lowercase());
    v
}

fn scene_paths(root: &Path, levels: &[String]) -> Vec<PathBuf> {
    levels.iter().map(|l| scene_path(root, l)).collect()
}

fn scene_path(root: &Path, level: &str) -> PathBuf {
    maps(root).join(level).join("scene.json")
}

/// `{p["name"]: p["value"]}` of an object's props (the last one of a name wins).
fn props(obj: &Py) -> HashMap<String, Py> {
    let mut out = HashMap::new();
    for p in obj.get("props").and_then(Py::as_list).unwrap_or(&[]) {
        if let Some(n) = p.get("name").and_then(Py::as_str) {
            out.insert(n.to_string(), p.get("value").cloned().unwrap_or(Py::Null));
        }
    }
    out
}

fn objects(doc: &Py) -> &[Py] {
    doc.get("objects").and_then(Py::as_list).unwrap_or(&[])
}

/// Level name of every `syscmn/level_map` row (28-byte rows, name pointer at +0), `rows` of them.
fn level_map_names(lm: &[u8], rows: usize) -> Vec<(String, usize)> {
    (0..rows)
        .map(|i| {
            let base = 0x2C + i * 28;
            let at = (base as u32).wrapping_add(u32_at(lm, base)) as usize;
            let name = if at < lm.len() {
                let end = (at + 24).min(lm.len());
                let s = &lm[at..end];
                let s = &s[..s.iter().position(|&b| b == 0).unwrap_or(s.len())];
                s.iter().map(|&b| if b < 0x80 { b as char } else { '\u{FFFD}' }).collect()
            } else {
                String::new()
            };
            (name, base)
        })
        .collect()
}

fn read_level_map(root: &Path) -> Result<Vec<u8>, String> {
    let p = packs(root).join("syscmn").join("level_map.bxon");
    fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))
}

// ------------------------------------------------------------------------------------------- free flags

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The literal arguments (`Some(n)`) and other arguments (`None`) of every `Get/SetGlobalGameFlag(` call, like
/// `re.finditer(r"\b(?:Get|Set)GlobalGameFlag\(\s*([^,\)]+)")` with the group stripped.
fn flag_calls(text: &str) -> Vec<Option<i64>> {
    let chars: Vec<char> = text.chars().collect();
    let pat: Vec<char> = "GlobalGameFlag(".chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 3 + pat.len() <= chars.len() {
        let head = &chars[i..i + 3];
        let ok = (head == ['G', 'e', 't'] || head == ['S', 'e', 't'])
            && chars[i + 3..i + 3 + pat.len()] == pat[..]
            && (i == 0 || !is_word(chars[i - 1]));
        if !ok {
            i += 1;
            continue;
        }
        let start = i + 3 + pat.len();
        let mut end = start;
        while end < chars.len() && chars[end] != ',' && chars[end] != ')' {
            end += 1;
        }
        if end == start {
            i += 1;
            continue;
        }
        let arg: String = chars[start..end].iter().collect();
        let arg = arg.trim();
        out.push(if !arg.is_empty() && arg.chars().all(|c| c.is_ascii_digit()) { arg.parse().ok() } else { None });
        i = end;
    }
    out
}

pub fn free_flags(root: &Path) -> Result<String, String> {
    let dir = root.join("game_assets").join("scripts").join("packs").join("script");
    let mut areas: Vec<String> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("script.decompiled.nut").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    areas.sort_by_key(|s| s.to_lowercase());
    let mut used: std::collections::BTreeMap<i64, std::collections::BTreeSet<String>> = Default::default();
    let mut dynamic = 0i64;
    let calls = crate::extract::par_in_order(&areas, |area| {
        fs::read(dir.join(area).join("script.decompiled.nut")).map(|raw| flag_calls(&String::from_utf8_lossy(&raw))).map_err(|e| e.to_string())
    });
    for (area, calls) in areas.iter().zip(calls) {
        for call in calls? {
            match call {
                Some(n) => {
                    used.entry(n).or_default().insert(area.clone());
                }
                None => dynamic += 1,
            }
        }
    }
    let top = used.keys().next_back().copied().unwrap_or(0);
    let free: Vec<Py> = (1..=top).rev().filter(|i| !used.contains_key(i)).map(Py::Int).collect();
    let mut used_py = Py::dict();
    for (k, v) in &used {
        used_py.set(&k.to_string(), v.iter().map(|s| Py::Str(s.clone())).collect::<Vec<_>>());
    }
    let n_used = used.len();
    let n_free = free.len();
    let mut out = Py::dict();
    out.set("max_used", top)
        .set("used", used_py)
        .set("free", Py::List(free))
        .set("dynamic_calls", dynamic)
        .set("native_note", "ids no area script names; the engine may still use some internally");
    let path = maps(root).join("free_flags.json");
    fs::create_dir_all(maps(root)).map_err(|e| e.to_string())?;
    write_text(&path, &dumps_compact(&out, true)).map_err(|e| e.to_string())?;
    Ok(format!("game_assets/maps/free_flags.json: max used {top}, {n_used} used, {n_free} free, {dynamic} dynamic calls"))
}

// -------------------------------------------------------------------------------------------- npc usage

pub fn npc_usage(root: &Path) -> Result<String, String> {
    let lm = read_level_map(root)?;
    if lm.len() < 0x2C + 1454 * 28 {
        return Err("syscmn/level_map.bxon is shorter than 1454 rows".into());
    }
    let mut regions: HashMap<String, i64> = HashMap::new();
    for (name, base) in level_map_names(&lm, 1454) {
        if !name.is_empty() {
            regions.insert(name, lm[base + 4] as i64);
        }
    }
    if let Ok(o) = load_file(&root.join("editor_projects").join("level_map_overrides.json")) {
        for (k, v) in o.items() {
            if let Some(r) = v.get("region").and_then(py_int) {
                regions.insert(k.clone(), r);
            }
        }
    }
    let mut use_: Vec<(String, Vec<(String, Vec<String>)>)> = Vec::new();
    let levels = scene_levels(root);
    load_each(&scene_paths(root, &levels), |i, doc| {
        let level = &levels[i];
        let fallback = format!("{}a", &level[..level.len().saturating_sub(1)]);
        let Some(region) = regions.get(level).or_else(|| regions.get(&fallback)).copied() else { return Ok(()) };
        let Ok(doc) = doc else { return Ok(()) };
        for o in objects(&doc) {
            if o.get("kind").and_then(Py::as_str) != Some("actor") {
                continue;
            }
            let p = props(o);
            let Some(id) = p.get("entity id") else { continue };
            let rk = region.to_string();
            let ri = match use_.iter().position(|(k, _)| *k == rk) {
                Some(i) => i,
                None => {
                    use_.push((rk, Vec::new()));
                    use_.len() - 1
                }
            };
            let rows = &mut use_[ri].1;
            let ik = py_str(id);
            let li = match rows.iter().position(|(k, _)| *k == ik) {
                Some(i) => i,
                None => {
                    rows.push((ik, Vec::new()));
                    rows.len() - 1
                }
            };
            if !rows[li].1.contains(level) {
                rows[li].1.push(level.clone());
            }
        }
        Ok(())
    })?;
    let placed: usize = use_.iter().map(|(_, v)| v.len()).sum();
    let n_regions = use_.len();
    let out = Py::Dict(
        use_.into_iter()
            .map(|(r, rows)| (r, Py::Dict(rows.into_iter().map(|(k, l)| (k, Py::from(l))).collect())))
            .collect(),
    );
    write_text(&maps(root).join("npc_usage.json"), &dumps_compact(&out, true)).map_err(|e| e.to_string())?;
    Ok(format!("game_assets/maps/npc_usage.json: {placed} placed character rows in {n_regions} regions"))
}

// ------------------------------------------------------------------------------------------- encounters

const ENC_ROW: usize = 96;
const ENC_KINDS: [&str; 3] = ["monster_zone", "monster_spawn", "encounter_area"];
const SCAN_DIRS: [&str; 9] = ["level3d", "level2d", "script", "fieldcmn", "gamecmn", "battlecmn", "divecmn", "syscmn", "param"];

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => files_under(&p, out),
            Ok(_) if p.is_file() => out.push(p),
            _ => {}
        }
    }
}

pub fn encounters(root: &Path) -> Result<String, String> {
    let src = packs(root).join("gamecmn").join("encount_table.bxon");
    let raw = fs::read(&src).map_err(|e| format!("{}: {e}", src.display()))?;
    let count = u32_at(&raw, 0x20) as usize;
    let mut rows: Vec<Py> = Vec::new();
    let mut ids: Vec<i64> = Vec::new();
    for i in 0..count {
        let b = 0x2C + i * ENC_ROW;
        let mut slots = Vec::new();
        for s in 0..6 {
            let o = b + s * 10;
            let monster = u16_at(&raw, o);
            if monster == 0xFFFF {
                continue;
            }
            let mut d = Py::dict();
            d.set("slot", s)
                .set("monster", monster)
                .set("min", raw[o + 2])
                .set("max", raw[o + 3])
                .set("cond", raw[o + 4..o + 8].to_vec())
                .set("weight", raw[o + 8]);
            slots.push(d);
        }
        let mut extra = Vec::new();
        for s in 0..5 {
            let o = b + 0x3C + s * 6;
            let monster = u16_at(&raw, o);
            if monster != 0xFFFF {
                let mut d = Py::dict();
                d.set("monster", monster).set("bytes", raw[o + 2..o + 5].to_vec());
                extra.push(d);
            }
        }
        let id = u32_at(&raw, b + 0x5C) as i64;
        ids.push(id);
        let mut r = Py::dict();
        r.set("id", id).set("row", i).set("offset", b).set("slots", Py::List(slots)).set("extra", Py::List(extra));
        rows.push(r);
    }
    let idset: HashSet<i64> = ids.iter().copied().collect();
    // records and levels per id from the 3D level records
    let mut used: HashMap<i64, (i64, Vec<String>)> = HashMap::new();
    load_each(&scene_paths(root, &scene_levels(root)), |_, doc| {
        let doc = doc?;
        let doc_id = doc.get("id").map(py_str).unwrap_or_default();
        for obj in objects(&doc) {
            if !obj.get("kind").and_then(Py::as_str).is_some_and(|k| ENC_KINDS.contains(&k)) {
                continue;
            }
            for p in obj.get("props").and_then(Py::as_list).unwrap_or(&[]) {
                let name = p.get("name").and_then(Py::as_str).unwrap_or("");
                let Some(v) = p.get("value").and_then(py_int) else { continue };
                if name.starts_with("story ") && idset.contains(&v) {
                    let u = used.entry(v).or_insert((0, Vec::new()));
                    u.0 += 1;
                    if !u.1.contains(&doc_id) {
                        u.1.push(doc_id.clone());
                    }
                }
            }
        }
        Ok(())
    })?;
    // ids >= 1000 that any other game file names as an aligned u32
    let big: HashSet<u32> = ids.iter().filter(|&&i| i >= 1000).map(|&i| i as u32).collect();
    let mut elsewhere: HashSet<u32> = HashSet::new();
    for sub in SCAN_DIRS {
        let mut files = Vec::new();
        files_under(&packs(root).join(sub), &mut files);
        files.retain(|f| f.file_name().is_none_or(|n| n != "encount_table.bxon"));
        let found = crate::extract::par_in_order(&files, |f| -> Result<HashSet<u32>, String> {
            let data = fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?;
            Ok(data.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).filter(|v| big.contains(v)).collect())
        });
        for f in found {
            elsewhere.extend(f?);
        }
    }
    let mut n_free = 0;
    for (r, id) in rows.iter_mut().zip(&ids) {
        let u = used.get(id);
        r.set("records", u.map_or(0, |u| u.0));
        r.set("levels", u.map_or(Vec::new(), |u| u.1.clone()));
        let free = *id >= 1000 && !elsewhere.contains(&(*id as u32)) && u.is_none();
        n_free += free as usize;
        r.set("free", free);
    }
    let n = rows.len();
    let mut out = Py::dict();
    out.set("format", "DQXI_ENCOUNTERS")
        .set("source", "gamecmn/encount_table.bxon")
        .set("row_size", ENC_ROW)
        .set("rows", Py::List(rows));
    write_text(&maps(root).join("encounters.json"), &dumps_compact(&out, false)).map_err(|e| e.to_string())?;
    Ok(format!("game_assets/maps/encounters.json: {n} encounter rows ({n_free} free)"))
}

// ---------------------------------------------------------------------------------------- entity models

/// `re.finditer(rb"[a-z]{1,4}\d{3,5}[a-z]?", data)`.
fn model_names_in(data: &[u8]) -> Vec<String> {
    let lower = |b: u8| b.is_ascii_lowercase();
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let mut l = 0;
        while l < 4 && i + l < data.len() && lower(data[i + l]) {
            l += 1;
        }
        if l == 0 {
            i += 1;
            continue;
        }
        let mut d = 0;
        while d < 5 && i + l + d < data.len() && data[i + l + d].is_ascii_digit() {
            d += 1;
        }
        if d < 3 {
            i += 1;
            continue;
        }
        let mut end = i + l + d;
        if end < data.len() && lower(data[end]) {
            end += 1;
        }
        out.push(String::from_utf8_lossy(&data[i..end]).into_owned());
        i = end;
    }
    out
}

fn model_name_list(root: &Path) -> Result<Vec<String>, String> {
    let p = packs(root).join("gamecmn").join("res_model3d.bxon");
    let raw = fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let first = raw.windows(8).position(|w| w == b"cha01100").map(|i| i as i64).unwrap_or(-1);
    // raw[first - 4:] with Python's negative-index slicing
    let start = first - 4;
    let start = if start < 0 { (raw.len() as i64 + start).max(0) as usize } else { start as usize };
    Ok(model_names_in(&raw[start.min(raw.len())..]))
}

fn npc_tables(root: &Path, lm: &[u8]) -> Result<(Py, Py), String> {
    let mut regions = Py::dict();
    for (name, base) in level_map_names(lm, (lm.len().saturating_sub(0x2C)) / 28) {
        if !name.is_empty() {
            regions.set(&name, lm[base + 4]);
        }
    }
    let listing = model_name_list(root)?;
    let dir = packs(root).join("param").join("region");
    let mut banks: Vec<String> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('r') && dir.join(n).join("npc_list.bxon").is_file())
        .collect();
    banks.sort_by_key(|s| s.to_lowercase());
    let mut tables = Py::dict();
    for bank in banks {
        let number: i64 = bank[1..].parse().map_err(|_| format!("region folder {bank}"))?;
        if number >= 900 {
            continue;
        }
        let raw = fs::read(dir.join(&bank).join("npc_list.bxon")).map_err(|e| e.to_string())?;
        let mut rows = Vec::new();
        for k in 0..(raw.len().saturating_sub(0x2C)) / 26 {
            let at = 0x2C + k * 26;
            let w7 = u16_at(&raw, at + 14) as usize;
            let w9 = u16_at(&raw, at + 18);
            if w7 >= listing.len() {
                rows.push(Py::Str(String::new()));
                continue;
            }
            let stem = &listing[w7];
            let v = (w9 & 0xFF) as u8;
            let model = if stem.starts_with(['c', 'm', 'a']) {
                let suf = if v < 26 {
                    ((b'a' + v) as char).to_string()
                } else {
                    format!("{}{}", (b'a' + (v / 26 - 1)) as char, (b'a' + v % 26) as char)
                };
                format!("{stem}{suf}")
            } else {
                stem.clone()
            };
            rows.push(Py::Str(model));
        }
        tables.set(&(number - 1).to_string(), Py::List(rows));
    }
    Ok((regions, tables))
}

pub fn entity_models(root: &Path) -> Result<String, String> {
    let names = load_file(&root.join("game_assets").join("models").join("model_names.json"))?;
    let name_of = |k: &str| names.get(k).filter(|v| v.as_str().is_some_and(|s| !s.is_empty())).cloned();
    let schemas = Schemas::load(root)?;
    let src = packs(root).join("gamecmn").join("enemy_base.bxon");
    let table = Table::new(&schemas, "gamecmn/enemy_base.json", fs::read(&src).map_err(|e| format!("{}: {e}", src.display()))?)?;
    let f_model = table.field("model")?.clone();
    let f_name = table.field("name")?.clone();
    let text = |v: Val| match v {
        Val::Str(s) => s,
        Val::Int(0) => String::new(),
        Val::Float(f) if f == 0.0 => String::new(),
        other => other.text(),
    };
    let mut monsters = Vec::new();
    let mut named = 0;
    for row in 0..table.len() {
        let (Ok(model), Ok(jp)) = (table.read(row, &f_model), table.read(row, &f_name)) else { break };
        let model = text(model);
        let name = name_of(&model).or_else(|| name_of(&format!("{model}_h"))).unwrap_or(Py::Str(String::new()));
        if !py_str(&name).is_empty() {
            named += 1;
        }
        let mut m = Py::dict();
        m.set("id", row).set("model", model).set("name", name).set("jp", text(jp).replace('\n', ""));
        monsters.push(m);
    }
    let lm = read_level_map(root)?;
    let maps_list: Vec<Py> = level_map_names(&lm, (lm.len().saturating_sub(0x2C)) / 28).into_iter().map(|(n, _)| Py::Str(n)).collect();
    let (regions, tables) = npc_tables(root, &lm)?;
    let fd = packs(root).join("fieldcmn").join("fixed_drop_param.bxon");
    let raw = fs::read(&fd).map_err(|e| format!("{}: {e}", fd.display()))?;
    let drops: Vec<Py> = (0..(raw.len().saturating_sub(0x2C)) / 8)
        .map(|i| Py::from(vec![u16_at(&raw, 0x2C + 8 * i), u16_at(&raw, 0x2E + 8 * i)]))
        .collect();
    let n = monsters.len();
    let mut out = Py::dict();
    out.set("format", "DQXI_ENTITY_MODELS")
        .set("monster_class", 0x300i64)
        .set("monsters", Py::List(monsters))
        .set("maps", Py::List(maps_list))
        .set("level_regions", regions)
        .set("npc_tables", tables)
        .set("fixed_drops", Py::List(drops));
    write_text(&maps(root).join("entity_models.json"), &dumps_utf8_with_indent(&out, 0)).map_err(|e| e.to_string())?;
    Ok(format!("game_assets/maps/entity_models.json: {n} monster rows ({named} with an English name)"))
}

// ----------------------------------------------------------------------------------------- level labels

/// `re.sub(r"\{ruby:([^|}]*)\|[^}]*\}", r"\1", text).strip()`.
/// One readable line of what a character says: tags and the anonymous "*:" speaker dropped, cut at a word.
fn short_line(text: &str) -> String {
    let mut t = String::new();
    let whole = plain(text);
    let mut rest = whole.as_str();
    while let Some((a, b)) = rest.find('{').and_then(|a| Some((a, a + rest[a..].find('}')?))) {
        t.push_str(&rest[..a]);
        t.push(' ');
        rest = &rest[b + 1..];
    }
    t.push_str(rest);
    let said = t.trim_start().strip_prefix('*').and_then(|r| r.trim_start().strip_prefix([':', '\u{ff1a}'])).unwrap_or(&t);
    let line = said.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= 56 {
        return line;
    }
    let cut: String = line.chars().take(56).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(a, _)| a);
    format!("{}\u{2026}", cut.trim_end_matches([',', ';', ':', '-']))
}

fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("{ruby:") {
        out.push_str(&rest[..at]);
        let body = &rest[at + 6..];
        let base_end = body.find(['|', '}']);
        let done = match base_end {
            Some(b) if body.as_bytes()[b] == b'|' => body[b + 1..].find('}').map(|c| (b, b + 1 + c)),
            _ => None,
        };
        match done {
            Some((b, close)) => {
                out.push_str(&body[..b]);
                rest = &body[close + 1..];
            }
            None => {
                out.push('{');
                rest = &rest[at + 1..];
            }
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

fn english_names(root: &Path, jp: &[String]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let db = crate::paths::translate(root).join("workspace").join("project.db");
    if !db.is_file() || jp.is_empty() {
        return out;
    }
    let Ok(con) = rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI) else {
        return out;
    };
    let Ok(mut st) = con.prepare("select translation from source where plain=? and translation is not null and translation != '' limit 1") else {
        return out;
    };
    for name in jp {
        if let Ok(t) = st.query_row([name], |r| r.get::<_, String>(0)) {
            out.insert(name.clone(), t.split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }
    out
}

fn room_name(level: &str) -> String {
    let sub: String = level.chars().skip(5).take(3).collect();
    let digits = !sub.is_empty() && sub.chars().all(|c| c.is_ascii_digit());
    if level.starts_with('b') && digits {
        let n: i64 = sub.parse().unwrap_or(0);
        if n < 100 {
            return format!("outdoors {n}");
        }
        if n < 200 {
            return format!("interior {}", n - 100);
        }
    }
    if digits { format!("area {sub}") } else { level.to_string() }
}

fn room_donors(lm: &[u8], map_names: &[String]) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    for (i, name) in map_names.iter().enumerate() {
        let base = 0x2C + i * 28;
        if name.is_empty() || base + 28 > lm.len() {
            continue;
        }
        let mut found: Vec<String> = Vec::new();
        for d in [u16_at(lm, base + 0x0E), u16_at(lm, base + 0x10)] {
            let d = d as usize;
            if d != 0xFFFF && d < map_names.len() && !map_names[d].is_empty() && map_names[d] != *name && !found.contains(&map_names[d]) {
                found.push(map_names[d].clone());
            }
        }
        if !found.is_empty() {
            out.insert(name.clone(), found);
        }
    }
    out
}

fn background_obj(root: &Path, level: &str, bch: Option<&str>) -> bool {
    let Some(bch) = bch.filter(|b| !b.is_empty()) else { return false };
    let norm = bch.replace('\\', "/");
    let parts: Vec<&str> = norm.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    if parts.first().map(|p| p.to_lowercase()) != Some("game_data".into()) || parts.len() < 2 {
        return false;
    }
    let rel = &parts[1..];
    let last = rel[rel.len() - 1];
    let stem = match last.rfind('.') {
        Some(d) if d > 0 => &last[..d],
        _ => last,
    };
    let mut folder = root.join("game_assets").join("models");
    for p in &rel[..rel.len() - 1] {
        folder.push(p);
    }
    folder.push(stem);
    [format!("{stem}.obj"), format!("Map_{level}.obj"), format!("Map_{level}_cs.obj")].iter().any(|n| folder.join(n).is_file())
}

pub fn level_labels(root: &Path) -> Result<String, String> {
    let m_dir = maps(root);
    let areas = load_file(&m_dir.join("area_names.json"))?;
    let entity = load_file(&m_dir.join("entity_models.json"))?;
    let empty_dict = Py::dict();
    let regions = entity.get("level_regions").unwrap_or(&empty_dict);
    let map_names: Vec<String> =
        entity.get("maps").and_then(Py::as_list).unwrap_or(&[]).iter().map(|v| v.as_str().unwrap_or("").to_string()).collect();
    let talks = load_file(&m_dir.join("npc_talks.json"))?;

    // speaker of every region character: talk[N] in the bank location == character id N
    let banks = root.join("game_assets").join("text").join("banks").join("param").join("region");
    let mut speakers: HashMap<(i64, i64), String> = HashMap::new();
    let mut first_line: HashMap<(i64, i64), ((i64, i64), String)> = HashMap::new();
    let mut bank_dirs: Vec<String> = fs::read_dir(&banks)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('r') && banks.join(n).join("npc_ie.json").is_file())
        .collect();
    bank_dirs.sort();
    bank_dirs.retain(|b| b[1..].parse::<i64>().is_ok());
    let bank_files: Vec<PathBuf> = bank_dirs.iter().map(|b| banks.join(b).join("npc_ie.json")).collect();
    load_each(&bank_files, |i, doc| {
        let region: i64 = bank_dirs[i][1..].parse().unwrap_or_default();
        let doc = doc?;
        for e in doc.get("entries").and_then(Py::as_list).unwrap_or(&[]) {
            let role = e.get("role").and_then(Py::as_str);
            let loc = e.get("location").and_then(Py::as_str).unwrap_or("");
            if role == Some("text")
                && let [Some(who), Some(variant), Some(line)] = ["talk[", "]/variant[", "]/line["].map(|k| {
                    loc.split_once(k).and_then(|(_, r)| r.split_once(']')).and_then(|(n, _)| n.parse::<i64>().ok())
                }) {
                    let said = ((variant, line), e.get("text").and_then(Py::as_str).unwrap_or("").to_string());
                    let first = first_line.entry((region, who)).or_insert_with(|| said.clone());
                    if said.0 < first.0 {
                        *first = said;
                    }
                }
            if role != Some("speaker") {
                continue;
            }
            let Some(rest) = loc.strip_prefix("talk[") else { continue };
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() || !rest[digits.len()..].starts_with(']') {
                continue;
            }
            let Ok(n) = digits.parse::<i64>() else { continue };
            let text = e.get("text").and_then(Py::as_str).ok_or("npc_ie speaker entry without text")?;
            speakers.entry((region, n)).or_insert_with(|| plain(text));
        }
        Ok(())
    })?;
    let mut jp: Vec<String> = speakers.values().cloned().collect();
    jp.sort();
    jp.dedup();
    let english = english_names(root, &jp);

    let levels = scene_levels(root);
    let mut scenes: Vec<(String, Py)> = Vec::new();
    load_each(&scene_paths(root, &levels), |i, doc| {
        scenes.push((levels[i].clone(), doc?));
        Ok(())
    })?;
    let own_geo: HashMap<String, bool> = scenes
        .iter()
        .map(|(m, s)| (m.clone(), background_obj(root, m, s.get("background_bch").and_then(Py::as_str))))
        .collect();
    let lm = read_level_map(root)?;
    let donors = room_donors(&lm, &map_names);
    let geo = |m: &str| own_geo.get(m).copied().unwrap_or(false);
    let room_of = |start: &str| -> Option<String> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut m = Some(start.to_string());
        while let Some(cur) = m.filter(|c| !c.is_empty() && !seen.contains(c)) {
            seen.insert(cur.clone());
            if geo(&cur) {
                return Some(cur);
            }
            m = donors.get(&cur).and_then(|ds| ds.iter().find(|d| geo(d) || donors.contains_key(*d)).cloned());
        }
        None
    };

    // exits: who leads into whom
    let mut entered_from: HashMap<String, Vec<String>> = HashMap::new();
    for (m, s) in &scenes {
        for o in objects(s) {
            if o.get("kind").and_then(Py::as_str) != Some("exit") {
                continue;
            }
            let dest = o
                .get("props")
                .and_then(Py::as_list)
                .unwrap_or(&[])
                .iter()
                .find(|p| p.get("name").and_then(Py::as_str) == Some("destination map"))
                .and_then(|p| p.get("value"))
                .and_then(py_int);
            if let Some(d) = dest.filter(|&d| d >= 0 && (d as usize) < map_names.len()) {
                let target = &map_names[d as usize];
                if !target.is_empty() && target != m {
                    let e = entered_from.entry(target.clone()).or_default();
                    if !e.contains(m) {
                        e.push(m.clone());
                    }
                }
            }
        }
    }

    let area = |k: &str| areas.get(k).and_then(Py::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let empty_talks = Py::dict();
    let talk_regions = talks.get("regions").unwrap_or(&empty_talks);
    let mut out: Vec<(String, Py)> = Vec::new();
    let (mut n_empty, mut n_borrowed, mut n_named) = (0, 0, 0);
    for (m, s) in &scenes {
        let group: String = m.chars().take(4).collect();
        let place = area(m).or_else(|| area(&group)).unwrap_or_else(|| format!("unnamed area {group}"));
        let last = m.chars().last().unwrap_or(' ');
        let variant = if last.is_alphabetic() { last.to_string() } else { String::new() };
        let stem = &m[..m.len() - last.len_utf8()];
        let mut geometry = if geo(m) { Some(m.clone()) } else { None };
        if geometry.is_none() {
            for letter in ['a', 'b', 'c', 'd'] {
                let sib = format!("{stem}{letter}");
                if sib != *m && geo(&sib) {
                    geometry = Some(sib);
                    break;
                }
            }
        }
        if geometry.is_none() {
            geometry = room_of(m);
        }
        let region = regions.get(m).and_then(py_int).unwrap_or(-1);
        let chars = talk_regions.get(&(region + 1).to_string()).and_then(|r| r.get("characters"));
        let mut kinds: Vec<(Option<String>, i64)> = Vec::new();
        let mut bump = |k: Option<String>| match kinds.iter_mut().find(|(n, _)| *n == k) {
            Some((_, c)) => *c += 1,
            None => kinds.push((k, 1)),
        };
        let mut names: Vec<String> = Vec::new();
        let mut actor_names = Py::dict();
        let mut actor_lines = Py::dict();
        for o in objects(s) {
            let kind = o.get("kind").and_then(Py::as_str).map(str::to_string);
            bump(kind.clone());
            if kind.as_deref() != Some("actor") {
                continue;
            }
            let p = props(o);
            let ident = p.get("entity id").filter(|v| **v != Py::Null);
            if let Some(id) = ident {
                let talks = chars.and_then(|c| c.get(&py_str(id))).and_then(|c| c.get("talks"));
                let truthy = match talks {
                    None | Some(Py::Null) | Some(Py::Bool(false)) => false,
                    Some(Py::Int(i)) => *i != 0,
                    Some(Py::Float(f)) => *f != 0.0,
                    Some(Py::Str(t)) => !t.is_empty(),
                    Some(Py::List(l)) => !l.is_empty(),
                    Some(Py::Dict(d)) => !d.is_empty(),
                    Some(Py::Bool(true)) => true,
                };
                if truthy {
                    bump(Some("npc".into()));
                }
            }
            let name = ident.and_then(py_int).and_then(|i| speakers.get(&(region + 1, i))).filter(|n| !n.is_empty());
            if let (Some(name), Some(id)) = (name, ident) {
                let name = english.get(name).unwrap_or(name).clone();
                actor_names.set(&py_str(id), name.as_str());
                if !names.contains(&name) {
                    names.push(name);
                }
            } else if let Some(id) = ident
                && let Some((_, said)) = py_int(id).and_then(|i| first_line.get(&(region + 1, i))) {
                    let line = short_line(said);
                    if !line.is_empty() {
                        actor_lines.set(&py_str(id), line);
                    }
                }
        }
        let count = |k: &str| kinds.iter().find(|(n, _)| n.as_deref() == Some(k)).map_or(0, |(_, c)| *c);
        let objects_n: i64 = kinds.iter().filter(|(n, _)| n.as_deref() != Some("npc")).map(|(_, c)| c).sum();
        let empty = objects_n == 0 && geometry.is_none();

        let mut detail: Vec<String> = Vec::new();
        if !names.is_empty() {
            detail.push(names.iter().take(3).cloned().collect::<Vec<_>>().join(", ") + if names.len() > 3 { " +" } else { "" });
        }
        let sources = entered_from.get(m).cloned().unwrap_or_default();
        if !sources.is_empty() {
            let mut shown: Vec<String> = Vec::new();
            for src in &sources {
                let sg: String = src.chars().take(4).collect();
                let label = if sg == group {
                    room_name(src)
                } else {
                    format!("{} {}", areas.get(&sg).and_then(Py::as_str).map(str::to_string).unwrap_or_else(|| sg.clone()), room_name(src))
                };
                if !shown.contains(&label) {
                    shown.push(label);
                }
            }
            detail.push(format!("door from {}{}", shown.iter().take(2).cloned().collect::<Vec<_>>().join(", "), if shown.len() > 2 { " +" } else { "" }));
        }
        if !variant.is_empty() && variant != "a" {
            detail.push(format!("variant {variant} of {stem}a"));
        }
        let summary = if empty {
            "empty stub (no objects, no 3D room)".to_string()
        } else {
            let mut bits: Vec<String> = Vec::new();
            match &geometry {
                Some(g) if g == m => bits.push("3D room".into()),
                Some(g) => bits.push(format!("room of {g}")),
                None => bits.push("no 3D room (2D mode / script only)".into()),
            }
            let npc = count("npc");
            if npc != 0 {
                bits.push(format!("{npc} talking NPC{}", if npc != 1 { "s" } else { "" }));
            }
            let other = count("actor") - npc;
            if other != 0 {
                bits.push(format!("{other} other actor{}", if other != 1 { "s" } else { "" }));
            }
            let exits = count("exit");
            if exits != 0 {
                bits.push(format!("{exits} exit{}", if exits != 1 { "s" } else { "" }));
            }
            bits.join(", ")
        };
        let shown_variant = if variant.is_empty() || variant == "a" { "" } else { variant.as_str() };
        let title = format!(
            "{place} \u{b7} {}{shown_variant}{}",
            room_name(m),
            detail.first().map(|d| format!(" \u{b7} {d}")).unwrap_or_default()
        );
        n_empty += empty as usize;
        n_borrowed += geometry.as_ref().is_some_and(|g| g != m) as usize;
        n_named += (!names.is_empty()) as usize;
        let mut rec = Py::dict();
        rec.set("title", title)
            .set("place", place.as_str())
            .set("group", format!("{group} \u{b7} {}", area(&group).unwrap_or_else(|| place.clone())))
            .set("details", detail)
            .set("summary", summary)
            .set("geometry", geometry.clone().map_or(Py::Null, Py::Str))
            .set("empty", empty)
            .set("characters", names)
            .set("actor_names", actor_names)
            .set("actor_lines", actor_lines)
            .set("entered_from", sources);
        out.push((m.clone(), rec));
    }
    let n = out.len();
    let mut doc = Py::dict();
    doc.set("format", "DQXI_LEVEL_LABELS").set("levels", Py::Dict(out));
    write_text(&m_dir.join("level_labels.json"), &dumps_utf8_with_indent(&doc, 1)).map_err(|e| e.to_string())?;
    Ok(format!(
        "game_assets/maps/level_labels.json: {n} levels, {n_empty} empty stubs, {n_borrowed} borrow a sibling's room, {n_named} with named characters"
    ))
}

/// The setup step, in dependency order (level_labels reads entity_models.json).
pub fn build_all(root: &Path, log: &dyn Fn(String)) -> Result<(), String> {
    log(free_flags(root)?);
    log(npc_usage(root)?);
    log(encounters(root)?);
    log(entity_models(root)?);
    log(level_labels(root)?);
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_call_args() {
        let t = "GetGlobalGameFlag( 12 ) xSetGlobalGameFlag(3) SetGlobalGameFlag(a, 1) GetGlobalGameFlag() GetGlobalGameFlag(7,";
        assert_eq!(flag_calls(t), vec![Some(12), None, Some(7)]);
    }

    #[test]
    fn model_name_regex() {
        assert_eq!(model_names_in(b"\0cha01100\0abcdef123x m04 m043a12345678"), vec!["cha01100", "cdef123x", "m043a"]);
    }

    #[test]
    fn ruby_plain() {
        assert_eq!(plain(" {ruby:A|b}C{ruby:x} "), "AC{ruby:x}");
    }
}
