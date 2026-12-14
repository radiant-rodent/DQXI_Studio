//! Machine-local locations, same lookup order as `tools/local_paths.py`.

use std::path::{Path, PathBuf};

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

/// The translation toolkit checkout (may not exist).
pub fn translate(root: &Path) -> PathBuf {
    let mut c = Vec::new();
    if let Ok(p) = std::env::var("DQXI_TRANSLATE_ROOT") {
        c.push(PathBuf::from(p));
    }
    if let Some(p) = cfg_path(root, "translate_root") {
        c.push(p);
    }
    c.push(root.join("third_party").join("dq-xi-3ds-translation-tool"));
    if let Some(parent) = root.parent() {
        c.push(parent.join("3DS_Translate"));
    }
    c.iter().find(|p| is_toolkit(p)).cloned().unwrap_or_else(|| c[0].clone())
}

/// The retail cartridge dump (may not exist).
pub fn rom(root: &Path) -> PathBuf {
    let mut c = Vec::new();
    if let Ok(p) = std::env::var("DQXI_ROM") {
        c.push(PathBuf::from(p));
    }
    if let Some(p) = cfg_path(root, "rom") {
        c.push(p);
    }
    c.push(root.join("original").join("DQXI.3ds"));
    c.push(translate(root).join("DQXI.3ds"));
    c.iter().find(|p| p.is_file()).cloned().unwrap_or_else(|| c[0].clone())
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
        .find(|p| p.join("tools").is_dir() && p.join("viewer_rs").is_dir())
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
