//! New levels, items and monsters that got their OWN id (no existing row taken over), `tools/table_extend.py editor`.
//!
//! * `editor_projects/new_ids.json` lists them (name, title, donor) so the editor can show them by name.
//! * Their tables only exist in the mod: `build/mod_tables/<table>.bxon` mirrors the grown copy (written by
//!   `tools/export_mod.stage_member`), and [`table_path`] prefers it while it still matches the mod pack, so a panel
//!   never edits the retail-sized table (saving that over the grown one would crash the game; the stager refuses it).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use serde::Deserialize;

#[allow(dead_code)]
#[derive(Clone, Debug, Default, Deserialize)]
pub struct NewMap {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub donor: String,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default, Deserialize)]
pub struct NewRow {
    pub row: usize,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub donor_row: usize,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Registry {
    #[serde(default)]
    pub maps: Vec<NewMap>,
    #[serde(default)]
    pub items: Vec<NewRow>,
    #[serde(default)]
    pub monsters: Vec<NewRow>,
}

impl Registry {
    pub fn map_by_id(&self, id: u32) -> Option<&NewMap> {
        self.maps.iter().find(|m| m.id == id)
    }
    pub fn map_by_name(&self, name: &str) -> Option<&NewMap> {
        self.maps.iter().find(|m| m.name == name)
    }
}

/// Item rows the save can track. The retail "obtained" / "forged" bit arrays end at 2,880; past that the editor
/// installs the save extension (tools/save_ext.py), whose arrays hold 4,096.
pub const ITEM_LIMIT: usize = 4096;

struct Cached {
    file: PathBuf,
    stamp: u128,
    checked: std::time::Instant,
    reg: std::sync::Arc<Registry>,
}

static CACHE: Mutex<Option<Cached>> = Mutex::new(None);

/// Forgets the cached id tables (after a game version switch).
pub(crate) fn reset_cache() {
    if let Ok(mut g) = CACHE.lock() {
        *g = None;
    }
}

fn stamp(p: &Path) -> u128 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// The registry, re-read when the file changes. The file is looked at most once a second, so this is cheap
/// enough for per-row labels.
pub fn registry(root: &Path) -> std::sync::Arc<Registry> {
    let file = root.join("editor_projects").join("new_ids.json");
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = cache.as_mut()
        && c.file == file {
            if c.checked.elapsed() < std::time::Duration::from_secs(1) {
                return c.reg.clone();
            }
            c.checked = std::time::Instant::now();
            if stamp(&file) == c.stamp {
                return c.reg.clone();
            }
        }
    let st = stamp(&file);
    let reg: Registry = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let reg = std::sync::Arc::new(reg);
    *cache = Some(Cached { file, stamp: st, checked: std::time::Instant::now(), reg: reg.clone() });
    reg
}

/// Read the registry again now (after a tool changed it).
pub fn invalidate() {
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Remember the project root for [`current`] (the editor calls this when it loads its tables).
pub fn set_root(root: &Path) {
    let _ = ROOT.set(root.to_path_buf());
}

/// The registry of the project root given to [`set_root`] (empty before that).
pub fn current() -> std::sync::Arc<Registry> {
    ROOT.get().map(|r| registry(r)).unwrap_or_default()
}

/// Where a table is read from: the mod's grown copy while it matches `mod/romfs/<pack>`, else the retail one.
/// `rel` is a `game_data/packs` path with or without extension, e.g. `syscmn/item`, `gamecmn/enemy_base.json`,
/// or `battlecmn/enemy_action_array`.
pub fn table_path(root: &Path, rel: &str) -> PathBuf {
    let norm = rel.replace('\\', "/");
    let key = norm
        .strip_suffix(".json")
        .or_else(|| norm.strip_suffix(".bxon"))
        .unwrap_or(&norm);
    let retail = root.join("game_data").join("packs").join(key).with_extension("bxon");
    let Some((folder, _)) = key.rsplit_once('/') else { return retail };
    let pack = format!("{folder}.pack");
    let file = root.join("mod").join("romfs").join(&pack);
    let Ok(meta) = std::fs::metadata(&file) else { return retail };
    let now = (meta.len(), stamp(&file));
    // the pack was changed by something else than a save: take its tables over, once for each state of the pack
    if !is_current(root, &pack, now) {
        static TRIED: Mutex<Vec<(PathBuf, (u64, u128))>> = Mutex::new(Vec::new());
        let mut tried = TRIED.lock().unwrap_or_else(|e| e.into_inner());
        if !tried.contains(&(file.clone(), now)) {
            if let Err(e) = dqxi_formats::modfs::renew_tables(root, &pack) {
                eprintln!("{pack}: {e}");
            }
            tried.retain(|(f, _)| *f != file);
            tried.push((file.clone(), now));
        }
    }
    let mirror = root.join("build").join("mod_tables").join(key).with_extension("bxon");
    let same = |e: &serde_json::Value| fits(e, &pack, std::fs::metadata(&file).map_or(0, |m| m.len()), stamp(&file));
    if mirror.is_file() && index(root).get(key).is_some_and(same) { mirror } else { retail }
}

fn index(root: &Path) -> serde_json::Value {
    std::fs::read_to_string(root.join("build/mod_tables/index.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn fits(entry: &serde_json::Value, pack: &str, size: u64, time: u128) -> bool {
    entry["pack"] == pack && entry["size"].as_u64() == Some(size) && entry["mtime_ns"].as_u64().is_some_and(|ns| u128::from(ns) == time)
}

/// The copies of a pack's tables are from the pack as it is now.
fn is_current(root: &Path, pack: &str, now: (u64, u128)) -> bool {
    let all = index(root);
    let mut of = all.as_object().into_iter().flatten().map(|(_, e)| e).filter(|e| e["pack"] == pack).peekable();
    of.peek().is_some() && of.all(|e| fits(e, pack, now.0, now.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retail_without_mirror() {
        let root = std::env::temp_dir().join(format!("dqxi_new_ids_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("build/mod_tables/syscmn")).unwrap();
        std::fs::create_dir_all(root.join("mod/romfs")).unwrap();
        // no mirror file: retail
        assert!(table_path(&root, "gamecmn/enemy_base").ends_with("game_data/packs/gamecmn/enemy_base.bxon"));
        // a mirror whose pack stamp matches: mirror (both bare stem and `.json` schema rel)
        std::fs::write(root.join("build/mod_tables/syscmn/item.bxon"), b"x").unwrap();
        std::fs::write(root.join("mod/romfs/syscmn.pack"), b"pack").unwrap();
        let ns = stamp(&root.join("mod/romfs/syscmn.pack"));
        let index = format!(r#"{{"syscmn/item": {{"pack": "syscmn.pack", "size": 4, "mtime_ns": {ns}}}}}"#);
        std::fs::write(root.join("build/mod_tables/index.json"), index).unwrap();
        assert!(table_path(&root, "syscmn/item").starts_with(root.join("build")));
        assert!(table_path(&root, "syscmn/item.json").starts_with(root.join("build")));
        assert!(table_path(&root, "syscmn\\item.bxon").starts_with(root.join("build")));
        // the mod pack changed afterwards (other tool, reset): retail again
        std::fs::write(root.join("mod/romfs/syscmn.pack"), b"other").unwrap();
        assert!(table_path(&root, "syscmn/item").starts_with(root.join("game_data")));
        assert!(table_path(&root, "syscmn/item.json").starts_with(root.join("game_data")));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A pack put into the mod by hand: its edits show, and another save does not go back to the game's table.
    #[test]
    fn a_pack_changed_from_outside_is_read_again() {
        let game = Path::new(env!("CARGO_MANIFEST_DIR")).join("../game_data");
        let Ok(pack) = std::fs::read(game.join("romfs/gamecmn.pack")) else { return };
        let root = std::env::temp_dir().join(format!("dqxi_outside_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["game_data/romfs", "game_data/packs/gamecmn", "mod/romfs"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let (skills, spells) = (std::fs::read(game.join("packs/gamecmn/skill_param.bxon")).unwrap(), std::fs::read(game.join("packs/gamecmn/spell.bxon")).unwrap());
        std::fs::write(root.join("game_data/romfs/gamecmn.pack"), &pack).unwrap();
        let with = |pack: &[u8], member: &str, table: &[u8], at: usize, v: u8| {
            let mut t = table.to_vec();
            t[at] = v;
            (dqxi_formats::pack::rebuild(pack, member, &t).unwrap(), t)
        };
        let read = |rel: &str| std::fs::read(table_path(&root, rel)).ok();
        let file = root.join("mod/romfs/gamecmn.pack");
        // never saved by Studio
        let (one, first) = with(&pack, "skill_param.bxon", &skills, 0x2C + 660, 7);
        std::fs::write(&file, &one).unwrap();
        assert_eq!(read("gamecmn/skill_param.json"), Some(first.clone()));
        assert!(table_path(&root, "gamecmn/spell").starts_with(root.join("game_data")), "the same as in the game");
        // changed again, in another table too
        let (two, second) = with(&one, "spell.bxon", &spells, 0x2C + 238, 9);
        std::fs::write(&file, &two).unwrap();
        assert_eq!((read("gamecmn/skill_param"), read("gamecmn/spell")), (Some(first), Some(second)));
        // back to the game's
        std::fs::write(&file, &pack).unwrap();
        assert_eq!((read("gamecmn/skill_param"), read("gamecmn/spell")), (Some(skills), Some(spells)));
        let _ = std::fs::remove_dir_all(&root);
    }
}
