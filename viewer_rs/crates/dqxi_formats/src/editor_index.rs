//! Indexes the editor panels read: ports of `tools/item_catalog.py`, `tools/drop_row_users.py` and
//! `tools/slot_info.py` (all under `game_assets/maps/`).

use crate::paths::Shown;
use crate::extract::write_text;
use crate::json::{dumps_compact, dumps_with_indent, load_each, load_file, Py};
use crate::table::{Schemas, Table, Val};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

fn maps(root: &Path) -> PathBuf {
    root.join("game_assets").join("maps")
}

fn rel_win(p: &Path, root: &Path) -> String {
    let s = p.strip_prefix(root).unwrap_or(p).to_string_lossy().into_owned();
    if cfg!(windows) { s.replace('/', "\\") } else { s }
}

// ------------------------------------------------------------------------------------ item catalog

/// Category and sub-category of an item from its type byte (`item_kind`).
fn category_of_kind(kind: i64) -> Option<(&'static str, &'static str)> {
    Some(match kind {
        0 | 37..=39 => ("Consumables", "Consumables"),
        1..=8 => ("Materials", ["Ores", "Wood", "Cloth", "Gems", "Leather", "Bones", "Stones", "Misc"][kind as usize - 1]),
        9 => ("Key Items", "Key Items"),
        10 => ("Recipes", "Recipe Books"),
        11..=20 => (
            "Weapons",
            ["Swords", "Knives", "Axes", "Wands", "Boomerangs", "Greatswords", "Claws", "Spears", "Whips", "Heavy Wands"][kind as usize - 11],
        ),
        21..=27 => ("Armour", ["Shields", "Greatshields", "Hats", "Helmets", "Clothes", "Armour", "Robes"][kind as usize - 21]),
        28..=34 => ("Accessories", ["Earrings", "Necklaces", "Rings", "Gloves", "Bracers", "Boots", "Charms"][kind as usize - 28]),
        35 => ("Other", "Other"),
        36 => ("Accessories", "Tockle Gear"),
        _ => return None,
    })
}

fn guess_category(icon: &str) -> &'static str {
    for (prefix, cat) in [
        ("w_", "Weapons"),
        ("a_", "Armour"),
        ("s_", "Armour"),
        ("h_", "Armour"),
        ("i_acc", "Accessories"),
        ("i_use", "Consumables"),
        ("i_mat", "Materials"),
        ("i_rec", "Recipes"),
        ("i_key", "Key Items"),
        ("i_imp", "Key Items"),
    ] {
        if icon.starts_with(prefix) {
            return cat;
        }
    }
    "Other"
}

/// `" ".join(text.split())`
fn flat(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

/// `item_catalog.py [--table FILE]`: `item_catalog.json` + `item_names.json` from an (edited) item table.
pub fn item_catalog(root: &Path, table: Option<&Path>) -> Result<String, String> {
    let dir = maps(root);
    let edited = root.join("build/table_edits/syscmn/item.bxon");
    let retail_p = root.join("game_data/packs/syscmn/item.bxon");
    let path = table.map(Path::to_path_buf).unwrap_or_else(|| if edited.is_file() { edited } else { retail_p.clone() });
    let schemas = Schemas::load(root)?;
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.shown()));
    let t = Table::new(&schemas, "syscmn/item.json", read(&path)?)?;
    let retail = Table::new(&schemas, "syscmn/item.json", read(&retail_p)?)?;
    for stem in ["item_catalog", "item_names"] {
        let keep = dir.join(format!("{stem}.retail.json"));
        let cur = dir.join(format!("{stem}.json"));
        if !keep.is_file() && cur.is_file() {
            std::fs::copy(&cur, &keep).map_err(|e| e.to_string())?;
        }
    }
    let mut old: HashMap<i64, Py> = HashMap::new();
    if let Ok(Py::List(l)) = load_file(&dir.join("item_catalog.retail.json")) {
        for e in l {
            if let Some(id) = e.get("id").and_then(Py::as_int) {
                old.insert(id, e);
            }
        }
    }
    let names_f = ["name", "description", "icon", "upgrade_level", "buy_price", "sell_price"];
    let mut names = match load_file(&dir.join("item_names.retail.json")) {
        Ok(d @ Py::Dict(_)) => d,
        _ => Py::dict(),
    };
    let mut catalog = vec![];
    let int_of = |v: Val| match v {
        Val::Int(i) => i,
        Val::Float(f) => f as i64,
        Val::Str(s) => s.parse().unwrap_or(0),
    };
    for row in 0..t.len() {
        let name = flat(&t.value(row, "name")?.text());
        let icon = t.value(row, "icon")?.text();
        let prev = old.get(&(row as i64));
        if name.is_empty() && prev.is_none() {
            continue;
        }
        if let Some(prev) = prev
            && row < retail.len() {
                let mut same = true;
                for f in names_f {
                    if t.value(row, f)? != retail.value(row, f)? {
                        same = false;
                        break;
                    }
                }
                if same {
                    // keep the saved categories, but the text comes from the table in place: after a
                    // game version switch the same row has the other version's name
                    let mut e = prev.clone();
                    e.set("name", name.as_str()).set("desc", flat(&t.value(row, "description")?.text()));
                    catalog.push(e);
                    if !name.is_empty() {
                        names.set(&row.to_string(), name.as_str());
                    }
                    continue;
                }
            }
        let (cat, sub) = match prev {
            Some(p) => (p.get("cat").cloned().unwrap_or(Py::Null), p.get("sub").cloned().unwrap_or(Py::Null)),
            None => {
                let guess = guess_category(&icon);
                let (cat, sub) = category_of_kind(int_of(t.value(row, "item_kind")?)).unwrap_or((guess, guess));
                (Py::Str(cat.into()), Py::Str(sub.into()))
            }
        };
        let mut e = Py::dict();
        e.set("id", row as i64)
            .set("name", name.as_str())
            .set("desc", flat(&t.value(row, "description")?.text()))
            .set("icon", icon.as_str())
            .set("cat", cat)
            .set("sub", sub)
            .set("upg", int_of(t.value(row, "upgrade_level")?))
            .set("buy", int_of(t.value(row, "buy_price")?))
            .set("sell", int_of(t.value(row, "sell_price")?));
        catalog.push(e);
        if !name.is_empty() {
            names.set(&row.to_string(), name.as_str());
        }
    }
    let n_names = names.items().len();
    write_text(&dir.join("item_catalog.json"), &dumps_compact(&Py::List(catalog.clone()), false)).map_err(|e| e.to_string())?;
    write_text(&dir.join("item_names.json"), &dumps_compact(&names, false)).map_err(|e| e.to_string())?;
    Ok(format!("item catalog: {} rows, {n_names} names from {}", catalog.len(), rel_win(&path, root)))
}

// ------------------------------------------------------------------------------------ drop row users

fn walk_drop_rows(node: &Py, level: &str, users: &mut BTreeMap<i64, BTreeSet<String>>) {
    match node {
        Py::Dict(items) => {
            if let Some(Py::List(props)) = node.get("props") {
                for p in props {
                    if p.get("name").and_then(Py::as_str) == Some("drop row")
                        && let Some(v) = p.get("value").and_then(Py::as_int)
                            && (0..0xFFFF).contains(&v) {
                                users.entry(v).or_default().insert(level.to_string());
                            }
                }
            }
            for (_, v) in items {
                walk_drop_rows(v, level, users);
            }
        }
        Py::List(l) => l.iter().for_each(|v| walk_drop_rows(v, level, users)),
        _ => {}
    }
}

/// `sorted(MAPS.glob(pattern))` for `*/<file prefix>*.json` (Windows: case-insensitive order).
fn scene_files(dir: &Path, prefix: &str, exact: bool) -> Vec<PathBuf> {
    let mut out = vec![];
    for d in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if !d.path().is_dir() {
            continue;
        }
        for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
            let n = f.file_name().to_string_lossy().to_lowercase();
            let hit = if exact { n == format!("{prefix}.json") } else { n.starts_with(prefix) && n.ends_with(".json") };
            if hit && f.path().is_file() {
                out.push(f.path());
            }
        }
    }
    out.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    out
}

/// The levels of the game that use each chest row: row -> names. The list is made when it is not there yet.
pub fn chest_users(root: &Path) -> Option<serde_json::Map<String, serde_json::Value>> {
    let path = maps(root).join("drop_row_users.json");
    if !path.is_file() {
        drop_row_users(root).ok()?;
    }
    let mut doc: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if let serde_json::Value::Object(rows) = doc["rows"].take() { Some(rows) } else { None }
}

/// `drop_row_users.py`: which retail levels use each fixed_drop_param row.
pub fn drop_row_users(root: &Path) -> Result<String, String> {
    let dir = maps(root);
    let mut users: BTreeMap<i64, BTreeSet<String>> = BTreeMap::new();
    let files = scene_files(&dir, "scene", false);
    let new = crate::table_extend::new_levels(root);
    load_each(&files, |i, doc| {
        let level = files[i].parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned();
        if new.contains(&level) {
            return Ok(());
        }
        walk_drop_rows(&doc?, &level, &mut users);
        Ok(())
    })?;
    let mut rows = Py::dict();
    for (r, u) in &users {
        rows.set(&r.to_string(), Py::List(u.iter().map(|s| Py::Str(s.clone())).collect()));
    }
    let mut doc = Py::dict();
    doc.set("format", "DQXI_DROP_ROW_USERS").set("rows", rows);
    let out = dir.join("drop_row_users.json");
    write_text(&out, &dumps_with_indent(&doc, 0)).map_err(|e| e.to_string())?;
    Ok(format!("{} rows used -> {}", users.len(), rel_win(&out, root)))
}

// ------------------------------------------------------------------------------------ slot info

/// `slot_info.py`: how safe each level slot is to take over for a new map.
pub fn slot_info(root: &Path) -> Result<String, String> {
    let dir = maps(root);
    let links_doc = load_file(&dir.join("script_links.json"))?;
    let links = links_doc.get("levels").ok_or("KeyError: 'levels'")?;
    let mut by_id: HashMap<i64, String> = HashMap::new();
    for (k, v) in links.items() {
        if let Some(id) = v.get("map_id").and_then(Py::as_int) {
            by_id.insert(id, k.clone());
        }
    }
    let mut exits_in: HashMap<String, i64> = HashMap::new();
    // MAPS.glob("*/scene.json"): order does not matter for counting
    let scenes = scene_files(&dir, "scene", true);
    load_each(&scenes, |i, doc| {
        let Ok(doc) = doc else { return Ok(()) };
        let here = scenes[i].parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned();
        let objs = doc.get("objects").and_then(Py::as_list).unwrap_or(&[]);
        for o in objs {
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
                .and_then(Py::as_int);
            if let Some(level) = dest.and_then(|d| by_id.get(&d))
                && *level != here {
                    *exits_in.entry(level.clone()).or_default() += 1;
                }
        }
        Ok(())
    })?;
    let taken: BTreeSet<String> = match load_file(&root.join("editor_projects").join("level_map_overrides.json")) {
        Ok(Py::Dict(d)) => d.into_iter().map(|(k, _)| k).collect(),
        Ok(Py::List(l)) => l.into_iter().filter_map(|v| if let Py::Str(s) = v { Some(s) } else { None }).collect(),
        _ => BTreeSet::new(),
    };
    let bg = root.join("game_data").join("packs").join("3d").join("bg");
    let mut sorted: Vec<&(String, Py)> = links.items().iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = Py::dict();
    let mut free_n = 0;
    for (level, v) in sorted {
        let own_bg = bg.join(level).is_dir();
        let ex = exits_in.get(level).copied().unwrap_or(0);
        let checks = match v.get("mentions") {
            Some(Py::List(l)) => l.len(),
            Some(Py::Dict(d)) => d.len(),
            Some(Py::Str(s)) => s.chars().count(),
            _ => 0,
        };
        let is_taken = taken.contains(level);
        let free = own_bg && ex == 0 && checks == 0 && !is_taken;
        free_n += free as usize;
        let mut info = Py::dict();
        info.set("map_id", v.get("map_id").cloned().unwrap_or(Py::Null))
            .set("own_bg", own_bg)
            .set("exits_in", ex)
            .set("script_checks", checks)
            .set("taken", is_taken)
            .set("free", free);
        out.set(level, info);
    }
    let n = out.items().len();
    let path = dir.join("slot_info.json");
    write_text(&path, &dumps_with_indent(&out, 0)).map_err(|e| e.to_string())?;
    Ok(format!("{free_n} free of {n} slots -> {}", path.shown()))
}
