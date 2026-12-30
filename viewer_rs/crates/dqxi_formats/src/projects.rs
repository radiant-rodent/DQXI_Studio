//! Several mods on one set of game data. The main project holds the extracted game; every other project is a folder in
//! `projects/` with its own mod, level edits and settings, and links to the rest. Folders the editor only reads are linked as
//! a whole (junctions, which need no administrator); where it writes, the folder is the project's own and its files are hard
//! links or copies, so that nothing one project writes shows up in another.
//!
//! `projects/list.json` in the main project knows them all, and which one was open last.

use crate::paths::Shown;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// In every project made here.
const MARK: &str = "project.json";
pub const MAIN: &str = "Main project";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub name: String,
    /// from the main project's folder when it lies in it; empty for the main project
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct List {
    pub projects: Vec<Entry>,
    /// `path` of the one that was open last
    pub last: String,
}

/// The project that holds the game data `root` works with; `root` itself for the main one.
pub fn main_of(root: &Path) -> PathBuf {
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    root.parent().and_then(crate::paths::find_root).unwrap_or(root)
}

/// It was made here, so it shares the game data with others.
pub fn is_linked(root: &Path) -> bool {
    root.join(MARK).is_file()
}

fn list_path(main: &Path) -> PathBuf {
    main.join("projects").join("list.json")
}

impl List {
    /// The projects next to the main one that are still there. The main one comes first.
    pub fn load(main: &Path) -> List {
        let mut l: List = std::fs::read(list_path(main)).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        l.projects.retain(|p| !p.name.trim().is_empty() && (p.path.is_empty() || main.join(&p.path).join("tools").is_dir()));
        if !l.projects.iter().any(|p| p.path.is_empty()) {
            l.projects.insert(0, Entry { name: MAIN.into(), path: String::new() });
        }
        l.projects.sort_by_key(|p| (!p.path.is_empty(), p.name.to_lowercase()));
        l
    }

    fn save(&self, main: &Path) -> Result<(), String> {
        let path = list_path(main);
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())? + "\n";
        let write = || {
            std::fs::create_dir_all(main.join("projects"))?;
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, text)?;
            std::fs::rename(&tmp, &path)
        };
        write().map_err(|e| format!("{}: {e}", path.shown()))
    }

    /// How `root` is written in the list.
    pub fn key(main: &Path, root: &Path) -> String {
        let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
        match root.strip_prefix(main) {
            Ok(p) => p.to_string_lossy().replace('\\', "/"),
            Err(_) => root.to_string_lossy().into_owned(),
        }
    }

    pub fn name_of(&self, key: &str) -> Option<&str> {
        self.projects.iter().find(|p| p.path == key).map(|p| p.name.as_str())
    }
}

/// The list, with the open project in it even when nobody has named it yet.
pub fn all(root: &Path) -> List {
    let main = main_of(root);
    let mut l = List::load(&main);
    let key = List::key(&main, root);
    if l.name_of(&key).is_none() {
        let own = std::fs::read(root.join("mod/mod.json")).ok().and_then(|d| serde_json::from_slice::<serde_json::Value>(&d).ok());
        let name = own.and_then(|v| v["name"].as_str().map(str::to_string)).filter(|n| !n.trim().is_empty());
        let folder = || root.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        l.projects.push(Entry { name: name.unwrap_or_else(folder), path: key });
    }
    l
}

pub fn folder(root: &Path, e: &Entry) -> PathBuf {
    let main = main_of(root);
    if e.path.is_empty() { main } else { tidy(&main.join(&e.path)) }
}

/// The same path with one kind of slash: the list is written with `/`, Windows shows `\`.
pub fn tidy(path: &Path) -> PathBuf {
    path.components().collect()
}

/// What is wrong with a name for a project.
pub fn check_name(root: &Path, name: &str, but: Option<&str>) -> Result<(), &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give it a name");
    }
    if all(root).projects.iter().any(|p| p.name.eq_ignore_ascii_case(name) && Some(p.path.as_str()) != but) {
        return Err("There is a project with this name already");
    }
    Ok(())
}

pub fn rename(root: &Path, key: &str, name: &str) -> Result<(), String> {
    check_name(root, name, Some(key))?;
    let mut l = all(root);
    l.projects.iter_mut().filter(|p| p.path == key).for_each(|p| p.name = name.trim().into());
    l.save(&main_of(root))
}

/// Opened next time.
pub fn remember(root: &Path, key: &str) -> Result<(), String> {
    let mut l = all(root);
    l.last = key.into();
    l.save(&main_of(root))
}

/// The project that was open last, if it is another one than `main` and still there.
pub fn last(main: &Path) -> Option<PathBuf> {
    let l = List::load(main);
    let p = l.projects.iter().find(|p| p.path == l.last && !p.path.is_empty())?;
    Some(main.join(&p.path)).filter(|p| other_game(main, p).is_none())
}

// ------------------------------------------------------------------------------------------ making one

/// Never taken along: what belongs to one project, and what only the main one needs.
const OWN: [&str; 14] = [
    "mod", "editor_projects", "build", "out", "projects", "third_party", "game_data", "game_assets", ".git", "orchestration", "tests", "progress", "audit", "local_paths.json",
];
/// Folders that are the project's own, because new levels, sheets or converted files are added to them.
const OPEN: [&str; 21] = [
    "game_data", "game_data/romfs", "game_data/romfs/level3d", "game_data/romfs/level2d", "game_data/romfs/3d", "game_data/romfs/3d/bg", "game_data/romfs/ui", "game_data/romfs/ui/map",
    "game_data/packs", "game_data/packs/level3d", "game_data/packs/level2d", "game_data/packs/3d", "game_data/packs/3d/bg", "game_data/packs/ui", "game_data/packs/ui/map",
    "game_data/packs/2d", "game_data/packs/2d/model", "game_assets", "game_assets/tables", "game_assets/models", "game_assets/textures",
];
/// Here the folders in them are the project's own too: the editor writes next to a level's or table's files.
const DEEP: [&str; 3] = ["game_assets/maps", "game_assets/tables", "game_assets/textures/2d_sprites"];
/// Their files are written again by the editor (item names, model lists), so they are copied, not linked.
const COPIED: [&str; 3] = ["game_assets", "game_assets/maps", "game_assets/models"];
/// Work in `build/` that belongs to the mod. The rest of it is made again when needed.
const WORK: [&str; 18] = [
    "edit_state", "edits", "event_edits", "level_events", "level_settings", "level_music", "script_edits", "text_edits", "asset_edits", "table_extend", "mod_tables", "outfits", "npc_structure",
    "staged", "collision_gen", "map_image", "level_save", "effects2d",
];

/// A new project called `name`: empty, or with everything `from` has.
pub fn create(root: &Path, name: &str, copy: bool) -> Result<Entry, String> {
    check_name(root, name, None)?;
    let main = main_of(root);
    let from = if copy { root.to_path_buf() } else { main.clone() };
    let name = name.trim();
    let safe: String = name.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).collect();
    let safe = Some(safe.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "project".into());
    let dir = main.join("projects");
    let to = (1..).map(|n| dir.join(if n == 1 { safe.clone() } else { format!("{safe} {n}") })).find(|p| !p.exists()).unwrap_or_default();
    // under another name until it is complete
    let half = dir.join(format!("{}.new", to.file_name().unwrap_or_default().to_string_lossy()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.shown()))?;
    // left by a start that was cut off
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().ends_with(".new") && e.path().join("mod").is_dir() && !is_linked(&e.path()) {
            remove(&e.path())?;
        }
    }
    let made = fill(&main, &from, &half, copy).and_then(|()| std::fs::rename(&half, &to).map_err(|e| format!("{}: {e}", to.shown())));
    if let Err(e) = made {
        let _ = remove(&half);
        return Err(e);
    }
    let e = Entry { name: name.into(), path: List::key(&main, &to) };
    let mut l = all(root);
    l.projects.push(e.clone());
    l.save(&main)?;
    Ok(e)
}

/// Whether `delete` takes it: a project made here that is not the open one.
pub fn can_delete(root: &Path, e: &Entry) -> bool {
    let main = main_of(root);
    let dir = folder(root, e);
    e.path.starts_with("projects/") && is_linked(&dir) && List::key(&main, root) != e.path
}

/// Deletes a project and takes it off the list. Its mod and its edits are kept in `projects/deleted`, which is returned.
pub fn delete(root: &Path, key: &str) -> Result<PathBuf, String> {
    let main = main_of(root);
    let mut l = all(root);
    let e = l.projects.iter().find(|p| p.path == key).cloned().ok_or("This project is not there any more")?;
    if !can_delete(root, &e) {
        return Err("This project cannot be deleted here".into());
    }
    let dir = folder(root, &e);
    let name = dir.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let bin = main.join("projects").join("deleted");
    let keep = (1..).map(|n| bin.join(if n == 1 { name.clone() } else { format!("{name} {n}") })).find(|p| !p.exists()).unwrap_or_default();
    std::fs::create_dir_all(&keep).map_err(|e| format!("{}: {e}", keep.shown()))?;
    for d in ["mod", "editor_projects"] {
        if dir.join(d).is_dir() {
            std::fs::rename(dir.join(d), keep.join(d)).map_err(|e| format!("{}: {e}. Is something in it still open?", dir.join(d).shown()))?;
        }
    }
    l.projects.retain(|p| p.path != key);
    if l.last == key {
        l.last.clear();
    }
    l.save(&main)?;
    remove(&dir)?;
    Ok(keep)
}

/// Deletes a project's folder. Links go as links; what they point to stays.
fn remove(dir: &Path) -> Result<(), String> {
    std::fs::remove_dir_all(dir).map_err(|e| format!("{}: {e}", dir.shown()))
}

fn fill(main: &Path, from: &Path, to: &Path, copy: bool) -> Result<(), String> {
    let bad = |p: &Path, e: std::io::Error| format!("{}: {e}", p.shown());
    std::fs::create_dir_all(to.join("mod/romfs")).map_err(|e| bad(to, e))?;
    for d in ["editor_projects", "build", "out"] {
        std::fs::create_dir_all(to.join(d)).map_err(|e| bad(to, e))?;
    }
    for e in std::fs::read_dir(main).map_err(|e| bad(main, e))?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if OWN.contains(&name.as_str()) {
            continue;
        }
        if e.path().is_dir() {
            junction(&e.path(), &to.join(&name))?;
        } else {
            std::fs::copy(e.path(), to.join(&name)).map_err(|x| bad(&e.path(), x))?;
        }
    }
    // files that exist because of a level the other mod added
    let mut skip: BTreeSet<String> = BTreeSet::new();
    if copy {
        for d in ["mod", "editor_projects"].map(String::from).into_iter().chain(WORK.map(|w| format!("build/{w}"))) {
            if from.join(&d).is_dir() {
                copy_all(&from.join(&d), &to.join(&d))?;
            }
        }
    } else {
        skip = derived(from);
    }
    let mut jobs = Vec::new();
    for d in ["game_data", "game_assets"] {
        if from.join(d).is_dir() {
            mirror(from, to, d, &skip, copy, &mut jobs)?;
        }
    }
    // thousands of small steps, most of them waiting for the drive
    if let Some(e) = crate::extract::par_in_order(&jobs, |j| j.run()).into_iter().find_map(Result::err) {
        return Err(e);
    }
    if !copy {
        // the names as the game has them, not as the other mod changed them
        for n in ["item_names", "item_catalog"] {
            let retail = to.join(format!("game_assets/maps/{n}.retail.json"));
            if retail.is_file() {
                std::fs::copy(&retail, to.join(format!("game_assets/maps/{n}.json"))).map_err(|e| bad(&retail, e))?;
            }
        }
    }
    mark(main, to)
}

/// Notes which game files the links are for.
fn mark(main: &Path, at: &Path) -> Result<(), String> {
    let note = serde_json::json!({
        "about": "A DQXI Studio project. The game data in it is linked from the main project.",
        "game": crate::game_version::active(main),
        "since": since(main),
    });
    std::fs::write(at.join(MARK), note.to_string() + "\n").map_err(|e| format!("{}: {e}", at.shown()))
}

/// Changes whenever the game files are exchanged.
fn since(main: &Path) -> String {
    std::fs::read_to_string(main.join("versions/active.json")).unwrap_or_default()
}

fn marked(root: &Path) -> Option<serde_json::Value> {
    serde_json::from_slice(&std::fs::read(root.join(MARK)).ok()?).ok()
}

/// The game version this project was made with, when the main project uses another one now. Its mod does not fit then.
pub fn other_game(main: &Path, root: &Path) -> Option<String> {
    let made = marked(root)?["game"].as_str()?.to_string();
    (made != crate::game_version::active(main)).then_some(made)
}

/// Links the game files again when they were exchanged in the main project (an update of the translation).
pub fn renew(root: &Path) -> Result<(), String> {
    let main = main_of(root);
    if marked(root).is_none_or(|m| m["since"].as_str() == Some(&since(&main))) || other_game(&main, root).is_some() {
        return Ok(());
    }
    let own = derived(root);
    for d in OPEN.iter().filter(|d| !COPIED.contains(d) && !DEEP.contains(d)).chain(DEEP.iter().filter(|d| !COPIED.contains(d))) {
        again(&main, root, d, &own)?;
    }
    // the files of the levels, not the lists next to them, which are the project's own
    for e in std::fs::read_dir(main.join("game_assets/maps")).into_iter().flatten().flatten().filter(|e| e.path().is_dir()) {
        let one = format!("game_assets/maps/{}", e.file_name().to_string_lossy());
        if !own.contains(&one) && root.join(&one).is_dir() {
            again(&main, root, &one, &own)?;
        }
    }
    mark(&main, root)
}

fn again(main: &Path, root: &Path, rel: &str, own: &BTreeSet<String>) -> Result<(), String> {
    let deep = DEEP.iter().any(|d| rel == *d || rel.starts_with(&format!("{d}/")));
    for e in std::fs::read_dir(main.join(rel)).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let one = format!("{rel}/{name}");
        let at = root.join(&one);
        if own.contains(&one) || name.contains(".patched.") || name.contains(".generated.") {
            continue;
        }
        if e.path().is_dir() {
            if deep && one != "game_assets/tables/packs" && at.is_dir() {
                again(main, root, &one, own)?;
            }
        } else if at.is_file() {
            let bad = |x: std::io::Error| format!("{}: {x}", at.shown());
            std::fs::remove_file(&at).map_err(bad)?;
            if std::fs::hard_link(e.path(), &at).is_err() {
                std::fs::copy(e.path(), &at).map_err(bad)?;
            }
        }
    }
    Ok(())
}

/// Files that exist because of the levels a project added.
fn derived(root: &Path) -> BTreeSet<String> {
    let new = std::fs::read(root.join("editor_projects/new_ids.json")).ok().and_then(|d| serde_json::from_slice::<serde_json::Value>(&d).ok()).unwrap_or_default();
    let of = |m: &serde_json::Value| m["derived"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(|p| p.replace('\\', "/")).collect::<Vec<_>>();
    new["maps"].as_array().into_iter().flatten().flat_map(of).collect()
}

enum Job {
    Link(PathBuf, PathBuf),
    /// a hard link, or a copy on a drive that has none
    Share(PathBuf, PathBuf),
    Copy(PathBuf, PathBuf),
}

impl Job {
    fn run(&self) -> Result<(), String> {
        let (Job::Link(from, to) | Job::Share(from, to) | Job::Copy(from, to)) = self;
        match self {
            Job::Link(..) => return junction(from, to),
            Job::Share(..) if std::fs::hard_link(from, to).is_ok() => return Ok(()),
            _ => {}
        }
        std::fs::copy(from, to).map(|_| ()).map_err(|e| format!("{}: {e}", from.shown()))
    }
}

/// Makes the project's own folders and lists what goes into them.
fn mirror(from: &Path, to: &Path, rel: &str, skip: &BTreeSet<String>, copy: bool, jobs: &mut Vec<Job>) -> Result<(), String> {
    let (src, dst) = (from.join(rel), to.join(rel));
    let bad = |p: &Path, e: std::io::Error| format!("{}: {e}", p.shown());
    std::fs::create_dir_all(&dst).map_err(|e| bad(&dst, e))?;
    for e in std::fs::read_dir(&src).map_err(|e| bad(&src, e))?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let one = format!("{rel}/{name}");
        if skip.contains(&one) {
            continue;
        }
        // what the editor made from edits
        let made = name.contains(".patched.") || name.contains(".generated.");
        if e.path().is_dir() {
            let deep = DEEP.iter().any(|d| rel == *d || rel.starts_with(&format!("{d}/"))) && one != "game_assets/tables/packs";
            if deep || OPEN.contains(&one.as_str()) || DEEP.contains(&one.as_str()) {
                mirror(from, to, &one, skip, copy, jobs)?;
            } else {
                jobs.push(Job::Link(e.path(), dst.join(&name)));
            }
        } else if made && !copy {
            continue;
        } else if made || COPIED.contains(&rel) {
            jobs.push(Job::Copy(e.path(), dst.join(&name)));
        } else {
            jobs.push(Job::Share(e.path(), dst.join(&name)));
        }
    }
    Ok(())
}

fn copy_all(from: &Path, to: &Path) -> Result<(), String> {
    let bad = |p: &Path, e: std::io::Error| format!("{}: {e}", p.shown());
    std::fs::create_dir_all(to).map_err(|e| bad(to, e))?;
    for e in std::fs::read_dir(from).map_err(|e| bad(from, e))?.flatten() {
        let t = to.join(e.file_name());
        if e.path().is_dir() {
            copy_all(&e.path(), &t)?;
        } else {
            std::fs::copy(e.path(), &t).map_err(|x| bad(&e.path(), x))?;
        }
    }
    Ok(())
}

/// A folder `at` that is `target` (a link to it that needs no special rights).
#[cfg(windows)]
pub fn junction(target: &Path, at: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, OPEN_EXISTING};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::FSCTL_SET_REPARSE_POINT;
    let bad = |e: std::io::Error| format!("The folder {} could not be linked (the drive has to be formatted with NTFS): {e}", at.shown());
    // a link to the real folder, not to another link
    let real = std::fs::canonicalize(target).map_err(bad)?;
    let real = real.to_string_lossy();
    let plain = real.strip_prefix(r"\\?\").unwrap_or(&real);
    if plain.starts_with("UNC") {
        return Err(format!("{plain} is on a network drive, which cannot be linked"));
    }
    let print: Vec<u16> = plain.encode_utf16().collect();
    let name: Vec<u16> = r"\??\".encode_utf16().chain(print.iter().copied()).collect();
    std::fs::create_dir(at).map_err(bad)?;
    // REPARSE_DATA_BUFFER of a mount point: tag, data length, the two names' places and lengths, the names
    let (n, p) = (name.len() * 2, print.len() * 2);
    let mut b: Vec<u8> = 0xA000_0003u32.to_le_bytes().to_vec();
    b.extend(((8 + n + 2 + p + 2) as u16).to_le_bytes());
    b.extend([0, 0]);
    for v in [0, n, n + 2, p] {
        b.extend((v as u16).to_le_bytes());
    }
    b.extend(name.iter().chain(&[0]).chain(&print).chain(&[0]).flat_map(|u| u.to_le_bytes()));
    let wide: Vec<u16> = at.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the path ends with 0, the buffer lives over the call, the handle is closed once
    let done = unsafe {
        let h = CreateFileW(wide.as_ptr(), GENERIC_WRITE, 0, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, std::ptr::null_mut());
        if h == INVALID_HANDLE_VALUE {
            Err(std::io::Error::last_os_error())
        } else {
            let mut got = 0;
            let ok = DeviceIoControl(h, FSCTL_SET_REPARSE_POINT, b.as_ptr().cast(), b.len() as u32, std::ptr::null_mut(), 0, &mut got, std::ptr::null_mut());
            let r = if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) };
            CloseHandle(h);
            r
        }
    };
    done.map_err(|e| {
        let _ = std::fs::remove_dir(at);
        bad(e)
    })
}

#[cfg(not(windows))]
pub fn junction(target: &Path, at: &Path) -> Result<(), String> {
    std::os::unix::fs::symlink(target, at).map_err(|e| format!("{}: {e}", at.shown()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_project_folder_has_one_kind_of_slash() {
        let e = Entry { name: "Mod".into(), path: "projects/60 FPS".into() };
        assert!(!folder(Path::new("C:\\Data\\dqxi none"), &e).to_string_lossy().contains('/'));
        assert_eq!(tidy(Path::new("C:/Data\\a/b")).to_string_lossy(), "C:\\Data\\a\\b");
    }

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn put(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn get(root: &Path, rel: &str) -> String {
        std::fs::read_to_string(root.join(rel)).unwrap_or_default()
    }

    fn main_project(name: &str) -> Tmp {
        let t = Tmp(std::env::temp_dir().join(format!("dqxi projects {name} {}", std::process::id())));
        let _ = std::fs::remove_dir_all(&t.0);
        for (rel, text) in [
            ("tools/schemas.json", "schemas"),
            ("viewer_rs/x.txt", "x"),
            ("editor_prefs.json", "{}"),
            ("local_paths.json", "{}"),
            ("mod/romfs/level3d/a.pack", "main's change"),
            ("editor_projects/a.json", "main's draft"),
            ("editor_projects/new_ids.json", r#"{"maps":[{"name":"n","derived":["game_data\\romfs\\level3d\\n.pack","game_assets\\maps\\n"]}]}"#),
            ("build/level_events/a.json", "events"),
            ("build/junk/big.bin", "junk"),
            ("game_data/romfs/level3d/a.pack", "game"),
            ("game_data/romfs/level3d/n.pack", "added"),
            ("game_data/romfs/sound/s.bin", "sound"),
            ("game_data/packs/level3d/a/level3d.bxon", "game"),
            ("game_assets/maps/item_names.json", "renamed"),
            ("game_assets/maps/item_names.retail.json", "retail"),
            ("game_assets/maps/a/scene.json", "scene"),
            ("game_assets/maps/a/a_chit.generated.rcb", "walls"),
            ("game_assets/maps/n/scene.json", "added"),
            ("game_assets/tables/packs/t/t.json", "table"),
            ("game_assets/tables/t/t.patched.bxon", "patched"),
            ("game_assets/models/packs/m/m.gltf", "model"),
        ] {
            put(&t.0, rel, text);
        }
        t
    }

    #[test]
    fn a_new_project_is_empty_and_keeps_to_itself() {
        let t = main_project("empty");
        let e = create(&t.0, " My: mod ", false).unwrap();
        assert_eq!((e.name.as_str(), e.path.as_str()), ("My: mod", "projects/My_ mod"));
        let p = folder(&t.0, &e);
        // the game is there, the main project's work is not
        for (rel, text) in [
            ("tools/schemas.json", "schemas"), ("game_data/romfs/level3d/a.pack", "game"), ("game_data/romfs/sound/s.bin", "sound"), ("game_data/packs/level3d/a/level3d.bxon", "game"),
            ("game_assets/maps/a/scene.json", "scene"), ("game_assets/tables/packs/t/t.json", "table"), ("game_assets/models/packs/m/m.gltf", "model"), ("game_assets/maps/item_names.json", "retail"),
        ] {
            assert_eq!(get(&p, rel), text, "{rel}");
        }
        for rel in [
            "mod/romfs/level3d/a.pack", "editor_projects/a.json", "editor_projects/new_ids.json", "build/level_events", "game_data/romfs/level3d/n.pack", "game_assets/maps/n",
            "game_assets/maps/a/a_chit.generated.rcb", "game_assets/tables/t/t.patched.bxon", "local_paths.json", "projects",
        ] {
            assert!(!p.join(rel).exists(), "{rel}");
        }
        // what the editor writes stays in it
        for rel in ["game_data/romfs/level3d/z.pack", "game_data/packs/level3d/z/level3d.bxon", "game_assets/maps/z/scene.json", "game_assets/maps/a/a_chit.generated.rcb", "game_assets/tables/t/u.patched.bxon"] {
            let before = get(&t.0, rel);
            put(&p, rel, "from the new project");
            assert_eq!(get(&t.0, rel), before, "{rel}");
        }
        put(&p, "game_assets/maps/item_names.json", "own names");
        put(&p, "editor_prefs.json", "own");
        assert_eq!((get(&t.0, "game_assets/maps/item_names.json"), get(&t.0, "editor_prefs.json")), ("renamed".into(), "{}".into()));
        assert_eq!((main_of(&p), main_of(&t.0)), (t.0.clone(), t.0.clone()));
        assert!(is_linked(&p) && !is_linked(&t.0));

        // deleting the folder leaves what it links to
        remove(&p).unwrap();
        for (rel, text) in [("tools/schemas.json", "schemas"), ("game_data/romfs/sound/s.bin", "sound"), ("game_data/packs/level3d/a/level3d.bxon", "game"), ("game_assets/maps/a/scene.json", "scene")] {
            assert_eq!(get(&t.0, rel), text, "{rel}");
        }
        assert_eq!(all(&t.0).projects.len(), 1, "a deleted project is not listed");
    }

    /// Exchanging the game files replaces them, which would leave a linked project with the old ones.
    #[test]
    fn exchanged_game_files_are_linked_again() {
        let t = main_project("renew");
        put(&t.0, "versions/active.json", r#"{"active":"en","since":"1"}"#);
        let e = create(&t.0, "Side", false).unwrap();
        let p = folder(&t.0, &e);
        put(&p, "editor_projects/new_ids.json", r#"{"maps":[{"derived":["game_data\\romfs\\level3d\\n.pack"]}]}"#);
        put(&p, "game_data/romfs/level3d/n.pack", "own level");
        put(&p, "game_assets/maps/item_names.json", "own names");
        for (rel, text) in [("game_data/romfs/level3d/a.pack", "newer"), ("game_assets/maps/a/scene.json", "newer")] {
            std::fs::remove_file(t.0.join(rel)).unwrap();
            put(&t.0, rel, text);
        }
        put(&t.0, "versions/active.json", r#"{"active":"en","since":"2"}"#);
        renew(&p).unwrap();
        for (rel, text) in [
            ("game_data/romfs/level3d/a.pack", "newer"), ("game_assets/maps/a/scene.json", "newer"), ("game_data/romfs/level3d/n.pack", "own level"), ("game_assets/maps/item_names.json", "own names"),
        ] {
            assert_eq!(get(&p, rel), text, "{rel}");
        }
        remember(&p, &e.path).unwrap();
        assert_eq!(last(&t.0), Some(p.clone()));
        // another language: its mod does not fit
        std::fs::remove_file(t.0.join("versions/active.json")).unwrap();
        put(&t.0, "versions/active.json", r#"{"active":"original","since":"3"}"#);
        assert_eq!((other_game(&t.0, &p).as_deref(), last(&t.0)), (Some("en"), None));
    }

    #[test]
    fn a_copy_has_the_work_of_the_open_project() {
        let t = main_project("copy");
        let a = create(&t.0, "A", true).unwrap();
        let a = folder(&t.0, &a);
        put(&a, "mod/romfs/level3d/b.pack", "A's change");
        put(&a, "game_assets/maps/z/scene.json", "A's level");
        // from inside a project, not only from the main one
        let e = create(&a, "B", true).unwrap();
        let b = folder(&a, &e);
        assert_eq!(b, t.0.join("projects").join("B"));
        for (rel, text) in [
            ("mod/romfs/level3d/a.pack", "main's change"), ("mod/romfs/level3d/b.pack", "A's change"), ("editor_projects/a.json", "main's draft"), ("build/level_events/a.json", "events"),
            ("game_assets/maps/a/a_chit.generated.rcb", "walls"), ("game_assets/maps/z/scene.json", "A's level"), ("game_data/romfs/level3d/n.pack", "added"), ("game_data/romfs/sound/s.bin", "sound"),
        ] {
            assert_eq!(get(&b, rel), text, "{rel}");
        }
        assert!(!b.join("build/junk").exists());
        put(&b, "mod/romfs/level3d/a.pack", "B's");
        assert_eq!((get(&a, "mod/romfs/level3d/a.pack"), get(&t.0, "mod/romfs/level3d/a.pack")), ("main's change".into(), "main's change".into()));
        // the links go to the main project, so A can be removed
        remove(&a).unwrap();
        assert_eq!((get(&b, "game_data/romfs/sound/s.bin"), get(&b, "tools/schemas.json")), ("sound".into(), "schemas".into()));
    }

    #[test]
    fn a_deleted_project_leaves_the_others_and_its_own_work() {
        let t = main_project("delete");
        let root = t.0.clone();
        let e = create(&root, "Second", false).unwrap();
        let dir = folder(&root, &e);
        put(&dir, "mod/romfs/a.pack", "mine");
        remember(&root, &e.path).unwrap();
        assert!(!can_delete(&dir, &e), "the open one");
        assert!(delete(&root, "").is_err(), "the main one");
        let before: Vec<_> = std::fs::read_dir(root.join("game_data")).unwrap().flatten().map(|e| e.file_name()).collect();
        let kept = delete(&root, &e.path).unwrap();
        assert!(!dir.exists() && all(&root).projects.len() == 1 && last(&root).is_none());
        assert_eq!(get(&kept, "mod/romfs/a.pack"), "mine");
        let after: Vec<_> = std::fs::read_dir(root.join("game_data")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert!(!before.is_empty() && before == after, "the shared game files must stay");
    }

    #[test]
    fn the_list_names_and_remembers_projects() {
        let t = main_project("list");
        assert_eq!(all(&t.0).projects, [Entry { name: MAIN.into(), path: String::new() }]);
        assert_eq!(last(&t.0), None);
        let e = create(&t.0, "One", false).unwrap();
        assert!(create(&t.0, "one", false).is_err() && create(&t.0, "  ", false).is_err());
        remember(&t.0, &e.path).unwrap();
        assert_eq!(last(&t.0), Some(folder(&t.0, &e)));
        let p = folder(&t.0, &e);
        rename(&p, &e.path, "Two").unwrap();
        assert!(rename(&p, &e.path, MAIN).is_err());
        rename(&p, "", "Base").unwrap();
        assert_eq!(all(&p).projects.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Base", "Two"]);
        remember(&p, "").unwrap();
        assert_eq!(last(&t.0), None);
        // an overlay made by hand: shown with the name of its mod, and kept once it is remembered
        for d in ["tools", "viewer_rs", "mod"] {
            std::fs::create_dir_all(t.0.join("build/own").join(d)).unwrap();
        }
        put(&t.0, "build/own/mod/mod.json", r#"{"name":"By hand"}"#);
        let own = t.0.join("build/own");
        assert_eq!(all(&own).name_of("build/own"), Some("By hand"));
        remember(&own, "build/own").unwrap();
        assert_eq!(last(&t.0), Some(own));
    }

    /// How long it takes with real data: `DQXI_ROOT=... cargo test -- --ignored --nocapture time_of_a_new_project`.
    #[test]
    #[ignore]
    fn time_of_a_new_project() {
        let root = PathBuf::from(std::env::var("DQXI_ROOT").unwrap());
        let t = std::time::Instant::now();
        let copy = std::env::var_os("DQXI_COPY").is_some();
        let e = create(&root, &format!("Timing {}", std::process::id()), copy).unwrap();
        println!("made in {:?}: {}", t.elapsed(), folder(&root, &e).shown());
        if copy {
            return;
        }
        let t = std::time::Instant::now();
        remove(&folder(&root, &e)).unwrap();
        println!("removed in {:?}", t.elapsed());
    }
}
