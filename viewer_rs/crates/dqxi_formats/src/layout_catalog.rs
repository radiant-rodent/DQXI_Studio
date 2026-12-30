//! `game_assets/layouts/layout_catalog.json`: categories, readable names, part / animation cross-references and
//! code references for every extracted BFLYT layout and BFLAN animation. The port of
//! `tools/build_layout_catalog.py` (byte-identical output).

use crate::paths::Shown;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use crate::json::{dumps_tight, load_file, Py};

fn lookup<'a>(table: &'a [(&'a str, &'a str)], key: &str) -> Option<&'a str> {
    table.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// (pack name, group, "Group / Subcategory").
fn classify(rel_parts: &[&str], stem: &str) -> (String, String, String) {
    if rel_parts.len() >= 4 && rel_parts[0] == "arcs" && rel_parts[1] == "ui" {
        let ui_pack = rel_parts[2];
        if ui_pack == "map" {
            let folder = rel_parts[3].to_string();
            let sub = if stem.starts_with("icon_") {
                "Maps / Map Marker Icons"
            } else if folder.starts_with("world_map") {
                "Maps / World Maps"
            } else if folder.ends_with("_2d") {
                "Maps / Area Maps (2D)"
            } else {
                "Maps / Area Maps (3D)"
            };
            return (folder, "Maps".into(), sub.into());
        }
        let (group, sub) = PACK_CATEGORY.iter().find(|(k, _, _)| *k == ui_pack).map(|(_, g, s)| (*g, *s)).unwrap_or(("Menus & HUD", ui_pack));
        return (ui_pack.into(), group.into(), format!("{group} / {sub}"));
    }
    let top = rel_parts.first().copied().unwrap_or("other");
    (top.into(), "Menus & HUD".into(), "Menus & HUD / Other".into())
}

/// `str.title()`.
fn title_case(s: &str) -> String {
    let mut out = String::new();
    let mut prev_cased = false;
    for c in s.chars() {
        let cased = c.is_uppercase() || c.is_lowercase();
        if cased {
            if prev_cased { out.extend(c.to_lowercase()) } else { out.extend(c.to_uppercase()) }
        } else {
            out.push(c);
        }
        prev_cased = cased;
    }
    out
}

/// `str.capitalize()`.
fn capitalize(s: &str) -> String {
    let mut cs = s.chars();
    match cs.next() {
        Some(f) => f.to_uppercase().collect::<String>() + &cs.as_str().to_lowercase(),
        None => String::new(),
    }
}

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `^([a-zA-Z]+?)(\d+)$`: (letters, digits).
fn letters_digits(tok: &str) -> Option<(&str, &str)> {
    let cut = tok.find(|c: char| !c.is_ascii_alphabetic())?;
    let (a, d) = tok.split_at(cut);
    (!a.is_empty() && all_digits(d)).then_some((a, d))
}

fn humanize_token(tok: &str) -> String {
    if let Some(w) = lookup(WORD_MAP, tok) {
        return w.into();
    }
    if let Some((a, d)) = letters_digits(tok) {
        if let Some(w) = lookup(WORD_MAP, a) {
            return format!("{w} {d}");
        }
    }
    if let Some(c) = tok.strip_prefix("type") {
        if c.len() == 1 && c.as_bytes()[0].is_ascii_uppercase() {
            return format!("Layout {c}");
        }
    }
    for (prefix, label) in [
        ("bg", "Background"),
        ("plate", "Stamp Card Page"),
        ("region", "Region"),
        ("birthday", "Birthday"),
        ("jackpot", "Jackpot Stage"),
        ("bet", "Bet"),
        ("skill", "Skill"),
        ("tutorial", "Tutorial"),
    ] {
        if let Some(d) = tok.strip_prefix(prefix).filter(|d| all_digits(d)) {
            return format!("{label} {d}");
        }
    }
    title_case(&tok.replace('_', " "))
}

/// (display name, screen, mode) of a non-map layout.
fn name_non_map_layout(stem: &str) -> (String, String, String) {
    if let Some(name) = lookup(EXACT_STEM_NAMES, stem) {
        let mode = if stem.contains("_2d") { "2d" } else if stem.contains("_3d") { "3d" } else { "shared" };
        let screen = if stem.ends_with("_up") || stem.contains("_up_") {
            "top"
        } else if stem.ends_with("_lw") || stem.contains("_lw_") {
            "bottom"
        } else {
            "part"
        };
        return (name.into(), screen.into(), mode.into());
    }
    let tokens: Vec<&str> = stem.split('_').collect();
    let mode = if tokens.contains(&"2d") { "2d" } else if tokens.contains(&"3d") { "3d" } else { "shared" };
    let screen = if tokens.contains(&"up") { "top" } else if tokens.contains(&"lw") { "bottom" } else { "part" };
    if tokens.len() >= 3 && tokens[0] == "common" && ["2d", "3d"].contains(&tokens[1]) && ["up", "lw"].contains(&tokens[2]) {
        let rest: Vec<String> = tokens[3..].iter().map(|t| humanize_token(t)).collect();
        let topic = if rest.is_empty() { "Common Base".to_string() } else { rest.join(" ") };
        let scr = if tokens[2] == "up" { "Top" } else { "Bottom" };
        return (format!("{topic} Screen ({}, {scr})", tokens[1].to_uppercase()), screen.into(), mode.into());
    }
    let mut work: Vec<&str> = tokens.clone();
    if work.last().is_some_and(|t| *t == "2d" || *t == "3d") {
        work.pop();
    }
    let mut kind_suffix = "";
    if let Some(k) = work.first().and_then(|t| lookup(PREFIX_KIND, t)) {
        kind_suffix = k;
        work.remove(0);
    }
    let clean: Vec<String> = work.iter().filter(|t| !((**t == "up" || **t == "lw") && screen != "part")).map(|t| humanize_token(t)).collect();
    let joined = clean.join(" ");
    let mut title = if joined.trim().is_empty() { stem.to_string() } else { joined.trim().to_string() };
    if !kind_suffix.is_empty() && !title.to_lowercase().contains(&kind_suffix.to_lowercase()) {
        title = format!("{title} {kind_suffix}");
    }
    let mut tags: Vec<String> = Vec::new();
    if mode != "shared" {
        tags.push(mode.to_uppercase());
    }
    match screen {
        "top" => tags.push("Top".into()),
        "bottom" => tags.push("Bottom".into()),
        _ => {}
    }
    if !tags.is_empty() {
        title = format!("{title} ({})", tags.join(", "));
    }
    (title, screen.into(), mode.into())
}

/// `^[a-z]\d+_(\d+)([a-z]?)$`: (number text, variant).
fn room_code(low: &str) -> Option<(&str, &str)> {
    let b = low.as_bytes();
    if b.is_empty() || !b[0].is_ascii_lowercase() {
        return None;
    }
    let us = low.find('_')?;
    if !all_digits(&low[1..us]) {
        return None;
    }
    let rest = &low[us + 1..];
    let (num, var) = match rest.as_bytes().last() {
        Some(c) if c.is_ascii_lowercase() => (&rest[..rest.len() - 1], &rest[rest.len() - 1..]),
        _ => (rest, ""),
    };
    all_digits(num).then_some((num, var))
}

struct Names<'a> {
    labels: &'a Py,
    areas: &'a Py,
}

impl Names<'_> {
    fn area(&self, k: &str) -> Option<String> {
        self.areas.get(k).map(|v| v.as_str().unwrap_or("").to_string())
    }

    fn lookup_area_title(&self, area_code: &str) -> String {
        let low = area_code.to_lowercase();
        let group = low.split('_').next().unwrap_or("");
        for (g, label) in [("w001", "Erdrea Overworld (2D)"), ("w002", "Erdrea Overworld (3D)")] {
            if group == g {
                let sub = if low.contains('_') { low.split('_').nth(1).unwrap_or("") } else { "" };
                return if sub.is_empty() { label.into() } else { format!("{label} \u{b7} {sub}") };
            }
        }
        if let Some(t) = self.labels.get(&low).and_then(|l| l.get("title")).and_then(Py::as_str).filter(|t| !t.is_empty()) {
            return t.into();
        }
        if let Some(a) = self.area(&low) {
            return a;
        }
        let base = self.area(group).unwrap_or_else(|| area_code.to_string());
        if let Some((num, var)) = room_code(&low) {
            let sub: i64 = num.parse().unwrap_or(0);
            if low.starts_with('b') && (100..200).contains(&sub) {
                return format!("{base} \u{b7} interior {}{var}", sub - 100);
            }
            if low.starts_with('b') && sub < 100 {
                return format!("{base} \u{b7} outdoors {sub}{var}");
            }
            return format!("{base} \u{b7} area {num}{var}");
        }
        base
    }

    /// (display name, screen, mode, area code).
    fn name_map_layout(&self, pack: &str, stem: &str) -> (String, String, String, Option<String>) {
        let mode = if pack.ends_with("_2d") { "2d" } else if pack.ends_with("_3d") { "3d" } else { "shared" };
        let base_pack = strip_mode(pack);
        let (area_title, area_code) = match base_pack {
            "world_map_a" => ("Erdrea World Map (Normal)".to_string(), None),
            "world_map_b" => ("Erdrea World Map (Act 3 / Dark)".to_string(), None),
            b => (self.lookup_area_title(b), Some(b.to_string())),
        };
        let mut concise = area_title.clone();
        for sep in [" \u{b7} door from ", " \u{b7} variant "] {
            if let Some(i) = concise.find(sep) {
                concise.truncate(i);
            }
        }
        let up = mode.to_uppercase();
        if let Some(icon) = lookup(MAP_ICON_NAMES, stem) {
            return (format!("{icon} \u{b7} {concise}"), "part".into(), mode.into(), area_code);
        }
        if stem == "nomap" {
            return (format!("No Map Placeholder \u{b7} {concise}"), "bottom".into(), mode.into(), area_code);
        }
        if stem == pack || stem == base_pack {
            return (format!("{area_title} ({up} Map)"), "bottom".into(), mode.into(), area_code);
        }
        // floor / sub-variant map such as b003_001a_02
        if let Some(us) = stem.rfind('_') {
            let (head, layer) = (&stem[..us], &stem[us + 1..]);
            if all_digits(layer) && room_code(head).is_some() && head == head.to_lowercase() {
                let sub = self.lookup_area_title(head);
                let n: u64 = layer.parse().unwrap_or(0);
                return (format!("{sub} \u{b7} Layer {n} ({up} Map)"), "bottom".into(), mode.into(), Some(head.into()));
            }
        }
        if room_code(stem).is_some() {
            let sub = self.lookup_area_title(stem);
            return (format!("{sub} ({up} Map)"), "bottom".into(), mode.into(), Some(stem.into()));
        }
        (format!("{stem} \u{b7} {area_title}"), "bottom".into(), mode.into(), area_code)
    }
}

/// `re.sub(r"_(2d|3d)$", "", s)`.
fn strip_mode(s: &str) -> &str {
    s.strip_suffix("_2d").or_else(|| s.strip_suffix("_3d")).unwrap_or(s)
}

fn humanize_anim_suffix(suffix: &str) -> String {
    if let Some(d) = suffix.strip_prefix("name").filter(|d| all_digits(d)) {
        return format!("Nameplate Width ({d} chars)");
    }
    if let Some(d) = suffix.strip_prefix("state").filter(|d| all_digits(d)) {
        return format!("State {d}");
    }
    suffix
        .split('_')
        .map(|t| {
            if let Some(w) = lookup(ANIM_SUFFIX_WORDS, t) {
                w.to_string()
            } else if let Some(w) = lookup(WORD_MAP, t) {
                w.to_string()
            } else if letters_digits(t).is_some() {
                humanize_token(t)
            } else {
                capitalize(t)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `re.fullmatch(r"[X0-9/:.\-+\s]+", t)`.
fn only_placeholder(t: &str) -> bool {
    !t.is_empty() && t.chars().all(|c| c == 'X' || c.is_ascii_digit() || "/:.-+".contains(c) || c.is_whitespace())
}

fn hex_bytes(s: &str) -> Vec<u8> {
    let clean: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    clean.chunks(2).filter_map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect()
}

/// (width, height, pane count, part names, sample texts).
fn bflyt_meta(doc: &Py) -> (f64, f64, usize, Vec<String>, Vec<String>) {
    let empty = Py::dict();
    let lyt = doc.get("layout").unwrap_or(&empty);
    let w = lyt.get("width").and_then(Py::as_float).unwrap_or(400.0);
    let h = lyt.get("height").and_then(Py::as_float).unwrap_or(240.0);
    let panes = doc.get("panes").and_then(Py::as_list).unwrap_or(&[]);
    let mut parts: Vec<String> = Vec::new();
    for s in doc.get("raw_sections").and_then(Py::as_list).unwrap_or(&[]) {
        if s.get("magic").and_then(Py::as_str) == Some("prt1") {
            let b = hex_bytes(s.get("payload_hex").and_then(Py::as_str).unwrap_or(""));
            let tail = b.get(0x58..).unwrap_or(&[]);
            let name: String = tail[..tail.iter().position(|&x| x == 0).unwrap_or(tail.len())]
                .iter()
                .map(|&x| if x < 0x80 { x as char } else { '\u{FFFD}' })
                .collect();
            if !name.is_empty() && !parts.contains(&name) {
                parts.push(name);
            }
        }
    }
    let mut texts: Vec<String> = Vec::new();
    for pane in panes {
        if pane.get("type").and_then(Py::as_str) == Some("txt1") {
            let raw = pane.get("text").and_then(Py::as_str).unwrap_or("");
            let t = raw.trim().replace('\r', " ").replace('\n', " ");
            if !t.is_empty() && !only_placeholder(&t) && !texts.contains(&t) {
                texts.push(t.chars().take(48).collect());
                if texts.len() >= 3 {
                    break;
                }
            }
        }
    }
    (w, h, panes.len(), parts, texts)
}

/// Python truthiness of a JSON value (`x or ...`).
fn truthy(v: Option<&Py>) -> Option<&Py> {
    v.filter(|v| match v {
        Py::Null | Py::Bool(false) => false,
        Py::Str(s) => !s.is_empty(),
        Py::Int(i) => *i != 0,
        Py::Float(f) => *f != 0.0,
        Py::List(l) => !l.is_empty(),
        Py::Dict(d) => !d.is_empty(),
        Py::Bool(true) => true,
    })
}

const TOKEN_KEYS: [&str; 13] = ["_2d", "_3d", "_up", "_lw", "win_", "menu_", "pop_", "battle_", "dive_", "smith_", "poker_", "roulette_", "slot_"];

/// symbols.json functions indexed by the layout-like tokens of their name, summary and evidence (8 per token).
fn symbol_lookup(root: &Path) -> HashMap<String, Vec<Py>> {
    let mut by: HashMap<String, Vec<Py>> = HashMap::new();
    let Ok(doc) = load_file(&root.join("symbols.json")) else { return by };
    let py_text = |v: Option<&Py>| -> String {
        match v {
            None | Some(Py::Null) => String::new(),
            Some(Py::Str(s)) => s.clone(),
            Some(Py::Int(i)) => i.to_string(),
            Some(Py::Float(f)) => crate::json::py_float(*f),
            Some(Py::Bool(b)) => if *b { "True" } else { "False" }.into(),
            Some(other) => crate::json::dumps_compact(other, false),
        }
    };
    for sym in doc.get("symbols").and_then(Py::as_list).unwrap_or(&[]) {
        if sym.get("type").and_then(Py::as_str) != Some("function") {
            continue;
        }
        let name = sym.get("name").map(|n| py_text(Some(n))).unwrap_or_default();
        let summary = py_text(truthy(sym.get("summary")).or_else(|| truthy(sym.get("description")))).trim().to_string();
        let evidence = py_text(truthy(sym.get("evidence")));
        let blob = format!("{name} {summary} {evidence}");
        let mut seen: HashSet<String> = HashSet::new();
        let bytes = blob.as_bytes();
        let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        let mut i = 0;
        while i < bytes.len() {
            if !word(bytes[i]) {
                i += 1;
                continue;
            }
            let start = i;
            while i < bytes.len() && word(bytes[i]) {
                i += 1;
            }
            if i - start < 4 {
                continue;
            }
            let mut low = blob[start..i].to_ascii_lowercase();
            if low.ends_with(".bflyt") {
                low.truncate(low.len() - 6);
            }
            if !seen.insert(low.clone()) {
                continue;
            }
            if TOKEN_KEYS.iter().any(|k| low.contains(k)) {
                let list = by.entry(low).or_default();
                if list.len() < 8 {
                    let short: String = summary.chars().take(140).collect();
                    let more = if summary.chars().count() > 140 { "\u{2026}" } else { "" };
                    let mut e = Py::dict();
                    e.set("func", name.as_str()).set("summary", format!("{short}{more}"));
                    list.push(e);
                }
            }
        }
    }
    by
}

/// Every `*.json` under `dir` in Windows path order, as `/`-joined relative paths.
fn json_files(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    let mut entries: Vec<(String, bool)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.file_type().is_ok_and(|t| t.is_dir())))
        .collect();
    entries.sort_by_key(|(n, _)| n.to_lowercase());
    for (name, is_dir) in entries {
        let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        if is_dir {
            json_files(&dir.join(&name), &rel, out);
        } else if name.to_lowercase().ends_with(".json") {
            out.push(rel);
        }
    }
}

/// `p.parent.parent` relative to the layouts folder.
fn arc_dir(rel: &str) -> String {
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.len() <= 2 { ".".into() } else { parts[..parts.len() - 2].join("/") }
}

struct Entry {
    rel: String,
    fields: Py,
    uses_parts: Vec<String>,
    used_by: Vec<String>,
    animations: Vec<String>,
    also_in: Vec<String>,
}

pub fn build(root: &Path) -> Result<String, String> {
    let layouts = root.join("game_assets").join("layouts");
    let maps = root.join("game_assets").join("maps");
    let areas = load_file(&maps.join("area_names.json")).unwrap_or(Py::dict());
    let labels_doc = if maps.join("level_labels.json").is_file() { load_file(&maps.join("level_labels.json"))? } else { Py::dict() };
    let empty = Py::dict();
    let labels = labels_doc.get("levels").unwrap_or(&empty);
    let names = Names { labels, areas: &areas };

    let mut all = Vec::new();
    json_files(&layouts, "", &mut all);
    let file_name = |r: &str| r.rsplit('/').next().unwrap_or(r).to_string();
    let bflyt: Vec<&String> =
        all.iter().filter(|r| file_name(r) != "layout_catalog.json" && (r.ends_with(".bflyt.json") || r.ends_with(".layout.json"))).collect();
    let bflan: Vec<&String> = all
        .iter()
        .filter(|r| {
            let f = file_name(r);
            f != "layout_catalog.json" && !(f.ends_with(".bflyt.json") || f.ends_with(".layout.json")) && (f.ends_with(".bflan.json") || f.ends_with(".anim.json"))
        })
        .collect();

    let mut entries: Vec<Entry> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut by_arc: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut by_stem: HashMap<String, Vec<String>> = HashMap::new();
    let mut parts_raw: Vec<(String, Vec<String>)> = Vec::new();
    let strip = |f: &str, a: &str, b: &str| -> String {
        let s = f.strip_suffix(a).unwrap_or(f);
        s.strip_suffix(b).unwrap_or(s).to_string()
    };

    let (sym, metas) = rayon::join(
        || symbol_lookup(root),
        || crate::extract::par_in_order(&bflyt, |rel| load_file(&layouts.join(rel)).map(|doc| bflyt_meta(&doc))),
    );
    for (rel, meta) in bflyt.into_iter().zip(metas) {
        let rel_parts: Vec<&str> = rel.split('/').collect();
        let stem = strip(&file_name(rel), ".bflyt.json", ".layout.json");
        let arc = arc_dir(rel);
        let (pack, group, category) = classify(&rel_parts, &stem);
        let (w, h, pane_cnt, prt, sample) = meta?;
        let (display, screen, mode, area) = if group == "Maps" {
            names.name_map_layout(&pack, &stem)
        } else {
            let (d, s, m) = name_non_map_layout(&stem);
            (d, s, m, None)
        };
        let in_ui = rel_parts.len() >= 3 && rel_parts[0] == "arcs" && rel_parts[1] == "ui";
        let ui_pack = if in_ui { rel_parts[2].to_string() } else { pack.clone() };
        let (pack_file, arc_member) = if ui_pack == "map" {
            (format!("romfs/ui/map/{pack}.pack"), format!("{pack}.arc"))
        } else if in_ui {
            (format!("romfs/ui/{ui_pack}.pack"), format!("{ui_pack}.arc"))
        } else {
            (String::new(), String::new())
        };
        let base_stem = strip_mode(&stem);
        let mut code_refs = sym.get(&stem.to_lowercase()).cloned().unwrap_or_default();
        if code_refs.is_empty() && base_stem != stem && base_stem.chars().count() >= 6 {
            code_refs = sym.get(&base_stem.to_lowercase()).cloned().unwrap_or_default();
        }
        code_refs.truncate(6);
        let mut f = Py::dict();
        f.set("kind", "layout")
            .set("pack", pack.as_str())
            .set("arc_dir", arc.as_str())
            .set("ui_group", ui_pack.as_str())
            .set("group", group.as_str())
            .set("category", category.as_str())
            .set("display_name", display)
            .set("stem", stem.as_str())
            .set("screen", screen)
            .set("mode", mode)
            .set("area", area.map_or(Py::Null, Py::Str))
            .set("pack_file", pack_file)
            .set("arc_member", arc_member)
            .set("width", w)
            .set("height", h)
            .set("pane_count", pane_cnt)
            .set("uses_parts", Py::List(vec![]))
            .set("used_by", Py::List(vec![]))
            .set("animations", Py::List(vec![]))
            .set("also_in", Py::List(vec![]))
            .set("code_refs", Py::List(code_refs))
            .set("sample_text", sample);
        upsert(&mut entries, &mut index, rel, f);
        parts_raw.push((rel.clone(), prt));
        let arc_list = by_arc.entry(arc).or_default();
        match arc_list.iter_mut().find(|(s, _)| *s == stem) {
            Some((_, r)) => *r = rel.clone(),
            None => arc_list.push((stem.clone(), rel.clone())),
        }
        by_stem.entry(stem).or_default().push(rel.clone());
    }

    let resolve = |from_arc: &str, part: &str| -> Option<String> {
        let find = |arc: &str| by_arc.get(arc).and_then(|l| l.iter().find(|(s, _)| s == part)).map(|(_, r)| r.clone());
        if let Some(r) = find(from_arc) {
            return Some(r);
        }
        for fb in ["arcs/ui/common_3d/common_3d", "arcs/ui/common_2d/common_2d", "arcs/ui/common_2way/common_2way"] {
            if let Some(r) = find(fb) {
                return Some(r);
            }
        }
        by_stem.get(part).and_then(|c| c.first().cloned())
    };
    for (rel, prt) in &parts_raw {
        let arc = arc_dir(rel);
        for pname in prt {
            if let Some(target) = resolve(&arc, pname) {
                let i = index[rel];
                entries[i].uses_parts.push(target.clone());
                let t = index[&target];
                entries[t].used_by.push(rel.clone());
            }
        }
    }
    for e in entries.iter_mut() {
        if e.fields.get("category").and_then(Py::as_str) == Some("Maps / Map Marker Icons") {
            continue;
        }
        let stem = e.fields.get("stem").and_then(Py::as_str).unwrap_or("").to_string();
        e.also_in = by_stem.get(&stem).map(|l| l.iter().filter(|r| **r != e.rel).take(16).cloned().collect()).unwrap_or_default();
    }

    for rel in bflan {
        let rel_parts: Vec<&str> = rel.split('/').collect();
        let stem = strip(&file_name(rel), ".bflan.json", ".anim.json");
        let arc = arc_dir(rel);
        let (pack, group, category) = classify(&rel_parts, &stem);
        let empty_arc = Vec::new();
        let arc_lyts = by_arc.get(&arc).unwrap_or(&empty_arc);
        let mut target: Option<(String, String)> = None;
        for (c, r) in arc_lyts {
            if (stem == *c || stem.starts_with(&format!("{c}_"))) && target.as_ref().is_none_or(|(t, _)| c.chars().count() > t.chars().count()) {
                target = Some((c.clone(), r.clone()));
            }
        }
        let (display, mode, area, pack_file, arc_member, w, h, target_rel) = match &target {
            Some((tstem, trel)) => {
                let ti = index[trel];
                entries[ti].animations.push(rel.clone());
                let p = &entries[ti].fields;
                let suffix = stem[tstem.len()..].trim_start_matches('_');
                let label = if suffix.is_empty() { "Base Animation".to_string() } else { humanize_anim_suffix(suffix) };
                let s = |k: &str| p.get(k).cloned().unwrap_or(Py::Null);
                (
                    Py::Str(format!("{} \u{2014} Anim: {label}", p.get("display_name").and_then(Py::as_str).unwrap_or(""))),
                    s("mode"),
                    s("area"),
                    s("pack_file"),
                    s("arc_member"),
                    s("width"),
                    s("height"),
                    Py::Str(trel.clone()),
                )
            }
            None => (
                Py::Str(format!("{stem} (Animation)")),
                Py::from(if stem.contains("_2d") { "2d" } else if stem.contains("_3d") { "3d" } else { "shared" }),
                Py::Null,
                Py::from(""),
                Py::from(""),
                Py::Float(400.0),
                Py::Float(240.0),
                Py::Null,
            ),
        };
        let ui_group = if rel_parts.len() >= 3 && rel_parts[0] == "arcs" && rel_parts[1] == "ui" { rel_parts[2].to_string() } else { pack.clone() };
        let mut f = Py::dict();
        f.set("kind", "anim")
            .set("pack", pack.as_str())
            .set("arc_dir", arc.as_str())
            .set("ui_group", ui_group)
            .set("group", group)
            .set("category", category)
            .set("display_name", display)
            .set("stem", stem.as_str())
            .set("screen", "anim")
            .set("mode", mode)
            .set("area", area)
            .set("pack_file", pack_file)
            .set("arc_member", arc_member)
            .set("width", w)
            .set("height", h)
            .set("pane_count", 0)
            .set("uses_parts", Py::List(vec![]))
            .set("used_by", Py::List(vec![]))
            .set("animations", Py::List(vec![]))
            .set("target_layout", target_rel)
            .set("also_in", Py::List(vec![]))
            .set("code_refs", Py::List(vec![]))
            .set("sample_text", Py::List(vec![]));
        upsert(&mut entries, &mut index, rel, f);
    }

    let mut out: Vec<(String, Py)> = entries
        .into_iter()
        .map(|mut e| {
            e.used_by.sort();
            e.animations.sort();
            let mut f = e.fields;
            f.set("uses_parts", e.uses_parts).set("used_by", e.used_by).set("animations", e.animations).set("also_in", e.also_in);
            (e.rel, f)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    let n = out.len();
    let mut doc = Py::dict();
    doc.set("format", "dqxi-layout-catalog-v1").set("count", n).set("entries", Py::Dict(out));
    let text = dumps_tight(&doc, false);
    let path = layouts.join("layout_catalog.json");
    fs::write(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.shown()))?;
    Ok(format!("game_assets/layouts/layout_catalog.json: {n} entries ({:.1} KB)", text.len() as f64 / 1024.0))
}

/// `raw_entries[rel] = {...}`: a repeated path keeps its place and its cross-reference lists start over.
fn upsert(entries: &mut Vec<Entry>, index: &mut HashMap<String, usize>, rel: &str, fields: Py) {
    let fresh = Entry { rel: rel.to_string(), fields, uses_parts: vec![], used_by: vec![], animations: vec![], also_in: vec![] };
    match index.get(rel) {
        Some(&i) => entries[i] = fresh,
        None => {
            index.insert(rel.to_string(), entries.len());
            entries.push(fresh);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_and_codes() {
        assert_eq!(title_case("abc 2nd x_y"), "Abc 2Nd X_Y");
        assert_eq!(humanize_token("typeB"), "Layout B");
        assert_eq!(humanize_token("bg12"), "Background 12");
        assert_eq!(room_code("b003_001a"), Some(("001", "a")));
        assert_eq!(room_code("b003_001"), Some(("001", "")));
        assert_eq!(room_code("b003_a"), None);
        assert_eq!(letters_digits("select2"), Some(("select", "2")));
        assert!(only_placeholder("XX/XX 12:00") && !only_placeholder("Yes"));
    }
}

// ----------------------------------------------------------- name tables (from tools/build_layout_catalog.py)

const PACK_CATEGORY: &[(&str, &str, &str)] = &[
    ("battle_3d", "Battle", "3D Battle"),
    ("battle_2d", "Battle", "2D Battle"),
    ("dive_dugeon_btl_2way", "Battle", "Tickington Battle"),
    ("common_3d", "Menus & HUD", "3D Menus & HUD"),
    ("common_2d", "Menus & HUD", "2D Menus & HUD"),
    ("common_2way", "Menus & HUD", "Shared (2D & 3D)"),
    ("compactcommon", "Menus & HUD", "Compact & Tutorials"),
    ("equip_3d", "Menus & HUD", "Equipment"),
    ("panel_3d", "Menus & HUD", "Skill Panels"),
    ("record_3d", "Records & Story", "Battle Records"),
    ("stamp_3d", "Records & Story", "Mini Medal Album"),
    ("memories_3d", "Records & Story", "Memories (3D)"),
    ("memories_2d", "Records & Story", "Memories (2D)"),
    ("present_3d", "Records & Story", "Gifts & DLC"),
    ("title", "Title & Cinematics", "Title & Save/Load"),
    ("logo_3d", "Title & Cinematics", "Logos (3D & 2D)"),
    ("logo_2d", "Title & Cinematics", "Logos (3D & 2D)"),
    ("cutscene_3d", "Title & Cinematics", "Cutscenes"),
    ("credit_3d", "Title & Cinematics", "Credits"),
    ("smith_3d", "Minigames", "Fun-Size Forge"),
    ("casino_slot_3d", "Minigames", "Casino Slots"),
    ("poker_3d", "Minigames", "Casino Poker"),
    ("roulette_3d", "Minigames", "Casino Roulette"),
    ("horseRace_3d", "Minigames", "Horse Racing"),
    ("dive_dugeon_2way", "Tickington", "Altar & Echoes"),
    ("stpass_3d", "Tickington", "StreetPass & Tockles"),
];
const MAP_ICON_NAMES: &[(&str, &str)] = &[
    ("icon_abarrier", "Barrier Marker"),
    ("icon_acamp", "Campsite Marker"),
    ("icon_acastle", "Castle Marker"),
    ("icon_acave", "Cave Marker"),
    ("icon_adive", "Tockle / Pastword Marker"),
    ("icon_ahut", "Shelter Marker"),
    ("icon_anpc_action", "NPC Action Marker"),
    ("icon_anpc_next", "Story Destination Marker"),
    ("icon_anpc_quest", "Quest Giver Marker"),
    ("icon_aship", "Ship Marker"),
    ("icon_aship2", "Ship Marker (Small)"),
    ("icon_atemple", "Temple Marker"),
    ("icon_atower", "Tower Marker"),
    ("icon_avillage", "Village Marker"),
    ("icon_bbank", "Bank Marker"),
    ("icon_bboat", "Boat Marker"),
    ("icon_bchurch", "Church Marker"),
    ("icon_binn", "Inn Marker"),
    ("icon_bitem", "Item Shop Marker"),
    ("icon_bivyA", "Sparkly Spot / Campfire A Marker"),
    ("icon_bivyB", "Sparkly Spot / Campfire B Marker"),
    ("icon_bkeshin", "Weathercow / Spirit Marker"),
    ("icon_bnpc", "NPC Marker"),
    ("icon_bprotection", "Armour Shop Marker"),
    ("icon_bpub", "Tavern Marker"),
    ("icon_bweapon", "Weapon Shop Marker"),
    ("icon_city", "City / Town Marker"),
    ("icon_gim_book_blue", "Blue Tome Gimmick Marker"),
    ("icon_gim_book_red", "Red Tome Gimmick Marker"),
    ("icon_gim_book_yellow", "Yellow Tome Gimmick Marker"),
    ("icon_gim_floor", "Floor Switch Marker"),
    ("icon_gim_warp", "Teleportal Marker"),
    ("icon_rider", "Mount Marker"),
    ("icon_stairs", "Stairs Marker"),
    ("icon_wbase", "World Map Marker Base (2D)"),
    ("icon_wbase2", "World Map Marker Base (3D)"),
    ("icon_wsea", "Sea Route Marker"),
    ("icon_wsky", "Sky Route / Cetacea Marker"),
];
const EXACT_STEM_NAMES: &[(&str, &str)] = &[
    ("bank_2d_up", "Bank Screen (2D, Top)"),
    ("bank_3d_up", "Bank Screen (3D, Top)"),
    ("battle_2d_lw", "Battle Command Screen (2D, Bottom)"),
    ("battle_2d_up", "Battle Field HUD (2D, Top)"),
    ("battle_3d_lw", "Battle Command Screen (3D, Bottom)"),
    ("battle_3d_up", "Battle Field HUD (3D, Top)"),
    ("battle_3d_up_hud", "Battle Party & Enemy HUD (3D, Top)"),
    ("battle_up_3d_pop", "Battle Floating Popups Container (3D)"),
    ("callvip_2d_up", "VIP Tockle Call Screen (2D, Top)"),
    ("callvip_3d_up", "VIP Tockle Call Screen (3D, Top)"),
    ("capture_spirit_2d_up", "Tockle Recruitment Screen (2D, Top)"),
    ("capture_spirit_3d_up", "Tockle Recruitment Screen (3D, Top)"),
    ("casino_coin_shop_2d_up", "Casino Token Counter Screen (2D, Top)"),
    ("casino_coin_shop_3d_up", "Casino Token Counter Screen (3D, Top)"),
    ("casino_prize_2d_up", "Casino Prize Exchange Screen (2D, Top)"),
    ("casino_prize_3d_up", "Casino Prize Exchange Screen (3D, Top)"),
    ("compactcommon_3d_lw", "Compact Common Screen (3D, Bottom)"),
    ("compactcommon_3d_up", "Compact Common Screen (3D, Top)"),
    ("credit_3d_lw", "Staff Credits Screen (3D, Bottom)"),
    ("credit_3d_up", "Staff Credits Screen (3D, Top)"),
    ("dive_dngn_btl_3d_up", "Tickington Dungeon Battle HUD (Top)"),
    ("dive_dngn_btlhud_3d_up", "Tickington Battle Status HUD (Top)"),
    ("dive_dngn_btlmsg_3d_up", "Tickington Battle Message Banner (Top)"),
    ("dive_dngn_caption_3d_up", "Tickington Dungeon Caption (Top)"),
    ("dive_dngn_damage_3d_up", "Tickington Damage Display (Top)"),
    ("dive_dngn_logo_3d_up", "Tickington Pastworld Title Logo (Top)"),
    ("dive_dngn_main_3d_up", "Tickington Dungeon Exploration HUD (Top)"),
    ("dive_dngn_sklgauge_3d_up", "Tickington Skill Gauge (Top)"),
    ("dive_sortie_3d_up", "Tickington Tockle Squad Sortie (Top)"),
    ("equip_change_back_3d", "Equipment Change Background"),
    ("equip_change_front_3d", "Equipment Change Foreground"),
    ("hud_balloon_3d", "NPC Speech Bubble HUD"),
    ("hud_emotion_3d", "Emote Icon Bubble HUD"),
    ("hud_emotion_chara_3d", "Character Emote Bubble HUD"),
    ("item_details_3d", "Item Details Window"),
    ("kyoukai_2d_up", "Church Menu Screen (2D, Top)"),
    ("kyoukai_3d_up", "Church Menu Screen (3D, Top)"),
    ("location_2d_up", "Location Banner Screen (2D, Top)"),
    ("location_3d_up", "Location Banner Screen (3D, Top)"),
    ("logoBG_3d_up", "Title Logo Backdrop (3D, Top)"),
    ("logo_3d_up", "Title Logo Overlay (3D, Top)"),
    ("maincamp_2d_up", "Campsite Menu Screen (2D, Top)"),
    ("maincamp_3d_up", "Campsite Menu Screen (3D, Top)"),
    ("mainequip_2d_up", "Equipment Menu Screen (2D, Top)"),
    ("mainequip_3d_up", "Equipment Menu Screen (3D, Top)"),
    ("mainitem_2d_up", "Items Menu Screen (2D, Top)"),
    ("mainitem_3d_up", "Items Menu Screen (3D, Top)"),
    ("mainmenu_2d_lw", "Main Field Menu (2D, Bottom)"),
    ("mainmenu_2d_up", "Main Field Menu (2D, Top)"),
    ("mainmenu_3d_lw", "Main Field Menu (3D, Bottom)"),
    ("mainmenu_3d_up", "Main Field Menu (3D, Top)"),
    ("mainspell_2d_up", "Spells & Healing Menu Screen (2D, Top)"),
    ("mainspell_3d_up", "Spells & Healing Menu Screen (3D, Top)"),
    ("mainstatus_2d_lw", "Party Attributes Screen (2D, Bottom)"),
    ("mainstatus_2d_up", "Party Attributes Screen (2D, Top)"),
    ("mainstatus_3d_lw", "Party Attributes Screen (3D, Bottom)"),
    ("mainstatus_3d_up", "Party Attributes Screen (3D, Top)"),
    ("mainstrategy_2d_up", "Misc / Tactics Menu Screen (2D, Top)"),
    ("mainstrategy_3d_up", "Misc / Tactics Menu Screen (3D, Top)"),
    ("pop", "Floating Battle Popup Container"),
    ("pop_critical_num", "Critical Hit Damage Digits"),
    ("pop_damage", "HP Damage Popup"),
    ("pop_damage2", "Multi-Hit HP Damage Popup"),
    ("pop_damage_num", "HP Damage Digits"),
    ("pop_heal", "HP Recovery Popup"),
    ("pop_heal_num", "HP Recovery Digits"),
    ("pop_miss", "Miss / Evade Popup"),
    ("pop_mpdamage", "MP Damage Popup"),
    ("pop_mpdamage_num", "MP Damage Digits"),
    ("pop_mpheal", "MP Recovery Popup"),
    ("pop_mpheal_num", "MP Recovery Digits"),
    ("pre_dive_2d_up", "Altar of Echoes Entry Screen (2D, Top)"),
    ("pre_dive_3d_up", "Altar of Echoes Entry Screen (3D, Top)"),
    ("result_lvup", "Level Up Banner"),
    ("roulette_tip_win_rate_anim", "Roulette Payout Rate Tip"),
    ("shop_2d_up", "Shop Screen (2D, Top)"),
    ("shop_3d_up", "Shop Screen (3D, Top)"),
    ("smith_back", "Fun-Size Forge Backdrop"),
    ("smith_front", "Fun-Size Forge Foreground"),
    ("stpass_navi_2d_up", "StreetPass Guide Screen (2D, Top)"),
    ("stpass_navi_3d_up", "StreetPass Guide Screen (3D, Top)"),
    ("stpass_senreki_2d_lw", "StreetPass Records Screen (2D, Bottom)"),
    ("stpass_senreki_3d_lw", "StreetPass Records Screen (3D, Bottom)"),
    ("sysmessage_2d_up", "System Message Screen (2D, Top)"),
    ("sysmessage_3d_up", "System Message Screen (3D, Top)"),
    ("talk_2d_up", "Dialogue Overlay Screen (2D, Top)"),
    ("talk_3d_up", "Dialogue Overlay Screen (3D, Top)"),
    ("target", "Battle Target Reticle"),
    ("target_plural_3d", "Multi-Target Selector (3D)"),
    ("target_single_3d", "Single-Target Selector (3D)"),
    ("tutorial_2d_up", "Tutorial Screen (2D, Top)"),
    ("tutorial_3d_up", "Tutorial Screen (3D, Top)"),
    ("uma_2d_up", "Horse Racing Menu Screen (2D, Top)"),
    ("uma_3d_up", "Horse Racing Menu Screen (3D, Top)"),
    ("vehicle_2d_up", "Mount / Ship HUD Screen (2D, Top)"),
    ("vehicle_3d_up", "Mount / Ship HUD Screen (3D, Top)"),
    ("win_active_lw_3d", "Active Turn Border Glow (Bottom)"),
    ("win_active_up_3d", "Active Turn Border Glow (Top)"),
    ("win_fade_3d", "Screen Fade Overlay"),
    ("win_gold_2d", "Gold Counter Window (2D)"),
    ("win_gold_3d", "Gold Counter Window (3D)"),
    ("win_hp_2d", "HP Gauge Window (2D)"),
    ("win_hp_3d", "HP Gauge Window (3D)"),
    ("win_hpmp_2d", "HP & MP Gauge Window (2D)"),
    ("win_hpmp_3d", "HP & MP Gauge Window (3D)"),
    ("win_mp_2d", "MP Gauge Window (2D)"),
    ("win_mp_3d", "MP Gauge Window (3D)"),
    ("win_icon_check", "Checkmark Icon"),
    ("win_icon_check_2d", "Checkmark Icon (2D)"),
    ("win_loading_3d", "Loading Screen Overlay"),
    ("win_movie_txt_3d", "Cutscene Subtitles Window"),
    ("win_skip_3d", "Cutscene Skip Prompt"),
    ("win_talk_2d", "Dialogue Window (2D)"),
    ("win_talk_3d", "Dialogue Window (3D)"),
    ("win_talk_base_2d", "Dialogue Speaker Nameplate Frame (2D)"),
    ("win_talk_base_3d", "Dialogue Speaker Nameplate Frame (3D)"),
    ("win_talk_base_lw_2d", "Bottom-Screen Dialogue Nameplate Frame (2D)"),
    ("win_talk_fukubiki_2d", "Tombola Dialogue Window (2D)"),
    ("win_talk_fukubiki_3d", "Tombola Dialogue Window (3D)"),
    ("win_talk_lw_2d", "Bottom-Screen Dialogue Window (2D)"),
    ("win_yesno_2d", "Yes / No Prompt Window (2D)"),
    ("win_yesno_3d", "Yes / No Prompt Window (3D)"),
    ("win_yesno_lw_2d", "Bottom-Screen Yes / No Prompt (2D)"),
];
const WORD_MAP: &[(&str, &str)] = &[
    ("dougu", "Items"),
    ("fukuro", "Item Bag"),
    ("jumon", "Spells"),
    ("tokugi", "Abilities"),
    ("renkei", "Pep Powers"),
    ("sakusen", "Tactics & Misc"),
    ("tsuyosa", "Attributes"),
    ("sougae", "Equipment"),
    ("irekae", "Line-Up"),
    ("settei", "Settings"),
    ("kyoukai", "Church"),
    ("yadoya", "Inn"),
    ("bukiya", "Shop"),
    ("boushi", "Tockle Hat"),
    ("kaji", "Forge"),
    ("kaji2", "Forging"),
    ("senreki", "Battle Records"),
    ("stpass", "StreetPass"),
    ("dive", "Tickington"),
    ("dngn", "Dungeon"),
    ("uma", "Horse Racing"),
    ("racing", "Horse Racing"),
    ("houjyu", "Orbs"),
    ("soul", "Serpent's Soul"),
    ("hope", "Drustan's Wishes"),
    ("bind", "Draconian Quest"),
    ("fukubiki", "Tombola"),
    ("callvip", "VIP Tockle Call"),
    ("stamp", "Mini Medal Stamp"),
    ("stampLL", "Stamp (XL)"),
    ("stampL", "Stamp (L)"),
    ("stampM", "Stamp (M)"),
    ("stampS", "Stamp (S)"),
    ("training", "Wheel of Harma"),
    ("memories", "Memories"),
    ("past", "Altar of Echoes"),
    ("present", "Gifts & DLC"),
    ("load", "Save & Load"),
    ("talk", "Dialogue"),
    ("yesno", "Yes / No"),
    ("hpmp", "HP / MP"),
    ("gold", "Gold"),
    ("fade", "Fade"),
    ("skip", "Skip"),
    ("location", "Location Banner"),
    ("balloon", "Speech Bubble"),
    ("emotion", "Emote"),
    ("movie", "Cutscene"),
    ("slot", "Slots"),
    ("poker", "Poker"),
    ("roulette", "Roulette"),
    ("casino", "Casino"),
    ("credit", "Credits"),
    ("title", "Title"),
    ("logo", "Logo"),
    ("logoBG", "Logo Backdrop"),
    ("skill", "Skill Panel"),
    ("hibi", "Cracks"),
    ("atari", "Hit Glow"),
    ("panel", "Skill Panel"),
    ("equip", "Equipment"),
    ("bank", "Bank"),
    ("camp", "Campsite"),
    ("tutorial", "Tutorial"),
    ("sysmessage", "System Message"),
    ("dungeon", "Dungeon"),
    ("common", "Common"),
    ("map", "Map"),
    ("monster", "Monsters"),
    ("quest", "Quests"),
    ("recipe", "Recipes"),
    ("buki", "Weapons"),
    ("bougu", "Armour"),
    ("accessory", "Accessories"),
    ("history", "Story Log"),
    ("record", "Play Stats"),
    ("itemget", "Item Reward"),
    ("coinget", "Token Payout"),
    ("jackpot", "Jackpot"),
    ("belt", "Slot Reel"),
    ("freespin", "Free Spins"),
    ("metalchange", "Metal Mode"),
    ("slimeknight", "Slime Knight"),
    ("slime", "Slime"),
    ("angel", "Angel"),
    ("king", "King Slime"),
    ("tower", "Tower"),
    ("bar", "BAR"),
    ("box", "Chest"),
    ("seven", "777"),
    ("queen", "Queen"),
    ("rot", "Spin"),
    ("lamp", "Lamp"),
    ("bet", "Bet"),
    ("plate", "Plate"),
    ("display", "Display"),
    ("side", "Side"),
    ("num", "Counter"),
    ("numA", "Counter A"),
    ("numB", "Counter B"),
    ("card", "Cards"),
    ("key", "Key"),
    ("cursor", "Cursor"),
    ("caption", "Caption"),
    ("command", "Command"),
    ("enemy", "Enemy"),
    ("party", "Party"),
    ("result", "Results"),
    ("state", "Status Effects"),
    ("target", "Target"),
    ("message", "Message"),
    ("message2", "Message (Alt)"),
    ("mode", "Mode"),
    ("mode2", "Mode (Alt)"),
    ("operation", "Controls"),
    ("operation2", "Controls (Alt)"),
    ("how", "Controls Hint"),
    ("guide", "Guide"),
    ("sort", "Sort"),
    ("sort2", "Sort (Alt)"),
    ("sort3", "Sort (Type 3)"),
    ("lineup", "Lineup"),
    ("have", "Owned"),
    ("hand", "Inventory Hand"),
    ("details", "Details"),
    ("detail", "Details"),
    ("param", "Stats"),
    ("profile", "Profile"),
    ("config", "Config"),
    ("place", "Destination"),
    ("scenario", "Chapter"),
    ("story", "Story"),
    ("save", "Save Slot"),
    ("save2", "Save Slot 2"),
    ("caution", "Warning"),
    ("chara", "Character"),
    ("default", "Default"),
    ("mask", "Mask"),
    ("keyboard", "Keyboard"),
    ("name", "Name Entry"),
    ("c", "Complete"),
    ("complete", "Complete"),
    ("prize", "Prizes"),
    ("coin", "Tokens"),
    ("calllist", "Call List"),
    ("capture", "Capture"),
    ("continue", "Continue"),
    ("dragonquest", "DQ Title"),
    ("peaple", "Visitor List"),
    ("region", "Region"),
    ("rank", "Rank"),
    ("sex", "Gender"),
    ("sortie", "Sortie"),
    ("start", "Start"),
    ("stock", "Stock"),
    ("type", "Type"),
    ("warning", "Warning"),
    ("age", "Age"),
    ("album", "Album"),
    ("birthday", "Birthday"),
    ("gauge", "Gauge"),
    ("critical", "Critical"),
    ("power", "Power"),
    ("overlap", "Overlay"),
    ("material", "Materials"),
    ("pop", "Popup"),
    ("pop2", "Popup (Alt)"),
    ("lock", "Locked"),
    ("line", "Line"),
    ("change", "Swap"),
    ("get", "Acquire"),
    ("point", "Points"),
    ("reset", "Rectify / Reset"),
    ("status", "Status"),
    ("arrow", "Arrow"),
    ("hud", "HUD"),
    ("scroll", "Scroll"),
    ("time", "Time of Day"),
    ("check", "Check"),
    ("color", "Colour"),
    ("com", "Command"),
    ("move", "Move"),
    ("hp", "HP"),
    ("hp2", "HP (Alt)"),
    ("text", "Text"),
    ("txt", "Text"),
    ("tex", "Texture"),
    ("txtB", "Text B"),
    ("txtC2", "Text C2"),
    ("txtE2", "Text E2"),
    ("lineA", "Divider Line A"),
    ("lineB", "Divider Line B"),
    ("pict", "Picture"),
    ("copyright", "Copyright"),
    ("effect", "Effect"),
    ("bg", "Background"),
    ("frame", "Frame"),
    ("main", "Main"),
    ("select", "Select"),
    ("list", "List"),
    ("icon", "Icon"),
    ("btl", "Battle"),
    ("btlhud", "Battle HUD"),
    ("btlmsg", "Battle Message"),
    ("sklgauge", "Skill Gauge"),
    ("hero", "Luminary"),
    ("camu", "Erik"),
    ("velonica", "Veronica"),
    ("sena", "Serena"),
    ("sena2", "Serena (Act 2)"),
    ("sylvia", "Sylvando"),
    ("rou", "Rab"),
    ("martina", "Jade"),
    ("graig", "Hendrik"),
    ("n", "Normal"),
    ("m", "Metal"),
    ("l", "Large"),
    ("s", "Small"),
    ("s2", "Small (Alt)"),
    ("top", "Top"),
    ("bottom", "Bottom"),
    ("center", "Center"),
];
const ANIM_SUFFIX_WORDS: &[(&str, &str)] = &[
    ("in", "Enter"),
    ("out", "Exit"),
    ("open", "Open"),
    ("close", "Close"),
    ("loop", "Loop"),
    ("wait", "Idle"),
    ("select", "Selected"),
    ("unselect", "Deselected"),
    ("disabled", "Disabled"),
    ("enable", "Enabled"),
    ("decide", "Confirm"),
    ("cancel", "Cancel"),
    ("on", "On"),
    ("off", "Off"),
    ("start", "Start"),
    ("end", "End"),
    ("stop", "Stop"),
    ("cursor", "Cursor"),
    ("flash", "Flash"),
    ("hit", "Hit"),
    ("miss", "Miss"),
    ("critical", "Critical"),
    ("damage", "Damage"),
    ("heal", "Heal"),
    ("poor", "Low / Weak"),
    ("good", "Good"),
    ("great", "Great"),
    ("perfect", "Perfect"),
    ("up", "Up"),
    ("down", "Down"),
    ("left", "Left"),
    ("right", "Right"),
    ("next", "Next"),
    ("prev", "Previous"),
    ("page", "Page"),
    ("push", "Press"),
    ("rot", "Spin"),
    ("change", "Change"),
    ("clear", "Clear"),
    ("get", "Acquire"),
    ("lose", "Lose"),
    ("win", "Win"),
    ("bonus", "Bonus"),
    ("fever", "Fever"),
    ("jackpot", "Jackpot"),
    ("reach", "Near Miss"),
    ("active", "Active"),
    ("inactive", "Inactive"),
    ("show", "Show"),
    ("hide", "Hide"),
    ("fadein", "Fade In"),
    ("fadeout", "Fade Out"),
];
const PREFIX_KIND: &[(&str, &str)] = &[
    ("win", "Window"),
    ("menu", "Menu"),
];
