//! The drafts in `editor_projects` next to the mod: which ones the mod does not have yet, and the first start with a
//! project of an older version, which wrote drafts without the mod and sometimes the mod without its draft.

use crate::paths::Shown;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::game_version as gv;
use crate::pack::Pack;
use crate::{asset_replace, edits};

#[derive(Clone, Debug, Default)]
pub struct Drafts {
    /// levels with a draft that is not in the mod
    pub levels: Vec<String>,
    /// levels with events that are not in the mod
    pub events: Vec<String>,
    /// chest contents, monster groups or day colours are not in the mod
    pub shared: bool,
    /// which of them, in words
    pub shared_what: BTreeSet<&'static str>,
    /// first start with this project: levels whose draft got changes back that only the mod had
    pub adopted: Vec<String>,
    /// see [`outside`]
    pub outside: BTreeSet<String>,
    /// levels only the editor has, so nothing of them can go into the mod
    pub not_in_game: BTreeSet<String>,
    /// where the mod and the drafts from before are, on the first start
    pub backup: String,
}

fn in_words(w: &Written) -> &'static str {
    match w.member.as_str() {
        "fixed_drop_param.bxon" => "Chest contents",
        "glitter_drop_param.bxon" => "Sparkly spots",
        "encount_table.bxon" => "Monster groups",
        _ => "Day and night colours",
    }
}

/// In a folder that is kept for each game version, like the mod itself.
fn marker(root: &Path) -> PathBuf {
    root.join("build/edit_state/carried_over.json")
}

/// This project has not been opened with a version that keeps edit files, and there is something in it.
pub fn is_old(root: &Path) -> bool {
    !marker(root).is_file() && !old_files(root).is_empty()
}

fn old_files(root: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    for dir in ["mod/romfs", "mod/code", "editor_projects"] {
        gv::walk_files(&root.join(dir), &mut all);
    }
    all
}

/// Everything at the start: takes an old project over, then looks for drafts that are not in the mod.
pub fn check(root: &Path) -> Result<Drafts, String> {
    let mut out = Drafts::default();
    if !marker(root).is_file() {
        let files = old_files(root);
        if !files.is_empty() {
            let backup = edits::new_backup(root);
            for f in &files {
                let to = backup.join(f.strip_prefix(root).unwrap_or(f));
                std::fs::create_dir_all(to.parent().unwrap_or(root)).and_then(|()| std::fs::copy(f, &to)).map_err(|e| format!("{}: {e}", f.shown()))?;
            }
            out.backup = backup.strip_prefix(root).unwrap_or(&backup).to_string_lossy().replace('\\', "/");
            edits::refresh(root)?;
            adopt(root, &mut out)?;
        }
        gv::write_json_indent1(&marker(root), &json!({"since": gv::now_iso(), "backup": out.backup}))?;
    }
    out.outside = outside(root, &edits::list(root)?);
    out.not_in_game = not_in_game(root);
    waiting(root, &mut out);
    Ok(out)
}

/// Levels the mod changes in a way that their draft does not have and the Level Editor cannot show: another tool or
/// another mod made them. A save writes a level from the game's file, so it would throw that away.
pub fn outside(root: &Path, list: &[edits::Loaded]) -> BTreeSet<String> {
    let level = |l: &edits::Loaded| Some(l.record.file.strip_prefix("level3d/")?.strip_suffix(".pack")?.to_string());
    // added or removed objects: the draft has them, or nobody does
    let known = |l: &String| draft(root, l).is_some_and(|d| d["ops"].as_array().is_some_and(|o| !o.is_empty()));
    list.iter().filter(|l| !edits::by_value(l)).filter_map(level).filter(|l| !known(l)).collect()
}

fn not_in_game(root: &Path) -> BTreeSet<String> {
    let new = gv::read_json(&root.join("editor_projects/new_ids.json")).unwrap_or_default();
    let new: BTreeSet<&str> = new["maps"].as_array().into_iter().flatten().filter_map(|m| m["name"].as_str()).collect();
    let maps = std::fs::read_dir(root.join("game_assets/maps")).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok());
    maps.filter(|l| root.join("game_assets/maps").join(l).join("scene.json").is_file())
        .filter(|l| !new.contains(l.as_str()) && !["level3d", "level2d"].iter().any(|d| root.join("game_data/packs").join(d).join(l).is_dir()))
        .collect()
}

/// The draft changes the level file. Its list of objects is only a copy of what the level has.
pub fn has_edits(root: &Path, level: &str) -> bool {
    let empty = |v: &Value| v.is_null() || v.as_array().is_some_and(Vec::is_empty) || v.as_object().is_some_and(serde_json::Map::is_empty);
    draft(root, level).is_some_and(|d| d.as_object().is_some_and(|d| d.iter().any(|(k, v)| !v.is_string() && k != "objects" && !empty(v))))
}

/// A copy of the level's files in the mod; its folder, from the project folder.
pub fn keep_level(root: &Path, level: &str) -> Result<String, String> {
    let backup = edits::new_backup(root);
    for dir in ["level3d", "level2d"] {
        let file = format!("mod/romfs/{dir}/{level}.pack");
        if root.join(&file).is_file() {
            let to = backup.join(&file);
            std::fs::create_dir_all(to.parent().unwrap_or(root)).and_then(|()| std::fs::copy(root.join(&file), &to)).map_err(|e| format!("{file}: {e}"))?;
        }
    }
    Ok(backup.strip_prefix(root).unwrap_or(&backup).to_string_lossy().replace('\\', "/"))
}

/// The level's draft; `None` without one.
fn draft(root: &Path, level: &str) -> Option<Value> {
    gv::read_json(&root.join("editor_projects").join(format!("{level}.json"))).filter(|v| v["edits"].is_array() || v["ops"].is_array())
}

fn adopt(root: &Path, out: &mut Drafts) -> Result<(), String> {
    for l in edits::list(root)? {
        let Some(level) = l.record.file.strip_prefix("level3d/").and_then(|f| f.strip_suffix(".pack")) else { continue };
        if !edits::by_value(&l) {
            continue;
        }
        let mut doc = draft(root, level).unwrap_or_else(|| json!({"format": "DQXI_LEVEL_EDIT", "map": level}));
        let mut list = doc["edits"].as_array().cloned().unwrap_or_default();
        let known: BTreeSet<usize> = list.iter().filter_map(|e| edits::position(e["offset"].as_str()?)).collect();
        let n = list.len();
        list.extend(l.record.edits.iter().filter(|e| e.at.as_deref().and_then(edits::position).is_some_and(|at| !known.contains(&at))).map(|e| json!({"offset": e.at, "type": e.kind, "value": e.now})));
        if list.len() > n {
            doc["edits"] = list.into();
            gv::write_json_indent1(&root.join("editor_projects").join(format!("{level}.json")), &doc)?;
            out.adopted.push(level.into());
        }
    }
    Ok(())
}

fn waiting(root: &Path, out: &mut Drafts) {
    let names = |dir: &str| -> Vec<String> {
        let list = std::fs::read_dir(root.join(dir)).into_iter().flatten().flatten();
        let mut names: Vec<String> = list.filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".json")?.to_string())).collect();
        names.sort();
        names
    };
    let has_level = |l: &str| root.join("game_assets/maps").join(l).join("scene.json").is_file();
    let mut packs = Packs { root, read: BTreeMap::new() };
    let mut looked = false;
    for level in names("editor_projects").into_iter().filter(|l| has_level(l) && !out.not_in_game.contains(l)).collect::<Vec<_>>() {
        if draft(root, &level).is_none() {
            continue;
        }
        let path = root.join("editor_projects").join(format!("{level}.json"));
        match asset_replace::would_write(root, &level, &path) {
            Ok(list) => {
                looked = true;
                let (shared, own): (Vec<_>, Vec<_>) = list.into_iter().partition(|w| w.shared);
                out.shared_what.extend(shared.iter().filter(|w| packs.lacks(w)).map(in_words));
                if own.iter().any(|w| packs.lacks(w)) {
                    out.levels.push(level);
                }
            }
            // it does not fit the level: saving it says why
            Err(_) => out.levels.push(level),
        }
    }
    // the shared ones are written with any level
    let shared = ["loot_tables", "encounter_tables", "day_cycle"].iter().any(|f| root.join("editor_projects").join(format!("{f}.json")).is_file());
    if !looked && shared {
        let any = std::fs::read_dir(root.join("game_assets/maps")).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|l| has_level(l));
        let empty = root.join("build/draft_check/empty.json");
        if gv::write_json_indent1(&empty, &json!({"format": "DQXI_LEVEL_EDIT", "edits": []})).is_ok()
            && let Some(list) = any.take(20).find_map(|l| asset_replace::would_write(root, &l, &empty).ok())
        {
            out.shared_what = list.iter().filter(|w| w.shared && packs.lacks(w)).map(in_words).collect();
        }
    }
    out.shared = !out.shared_what.is_empty();
    let _ = std::fs::remove_dir_all(root.join("build/draft_check"));
    for level in names("editor_projects/events").into_iter().filter(|l| !l.ends_with(".built") && !out.not_in_game.contains(l)).collect::<Vec<_>>() {
        let read = |ending: &str| gv::read_json(&root.join("editor_projects/events").join(format!("{level}{ending}")));
        let events = read(".json").unwrap_or_default();
        let lists = ["events", "conditions", "exits"].map(|k| events[k].as_array().cloned().unwrap_or_default());
        let built = read(".built.json").unwrap_or_default();
        let same = ["events", "conditions", "exits"].iter().zip(&lists).all(|(k, l)| built[*k].as_array().map_or(&[][..], Vec::as_slice) == l.as_slice());
        if !same {
            out.events.push(level);
        }
    }
}

/// One part of a pack as a level save would write it.
pub struct Written {
    pub pack: String,
    /// empty: the whole file
    pub member: String,
    /// what it was made from; `None`: the game's
    pub original: Option<Vec<u8>>,
    pub data: Vec<u8>,
    /// a table that all levels share
    pub shared: bool,
}

struct Packs<'a> {
    root: &'a Path,
    /// (the game's, the mod's)
    read: BTreeMap<String, [Option<Pack>; 2]>,
}

impl Packs<'_> {
    /// The mod does not have what this save changes. What else the mod changes there does not count.
    fn lacks(&mut self, w: &Written) -> bool {
        let root = self.root;
        if w.member.is_empty() {
            return std::fs::read(root.join("mod/romfs").join(&w.pack)).ok().as_ref() != Some(&w.data);
        }
        let [game, own] = self.read.entry(w.pack.clone()).or_insert_with(|| ["game_data/romfs", "mod/romfs"].map(|d| Pack::parse(&std::fs::read(root.join(d).join(&w.pack)).ok()?).ok()));
        let of = |p: &Option<Pack>| p.as_ref().and_then(|p| Some(p.data(p.entries.iter().find(|e| e.name == w.member)?).to_vec()));
        let game = w.original.clone().or_else(|| of(game)).unwrap_or_default();
        let own = of(own).unwrap_or_else(|| game.clone());
        if game == w.data {
            return false;
        }
        if game.len() != w.data.len() || own.len() != w.data.len() {
            return own != w.data;
        }
        (0..game.len()).any(|i| w.data[i] != game[i] && own[i] != w.data[i])
    }
}
