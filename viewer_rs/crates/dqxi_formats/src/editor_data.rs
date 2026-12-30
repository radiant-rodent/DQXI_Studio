//! Level Editor indexes built from the converted game data (a setup step):
//!
//! * `game_assets/maps/donors.json` (`tools/map_tool.py donors`): one record of every kind of object, each from the
//!   first level that has it and whose record sits directly in a layer container; the Add menu copies it.
//! * `game_assets/maps/donors2d.json` (`tools/map2d.py donors2d`): the same for the 2D Add menu, each checked by
//!   importing it into its own level.
//! * `game_assets/maps/script_links.json` (`tools/script_links.py`): which script code a level and its nodes run.

use crate::paths::Shown;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::json::{self, Py};
use crate::level_records::{Level, MAX_WRAPPER};

fn read_dirs_sorted(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

fn props(obj: &Py) -> Vec<(String, Py)> {
    obj.get("props")
        .and_then(Py::as_list)
        .unwrap_or(&[])
        .iter()
        .filter_map(|p| Some((p.get("name")?.as_str()?.to_string(), p.get("value").cloned().unwrap_or(Py::Null))))
        .collect()
}

/// `{p["name"]: p["value"]}`: the last one of a name wins.
fn prop<'a>(props: &'a [(String, Py)], name: &str) -> Option<&'a Py> {
    props.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v)
}

fn py_truthy(v: Option<&Py>) -> bool {
    match v {
        None | Some(Py::Null) | Some(Py::Bool(false)) => false,
        Some(Py::Int(i)) => *i != 0,
        Some(Py::Float(f)) => *f != 0.0,
        Some(Py::Str(s)) => !s.is_empty(),
        Some(Py::List(l)) => !l.is_empty(),
        Some(Py::Dict(d)) => !d.is_empty(),
        Some(Py::Bool(true)) => true,
    }
}

/// Python `v == n` for a JSON value (0.0 == 0, True == 1).
fn eq_num(v: &Py, n: i64) -> bool {
    match v {
        Py::Int(i) => *i == n,
        Py::Bool(b) => *b as i64 == n,
        Py::Float(f) => *f == n as f64,
        _ => false,
    }
}

fn hex_offset(v: Option<&Py>) -> Option<usize> {
    let s = v?.as_str()?;
    usize::from_str_radix(s.trim().trim_start_matches("0x").trim_start_matches("0X"), 16).ok()
}

// --------------------------------------------------------------------------------------------- donors 3D

fn title3d(obj: &Py) -> Option<String> {
    let p = props(obj);
    let kind = obj.get("kind").and_then(Py::as_str).unwrap_or("");
    if kind == "gimmick" {
        if let Some(l) = obj.get("label").filter(|l| py_truthy(Some(l))) {
            return l.as_str().map(str::to_string);
        }
        return match prop(&p, "object type").and_then(Py::as_int) {
            Some(719) => Some("Barrel".into()),
            Some(720) => Some("Pot".into()),
            Some(735) => Some("Sign".into()),
            _ => None,
        };
    }
    Some(
        match kind {
            "actor" => "Character (NPC)",
            "trigger" => "Trigger",
            "symbol" => "Symbol (unknown 104-byte record)",
            "monster_zone" => "Monster zone",
            "monster_spawn" => "Monster spawn point",
            "encounter_area" => "Encounter area",
            "exit" => "Exit",
            _ => return None,
        }
        .to_string(),
    )
}

const WANTED_3D: [&str; 19] = [
    "Character (NPC)", "Treasure chest", "Pot", "Barrel", "Dresser / Wardrobe", "Drawer", "Bookshelf", "Sign",
    "Sparkly spot", "Tockle spot", "Door", "Double door", "Gate", "Trigger", "Symbol (unknown 104-byte record)",
    "Monster zone", "Monster spawn point", "Encounter area", "Exit",
];
/// emulator-proven in a custom dungeon level
const PREFERRED_3D: [(&str, &str, &str); 1] = [("Monster spawn point", "d002_003a", "0x1DC4")];

pub fn donors3d(root: &Path) -> Result<String, String> {
    let maps = root.join("game_assets").join("maps");
    let level3d = root.join("game_data").join("packs").join("level3d");
    let map_ids: Vec<String> = read_dirs_sorted(&level3d).into_iter().filter(|m| level3d.join(m).join("level3d.bxon").is_file()).collect();
    let mut found: HashMap<String, Py> = HashMap::new();
    let order: Vec<String> = PREFERRED_3D.iter().map(|(_, m, _)| m.to_string()).chain(map_ids).collect();
    let order: Vec<String> = order.into_iter().filter(|m| maps.join(m).join("scene.json").is_file()).collect();
    let paths: Vec<PathBuf> = order.iter().map(|m| maps.join(m).join("scene.json")).collect();
    for (map_id, scene) in order.iter().zip(json::load_ahead(&paths)) {
        if found.len() == WANTED_3D.len() {
            break;
        }
        let scene = scene?;
        let mut level: Option<Level> = None;
        for obj in scene.get("objects").and_then(Py::as_list).unwrap_or(&[]) {
            let Some(name) = title3d(obj) else { continue };
            if found.contains_key(&name) || !WANTED_3D.contains(&name.as_str()) {
                continue;
            }
            let off_str = obj.get("record_offset").and_then(Py::as_str).unwrap_or("");
            if let Some((_, m, o)) = PREFERRED_3D.iter().find(|(n, _, _)| *n == name)
                && (map_id.as_str(), off_str) != (*m, *o)
            {
                continue;
            }
            let p = props(obj);
            // a standing character: the first one found used to be a seated Erik, and every character added from it sat down
            if name == "Character (NPC)" && p.iter().any(|(n, v)| n == "pose" && !eq_num(v, 0)) {
                continue;
            }
            // prefer empty, standard-variant Pot / Barrel donors so newly placed ones start clean
            if name == "Pot" || name == "Barrel" {
                let drop = prop(&p, "drop row").cloned().unwrap_or(Py::Int(65535));
                let variant = prop(&p, "model variant").or_else(|| prop(&p, "interaction kind")).cloned().unwrap_or(Py::Int(0));
                if !eq_num(&drop, 65535) || !eq_num(&variant, 0) {
                    continue;
                }
            }
            if level.is_none() {
                let raw = fs::read(level3d.join(map_id).join("level3d.bxon")).map_err(|e| e.to_string())?;
                level = Some(Level::new(&raw)?);
            }
            let lv = level.as_ref().unwrap();
            let Some(off) = hex_offset(obj.get("record_offset")) else { continue };
            let Ok((k, _)) = lv.unit_for(off) else { continue };
            match lv.arrays[k].parent {
                Some(pi) if lv.arrays[pi].esize > MAX_WRAPPER * 2 => {}
                _ => continue,
            }
            let mut d = Py::dict();
            d.set("title", name.as_str()).set("level", map_id.as_str()).set("object", obj.clone());
            found.insert(name, d);
        }
    }
    let out: Vec<Py> = WANTED_3D.iter().filter_map(|n| found.remove(*n)).collect();
    let summary: Vec<String> = out
        .iter()
        .map(|d| format!("{} ({})", d.get("title").and_then(Py::as_str).unwrap_or(""), d.get("level").and_then(Py::as_str).unwrap_or("")))
        .collect();
    let n = out.len();
    let mut doc = Py::dict();
    doc.set("format", "DQXI_DONORS").set("donors", Py::List(out));
    let path = maps.join("donors.json");
    fs::write(&path, json::dumps_compact(&doc, false)).map_err(|e| format!("{}: {e}", path.shown()))?;
    Ok(format!("{n} kinds of object -> {}: {}", path.shown(), summary.join(", ")))
}

// --------------------------------------------------------------------------------------------- donors 2D

/// (title, array, label) offered by the editor's 2D Add menu
const KINDS_2D: [(&str, &str, &str); 13] = [
    ("Character", "+0xD8", ""),
    ("Treasure chest", "+0x110", "Treasure chest"),
    ("Pot", "+0x120", "Pot"),
    ("Door", "+0x128", "Door"),
    ("Double door", "+0x130", "Double door"),
    ("Dresser", "+0x140", "Dresser"),
    ("Wardrobe", "+0x148", "Wardrobe"),
    ("Drawer", "+0x150", "Drawer"),
    ("Signboard", "+0x158", "Signboard"),
    ("Sparkly spot", "+0x168", "Sparkly spot"),
    ("Bookshelf", "+0x170", "Bookshelf"),
    ("Trigger area", "+0xC0", ""),
    ("Monster zone", "+0x00", ""),
];

pub fn donors2d(root: &Path) -> Result<String, String> {
    let maps = root.join("game_assets").join("maps");
    let level2d = root.join("game_data").join("packs").join("level2d");
    let mut found: HashMap<&str, Py> = HashMap::new();
    let mut levels: Vec<String> = read_dirs_sorted(&maps).into_iter().filter(|l| maps.join(l).join("scene2d.json").is_file()).collect();
    levels.sort_by_key(|l| l.to_lowercase()); // sorted(Path) on Windows compares case-folded
    let paths: Vec<PathBuf> = levels.iter().map(|l| maps.join(l).join("scene2d.json")).collect();
    for (level, doc) in levels.iter().zip(json::load_ahead(&paths)) {
        if found.len() == KINDS_2D.len() {
            break;
        }
        let Ok(doc) = doc else { continue };
        let Some(objs) = doc.get("objects").and_then(Py::as_list) else { continue };
        let raw_path = level2d.join(level).join("level2d.bxon");
        if !raw_path.is_file() {
            continue;
        }
        for (title, array, label) in KINDS_2D {
            if found.contains_key(title) {
                continue;
            }
            for o in objs {
                if o.get("array").and_then(Py::as_str) != Some(array)
                    || (!label.is_empty() && o.get("label").and_then(Py::as_str) != Some(label))
                    || !py_truthy(o.get("fields"))
                {
                    continue;
                }
                if title == "Treasure chest" && o.get("drop_row").is_none_or(|v| *v == Py::Null || eq_num(v, 0xFFFF)) {
                    continue;
                }
                let Ok(raw) = fs::read(&raw_path) else { continue };
                let Some(off) = hex_offset(o.get("record_offset")) else { continue };
                let ok = (|| -> Result<(), String> {
                    let donor = Level::new(&raw)?;
                    let mut target = Level::new(&raw)?;
                    target.import_record(&donor, off, Some(off))?;
                    target.finish()?;
                    Ok(())
                })();
                if ok.is_err() {
                    continue; // any refusal means: try another record
                }
                let mut d = Py::dict();
                d.set("title", title).set("level", level.as_str()).set("object", o.clone());
                found.insert(title, d);
                break;
            }
        }
    }
    let n = found.len();
    let donors: Vec<Py> = KINDS_2D.iter().filter_map(|(t, _, _)| found.remove(t)).collect();
    let mut doc = Py::dict();
    let effects = effect_donors(&paths, &level2d, &levels);
    let n_effects = effects.len();
    doc.set("format", 1i64).set("donors", Py::List(donors)).set("effects", Py::List(effects));
    let path = maps.join("donors2d.json");
    // Path.write_text: newline translation, so CRLF on Windows
    crate::extract::write_text(&path, &json::dumps_utf8_with_indent(&doc, 1)).map_err(|e| format!("{}: {e}", path.shown()))?;
    Ok(format!("{n} of {} kinds, {n_effects} effect types -> {}", KINDS_2D.len(), path.shown()))
}

/// `map2d.effect_donors`: one importable effect record per sprite sheet and time of day, for the Light & effects list.
fn effect_donors(scenes: &[PathBuf], level2d: &Path, levels: &[String]) -> Vec<Py> {
    let mut found: std::collections::BTreeMap<(String, i64), Py> = Default::default();
    for (level, doc) in levels.iter().zip(json::load_ahead(scenes)) {
        let Ok(doc) = doc else { continue };
        let mut raw: Option<Vec<u8>> = None;
        for o in doc.get("objects").and_then(Py::as_list).unwrap_or(&[]) {
            if o.get("kind").and_then(Py::as_str) != Some("effect") {
                continue;
            }
            let (Some(sheet), Some(time)) = (o.get("sprite").and_then(Py::as_str), o.get("time").and_then(Py::as_int)) else { continue };
            let key = (sheet.to_string(), time >> 8);
            if found.contains_key(&key) {
                continue;
            }
            let Some(off) = hex_offset(o.get("record_offset")) else { continue };
            if raw.is_none() {
                raw = fs::read(level2d.join(level).join("level2d.bxon")).ok();
            }
            let Some(bytes) = &raw else { break };
            let ok = (|| -> Result<(), String> {
                let donor = Level::new(bytes)?;
                let mut target = Level::new(bytes)?;
                target.import_record(&donor, off, Some(off))?;
                target.finish()?;
                Ok(())
            })();
            if ok.is_err() {
                continue; // another record of the kind may work
            }
            let mut d = Py::dict();
            d.set("title", o.get("label").cloned().unwrap_or(Py::Null)).set("sheet", sheet).set("level", level.as_str()).set("object", o.clone());
            found.insert(key, d);
        }
    }
    found.into_values().collect()
}

// ------------------------------------------------------------------------------------------ script links

const ENTRY: [&str; 12] = [
    "TrgRCommand", "TrgEvent", "TrgMapJumpEvent", "TrgFloorMapJumpEvent", "TrgCommand", "TrgBookIDCommand",
    "OnPreSetupLevel", "OnSetupScene", "OnBeginScene", "OnBattleEnd", "OnCutSceneEnd", "OnInnMapJumpEvent",
];

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Python's `str.splitlines()`.
fn splitlines(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(std::mem::take(&mut cur));
            }
            '\n' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}' => out.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `^\s*function\s+(\w+)\s*\(`
fn func_name(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix("function")?;
    let after = rest.trim_start();
    if after.len() == rest.len() {
        return None; // \s+ needs at least one space
    }
    let name: String = after.chars().take_while(|&c| is_word(c)).collect();
    if name.is_empty() {
        return None;
    }
    after[name.len()..].trim_start().starts_with('(').then_some(name)
}

/// The digits after `\s*==\s*` at `i`, and where they end.
fn eq_digits(chars: &[char], mut i: usize) -> Option<(String, usize)> {
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    if chars.get(i) != Some(&'=') || chars.get(i + 1) != Some(&'=') {
        return None;
    }
    i += 2;
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    let start = i;
    while i < chars.len() && chars[i].is_numeric() && chars[i].to_digit(10).is_some() {
        i += 1;
    }
    (i > start).then(|| (chars[start..i].iter().collect(), i))
}

/// `\btype\s*==\s*(\d+)` matches in order.
fn type_numbers(line: &str) -> Vec<String> {
    let c: Vec<char> = line.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i + 4 <= c.len() {
        if c[i..i + 4] == ['t', 'y', 'p', 'e'] && (i == 0 || !is_word(c[i - 1]))
            && let Some((d, end)) = eq_digits(&c, i + 4)
        {
            out.push(d);
            i = end;
            continue;
        }
        i += 1;
    }
    out
}

/// `\b(\w*map\w*|now_id)\s*==\s*(\d+)` matches in order: a whole word containing "map" (or `now_id`).
fn map_comparisons(line: &str) -> Vec<String> {
    let c: Vec<char> = line.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < c.len() {
        if is_word(c[i]) && (i == 0 || !is_word(c[i - 1])) {
            let mut j = i;
            while j < c.len() && is_word(c[j]) {
                j += 1;
            }
            let word: String = c[i..j].iter().collect();
            if (word.contains("map") || word == "now_id")
                && let Some((d, end)) = eq_digits(&c, j)
            {
                out.push(d);
                i = end;
                continue;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    out
}

/// `StartEvent(?:Arg)?\(\s*([\w.]+)` matches in order.
fn started_events(line: &str) -> Vec<String> {
    let c: Vec<char> = line.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    let pat: Vec<char> = "StartEvent".chars().collect();
    while i + pat.len() <= c.len() {
        if c[i..i + pat.len()] == pat[..] {
            let mut j = i + pat.len();
            if c[j..].starts_with(&['A', 'r', 'g']) {
                let k = j + 3;
                if c.get(k) == Some(&'(') {
                    j = k;
                }
            }
            if c.get(j) == Some(&'(') {
                let mut k = j + 1;
                while k < c.len() && c[k].is_whitespace() {
                    k += 1;
                }
                let s = k;
                while k < c.len() && (is_word(c[k]) || c[k] == '.') {
                    k += 1;
                }
                if k > s {
                    out.push(c[s..k].iter().collect());
                    i = k;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

struct Script {
    lines: Vec<String>,
    functions: Vec<(String, usize)>,
    bounds: Vec<(String, (usize, usize))>,
    entries: Py,
    mentions: Vec<(i64, usize, String, String)>,
}

fn parse_script(path: &Path) -> Result<Script, String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.shown()))?;
    let lines = splitlines(&String::from_utf8_lossy(&bytes));
    let mut functions: Vec<(String, usize)> = vec![];
    for (n, line) in lines.iter().enumerate() {
        if let Some(name) = func_name(line)
            && !functions.iter().any(|(f, _)| *f == name)
        {
            functions.push((name, n + 1));
        }
    }
    let bounds: Vec<(String, (usize, usize))> = functions
        .iter()
        .enumerate()
        .map(|(i, (name, start))| (name.clone(), (*start, functions.get(i + 1).map(|f| f.1 - 1).unwrap_or(lines.len()))))
        .collect();
    let bound = |name: &str| bounds.iter().find(|(n, _)| n == name).map(|(_, b)| *b);
    let mut entries = Py::dict();
    for name in ENTRY {
        let Some((a, b)) = bound(name) else { continue };
        let mut types = Py::dict();
        for n in a..=b {
            for t in type_numbers(&lines[n - 1]) {
                if types.get(&t).is_none() {
                    types.set(&t, n);
                }
            }
        }
        let mut e = Py::dict();
        e.set("line", a).set("types", types);
        entries.set(name, e);
    }
    let mut mentions = vec![];
    for (n0, line) in lines.iter().enumerate() {
        let n = n0 + 1;
        for d in map_comparisons(line) {
            let func = bounds.iter().find(|(_, (a, b))| *a <= n && n <= *b).map(|(f, _)| f.clone()).unwrap_or_default();
            let text: String = line.trim().chars().take(120).collect();
            mentions.push((d.parse::<i64>().unwrap_or(i64::MAX), n, func, text));
        }
    }
    Ok(Script { lines, functions, bounds, entries, mentions })
}

fn common_rcommand(packs: &[(String, Script)]) -> Py {
    let Some((_, common)) = packs.iter().find(|(n, _)| n == "common") else { return Py::dict() };
    let Some(ent) = common.entries.get("TrgRCommand") else { return Py::dict() };
    let Some((_, (_, b))) = common.bounds.iter().find(|(n, _)| n == "TrgRCommand") else { return Py::dict() };
    let mut types: Vec<(String, i64)> = ent.get("types").map(|t| t.items().iter().map(|(k, v)| (k.clone(), v.as_int().unwrap_or(0))).collect()).unwrap_or_default();
    types.sort_by_key(|(_, line)| *line);
    let mut out = Py::dict();
    for (i, (t, line)) in types.iter().enumerate() {
        let end = types.get(i + 1).map(|x| x.1 as usize).unwrap_or(*b);
        let mut handlers: Vec<String> = vec![];
        for n in *line as usize..end {
            for m in started_events(&common.lines[n - 1]) {
                let h = m.rsplit('.').next().unwrap_or(&m).to_string();
                if !handlers.contains(&h) {
                    handlers.push(h);
                }
            }
        }
        let h = handlers.first().cloned().unwrap_or_default();
        let funcs = |p: &str| packs.iter().find(|(n, _)| n == p).map(|(_, s)| &s.functions);
        let where_ = ["common", "base"].into_iter().find(|p| funcs(p).is_some_and(|f| f.iter().any(|(n, _)| *n == h))).unwrap_or("");
        let handler_line = if where_.is_empty() { 0 } else { funcs(where_).unwrap().iter().find(|(n, _)| *n == h).map(|x| x.1).unwrap_or(0) };
        let mut e = Py::dict();
        e.set("handler", h.as_str())
            .set("others", Py::List(handlers[1.min(handlers.len())..].iter().map(|s| Py::Str(s.clone())).collect()))
            .set("line", *line)
            .set("area", where_)
            .set("handler_line", handler_line);
        out.set(t, e);
    }
    out
}

fn level_map_ids(root: &Path) -> Result<Vec<(String, i64)>, String> {
    let doc = json::load_file(&root.join("game_assets/tables/packs/syscmn/level_map.json"))?;
    let mut ids: Vec<(String, i64)> = vec![];
    for (i, r) in doc.get("root").and_then(Py::as_list).unwrap_or(&[]).iter().enumerate() {
        let Some(p) = r.get("+0x00").and_then(|v| v.get("$preview")).and_then(Py::as_str).filter(|s| !s.is_empty()) else { continue };
        let bytes: Vec<u8> = (0..p.len() / 2).filter_map(|k| u8::from_str_radix(&p[2 * k..2 * k + 2], 16).ok()).collect();
        let first = bytes.split(|&b| b == 0).next().unwrap_or(&[]);
        let name = crate::pack::ascii_replace(first);
        if !name.is_empty() && !ids.iter().any(|(n, _)| *n == name) {
            ids.push((name, i as i64));
        }
    }
    Ok(ids)
}

/// The last `+0x...` of a record path, normalised like `.upper().replace("0X", "0x")`.
fn last_array(path: &str) -> String {
    let mut last = String::new();
    let b = path.as_bytes();
    let mut i = 0;
    while i + 3 <= b.len() {
        if b[i] == b'+' && b[i + 1] == b'0' && b[i + 2] == b'x' && b.get(i + 3).is_some_and(u8::is_ascii_hexdigit) {
            let mut j = i + 3;
            while j < b.len() && b[j].is_ascii_hexdigit() {
                j += 1;
            }
            last = path[i..j].to_string();
            i = j;
        } else {
            i += 1;
        }
    }
    last.to_uppercase().replace("0X", "0x")
}

fn gimmick_type(table: &[(&str, i64, &str)], arr: &str) -> Option<Py> {
    let (_, t, what) = table.iter().find(|(a, _, _)| *a == arr)?;
    let mut e = Py::dict();
    e.set("type", *t).set("basis", format!("{what} (by object kind)"));
    Some(e)
}

const TYPES_3D: [(&str, i64, &str); 10] = [
    ("+0x230", 0, "treasure chest"), ("+0x240", 8, "pot / barrel"), ("+0x248", 2, "door"), ("+0x250", 2, "double door"),
    ("+0x260", 2, "gate"), ("+0x268", 7, "dresser / wardrobe"), ("+0x270", 7, "drawer"), ("+0x280", 13, "signboard"),
    ("+0x298", 14, "sparkly spot"), ("+0x2A0", 15, "bookshelf"),
];
const TYPES_2D: [(&str, i64, &str); 11] = [
    ("+0x110", 0, "chest"), ("+0x120", 8, "pot"), ("+0x128", 2, "door"), ("+0x130", 2, "double door"), ("+0x138", 2, "gate"),
    ("+0x140", 7, "dresser"), ("+0x148", 7, "wardrobe"), ("+0x150", 7, "drawer"), ("+0x158", 13, "signboard"),
    ("+0x168", 14, "sparkly spot"), ("+0x170", 15, "bookshelf"),
];

pub fn script_links(root: &Path) -> Result<String, String> {
    let scripts = root.join("game_assets/scripts/packs/script");
    let maps = root.join("game_assets/maps");
    let mut packs: Vec<(String, Script)> = vec![];
    let areas: Vec<String> = read_dirs_sorted(&scripts).into_iter().filter(|d| scripts.join(d).join("script.decompiled.nut").exists()).collect();
    let parsed = crate::extract::par_in_order(&areas, |d| parse_script(&scripts.join(d).join("script.decompiled.nut")));
    for (d, script) in areas.into_iter().zip(parsed) {
        packs.push((d, script?));
    }
    let rcmd = common_rcommand(&packs);
    let ids = level_map_ids(root)?;
    let mut by_id: Vec<(i64, Vec<Py>)> = vec![];
    for (area, s) in &packs {
        for (mid, line, func, text) in &s.mentions {
            let mut m = Py::dict();
            m.set("area", area.as_str()).set("line", *line).set("function", func.as_str()).set("text", text.as_str());
            match by_id.iter_mut().find(|(k, _)| k == mid) {
                Some((_, v)) => v.push(m),
                None => by_id.push((*mid, vec![m])),
            }
        }
    }
    let name_of = |v: &Py| -> Option<String> {
        let v = v.as_int()?;
        ids.iter().rev().find(|(_, i)| *i == v).map(|(n, _)| n.clone())
    };
    let mut levels = Py::dict();
    let mut locators: Vec<(String, Vec<Py>)> = vec![];
    let lower_off = |o: &Py| o.get("record_offset").and_then(Py::as_str).unwrap_or("").to_lowercase();
    let all: Vec<String> = read_dirs_sorted(&maps).into_iter().filter(|lv| maps.join(lv).is_dir()).collect();
    let having = |file: &str| -> Vec<PathBuf> { all.iter().map(|lv| maps.join(lv).join(file)).filter(|p| p.exists()).collect() };
    let (paths3, paths2) = (having("scene.json"), having("scene2d.json"));
    let mut scenes3 = paths3.iter().zip(json::load_ahead(&paths3)).peekable();
    let mut scenes2 = paths2.iter().zip(json::load_ahead(&paths2)).peekable();
    for lv in all.iter().cloned() {
        let map_id = ids.iter().find(|(n, _)| *n == lv).map(|(_, i)| *i);
        let mut scripts_of: Vec<String> = vec![];
        let b = lv.as_bytes();
        let level_code = b.len() >= 5 && b[0].is_ascii_lowercase() && b[1..4].iter().all(u8::is_ascii_digit) && b[4] == b'_';
        let prefix = if level_code { lv.split('_').next().unwrap_or("").to_string() } else { lv.rsplit_once('_').map(|(a, _)| a.to_string()).unwrap_or(lv.clone()) };
        for cand in [prefix.clone(), format!("{prefix}c")] {
            if packs.iter().any(|(n, _)| *n == cand) {
                scripts_of.push(cand);
            }
        }
        let mut mentions: Vec<Py> = vec![];
        if let Some(mid) = map_id {
            mentions = by_id.iter().find(|(k, _)| *k == mid).map(|(_, v)| v.clone()).unwrap_or_default();
            for m in &mentions {
                let area = m.get("area").and_then(Py::as_str).unwrap_or("").to_string();
                if !scripts_of.contains(&area) {
                    scripts_of.push(area);
                }
            }
        }
        let (mut g3, mut g2) = (Py::dict(), Py::dict());
        let mut entry = Py::dict();
        entry.set("map_id", map_id.map(Py::Int).unwrap_or(Py::Null));
        let scene = maps.join(&lv).join("scene.json");
        if let Some((_, doc)) = scenes3.next_if(|(p, _)| **p == scene) {
            let doc = doc?;
            for o in doc.get("objects").and_then(Py::as_list).unwrap_or(&[]) {
                match o.get("kind").and_then(Py::as_str) {
                    Some("gimmick") => {
                        if let Some(t) = gimmick_type(&TYPES_3D, &last_array(o.get("path").and_then(Py::as_str).unwrap_or(""))) {
                            g3.set(&lower_off(o), t);
                        }
                    }
                    Some("exit") => {
                        let pv = props(o);
                        if let Some(dst) = prop(&pv, "destination map").and_then(name_of) {
                            let locator = prop(&pv, "locator").and_then(Py::as_int).unwrap_or(0) & 0xFF;
                            let mut e = Py::dict();
                            e.set("from", lv.as_str()).set("record", o.get("record_offset").cloned().unwrap_or(Py::Null)).set("locator", locator).set("view", "3d");
                            match locators.iter_mut().find(|(k, _)| *k == dst) {
                                Some((_, v)) => v.push(e),
                                None => locators.push((dst, vec![e])),
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut locators2d: Option<Py> = None;
        let scene2 = maps.join(&lv).join("scene2d.json");
        if let Some((_, doc)) = scenes2.next_if(|(p, _)| **p == scene2) {
            let doc = doc?;
            let raw2 = fs::read(maps.join(&lv).join("level2d.bxon")).ok();
            let mut l2 = Py::dict();
            for o in doc.get("objects").and_then(Py::as_list).unwrap_or(&[]) {
                let kind = o.get("kind").and_then(Py::as_str);
                let array = o.get("array").and_then(Py::as_str).unwrap_or("");
                if kind == Some("trigger")
                    && array.to_uppercase() == "+0XC0"
                    && let (Some(raw2), Some(off)) = (raw2.as_ref(), hex_offset(o.get("record_offset")))
                {
                    l2.set(&lower_off(o), raw2.get(off + 0x19).copied().ok_or("locator byte out of range")? as i64);
                }
                let arr = array.to_uppercase().replace("0X", "0x");
                if kind == Some("gimmick")
                    && let Some(t) = gimmick_type(&TYPES_2D, &arr)
                {
                    g2.set(&lower_off(o), t);
                } else if kind == Some("gimmick") && arr == "+0x160" && o.get("label").and_then(Py::as_str) == Some("Signboard") {
                    let mut e = Py::dict();
                    e.set("type", 13i64).set("basis", "signboard (by object kind)");
                    g2.set(&lower_off(o), e);
                }
            }
            locators2d = Some(l2);
        }
        entry.set("scripts", scripts_of).set("mentions", Py::List(mentions)).set("gimmicks3d", g3).set("gimmicks2d", g2);
        if let Some(l2) = locators2d {
            entry.set("locators2d", l2);
        }
        levels.set(&lv, entry);
    }
    for (lv, inc) in locators {
        if let Some(e) = levels.get_mut(&lv) {
            e.set("arrivals", Py::List(inc));
        }
    }
    let mut areas = Py::dict();
    let n_areas = packs.len();
    for (a, s) in &packs {
        let mut funcs = Py::dict();
        for (f, n) in &s.functions {
            funcs.set(f, *n);
        }
        let mut e = Py::dict();
        e.set("functions", funcs).set("entries", s.entries.clone());
        areas.set(a, e);
    }
    let n_rcmd = rcmd.items().len();
    let n_levels = levels.items().len();
    let n_g: usize = levels
        .items()
        .iter()
        .map(|(_, l)| l.get("gimmicks3d").map(|g| g.items().len()).unwrap_or(0) + l.get("gimmicks2d").map(|g| g.items().len()).unwrap_or(0))
        .sum();
    let mut doc = Py::dict();
    doc.set("format", "DQXI_SCRIPT_LINKS").set("areas", areas).set("rcommand", rcmd).set("levels", levels);
    let out = maps.join("script_links.json");
    fs::write(&out, json::dumps_tight(&doc, true)).map_err(|e| format!("{}: {e}", out.shown()))?;
    Ok(format!(
        "game_assets/maps/script_links.json: {n_areas} script packs, {n_rcmd} RCommand types, {n_levels} levels, {n_g} gimmicks linked"
    ))
}

/// The setup step: donors.json, donors2d.json and script_links.json.
pub fn build_all(root: &Path, log: &dyn Fn(String)) -> Result<(), String> {
    log(donors3d(root)?);
    log(donors2d(root)?);
    log(script_links(root)?);
    log(crate::editor_index::item_catalog(root, None)?);
    log(crate::editor_index::slot_info(root)?);
    let music = crate::tools::run(root, "level_music", &["bgm-list".into()], None);
    if music.code != 0 {
        return Err(format!("music names: {}", music.stderr.trim()));
    }
    log("music names -> game_assets/audio/bgm_names.json".into());
    Ok(())
}

pub fn out_files(root: &Path) -> Vec<PathBuf> {
    let maps = root.join("game_assets").join("maps");
    ["donors.json", "donors2d.json", "script_links.json"].iter().map(|f| maps.join(f)).collect()
}
