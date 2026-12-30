//! Machine-local locations, same lookup order as `tools/local_paths.py`.

use std::path::{Path, PathBuf};

/// A path as people should see it: one kind of slash, the one of the system. `join("mod/romfs")` keeps the `/` it was
/// given, so `Path::display` shows both kinds in one line.
pub trait Shown {
    fn shown(&self) -> String;
}

impl Shown for Path {
    fn shown(&self) -> String {
        let s = self.to_string_lossy();
        if cfg!(windows) { s.replace('/', "\\") } else { s.into_owned() }
    }
}

fn config(root: &Path) -> serde_json::Map<String, serde_json::Value> {
    std::fs::read_to_string(root.join("local_paths.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn cfg_path(root: &Path, key: &str) -> Option<PathBuf> {
    config(root).get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(PathBuf::from)
}

pub fn is_toolkit(p: &Path) -> bool {
    p.join("dq11tool").join("ctr").join("formats.py").is_file()
}

/// The project and the one it lies in, if any (`build/mc/editor_root`): that one's game file, toolkit and emulator are
/// used when the project has none of its own.
fn homes(root: &Path) -> Vec<PathBuf> {
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let outer = root.parent().and_then(find_root);
    std::iter::once(root).chain(outer).collect()
}

/// Remembers the game file in the project's `local_paths.json`; the other entries stay.
pub fn set_rom(root: &Path, rom: &Path) -> Result<(), String> {
    set_local(root, "rom", &rom.to_string_lossy())
}

pub fn set_local(root: &Path, key: &str, value: &str) -> Result<(), String> {
    let mut data = config(root);
    data.insert(key.into(), value.into());
    let text = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())? + "\n";
    crate::extract::write_text(&root.join("local_paths.json"), &text).map_err(|e| e.to_string())
}

/// `third_party/emutest`: the emulator with its saves and runs.
pub fn emutest(root: &Path) -> PathBuf {
    if let Some(p) = std::env::var_os("DQ11_EMUTEST") {
        return PathBuf::from(p);
    }
    let all: Vec<PathBuf> = homes(root).iter().map(|h| h.join("third_party").join("emutest")).collect();
    all.iter().find(|p| p.join("azahar").join("azahar.exe").is_file()).unwrap_or(&all[0]).clone()
}

/// The translation toolkit checkout (may not exist).
pub fn translate(root: &Path) -> PathBuf {
    let mut c = Vec::new();
    if let Ok(p) = std::env::var("DQXI_TRANSLATE_ROOT") {
        c.push(PathBuf::from(p));
    }
    for home in homes(root) {
        c.extend(cfg_path(&home, "translate_root"));
        c.push(home.join("third_party").join("dq-xi-3ds-translation-tool"));
        c.extend(home.parent().map(|p| p.join("3DS_Translate")));
    }
    c.iter().find(|p| is_toolkit(p)).cloned().unwrap_or_else(|| c[0].clone())
}

/// The retail cartridge dump (may not exist).
pub fn rom(root: &Path) -> PathBuf {
    let mut c = Vec::new();
    if let Ok(p) = std::env::var("DQXI_ROM") {
        c.push(PathBuf::from(p));
    }
    for home in homes(root) {
        c.extend(cfg_path(&home, "rom"));
        c.push(home.join("original").join("DQXI.3ds"));
    }
    c.push(translate(root).join("DQXI.3ds"));
    c.iter().find(|p| p.is_file()).cloned().unwrap_or_else(|| c[0].clone())
}

/// The game file chosen in the setup, whether it is still there or not.
pub fn chosen_rom(root: &Path) -> Option<PathBuf> {
    homes(root).iter().find_map(|h| cfg_path(h, "rom"))
}

/// The image the emulator boots: `build/DQXI.3ds` when the project build made one, else the retail dump found
/// by `rom` (local_paths.json, original/, the translation toolkit), like the Python harness's `local_paths.rom()`.
pub fn boot_rom(root: &Path) -> PathBuf {
    let built = root.join("build").join("DQXI.3ds");
    if built.is_file() { built } else { rom(root) }
}

/// The repository root: the folder holding tools/ and viewer_rs/, searched upwards from `start`.
pub fn find_root(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|p| p.join("tools").is_dir() && (p.join("viewer_rs").is_dir() || p.join("dqxi_studio.json").is_file()))
        .map(Path::to_path_buf)
}

/// Repository root for a command-line run: `--root`, else from the working directory, else from
/// the executable's location.
pub fn project_root(explicit: Option<&str>) -> PathBuf {
    if let Some(r) = explicit {
        return PathBuf::from(r);
    }
    if let Ok(p) = std::env::var("DQXI_PROJECT_ROOT") {
        return PathBuf::from(p);
    }
    std::env::current_dir()
        .ok()
        .and_then(|d| find_root(&d))
        .or_else(|| std::env::current_exe().ok().and_then(|e| find_root(&e)))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Python's `safe_rel`: an archive path as relative parts that cannot escape the output root.
/// Windows pathlib splits on both separators.
pub fn safe_parts(path: &str) -> Vec<String> {
    let parts: Vec<String> = path
        .trim_start_matches('/')
        .split(['/', '\\'])
        .filter(|p| !p.is_empty() && *p != "." && *p != "..")
        .map(String::from)
        .collect();
    if parts.is_empty() { vec!["unnamed".into()] } else { parts }
}

pub fn join_parts(base: &Path, parts: &[String]) -> PathBuf {
    let mut p = base.to_path_buf();
    for part in parts {
        p.push(part);
    }
    p
}

/// `str(path.relative_to(root))` as Python prints it on this platform.
pub fn rel_str(path: &Path, root: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(p: PathBuf) -> PathBuf {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"x").unwrap();
        p
    }

    /// A project inside another one (`build/mc/editor_root`) uses the game file and the emulator of the outer one.
    #[test]
    fn a_project_inside_another_shares_its_game_file_and_emulator() {
        if ["DQXI_ROM", "DQXI_TRANSLATE_ROOT", "DQ11_EMUTEST"].iter().any(|k| std::env::var_os(k).is_some()) {
            return;
        }
        let base = std::env::temp_dir().join(format!("dqxi_nested_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let outer = base.join("project");
        let inner = outer.join("build/mc/editor_root");
        for d in ["tools", "viewer_rs"] {
            std::fs::create_dir_all(outer.join(d)).unwrap();
            std::fs::create_dir_all(inner.join(d)).unwrap();
        }
        // next to the outer project
        put(base.join("3DS_Translate/dq11tool/ctr/formats.py"));
        let beside = put(base.join("3DS_Translate/DQXI.3ds"));
        let exe = put(outer.join("third_party/emutest/azahar/azahar.exe"));
        std::fs::create_dir_all(inner.join("third_party/emutest/saves")).unwrap();
        assert_eq!(boot_rom(&outer), beside);
        assert_eq!(boot_rom(&inner), beside);
        assert_eq!(crate::emu::Paths::new(&inner).exe, exe);
        // chosen in the outer project's setup
        let chosen = put(base.join("dumps/game.3ds"));
        set_rom(&outer, &chosen).unwrap();
        assert_eq!(boot_rom(&inner), chosen);
        // its own come first
        let own = put(base.join("dumps/own.3ds"));
        set_rom(&inner, &own).unwrap();
        let own_exe = put(inner.join("third_party/emutest/azahar/azahar.exe"));
        assert_eq!((boot_rom(&inner), boot_rom(&outer)), (own.clone(), chosen));
        assert_eq!(crate::emu::Paths::new(&inner).exe, own_exe);
        // a file that is gone does not hide one that is there
        std::fs::remove_file(&own).unwrap();
        assert!(boot_rom(&inner).is_file());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
