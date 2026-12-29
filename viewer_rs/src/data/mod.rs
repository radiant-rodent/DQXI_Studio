//! Read-only data layer, mirroring the Python viewer's indexes.

pub mod reload_cell;
pub mod areas;
pub mod audio;
pub mod code;
pub mod code_usages;
pub mod collision;
pub mod dialogues;
#[allow(dead_code)]
pub mod files;
pub mod new_ids;
pub mod game_font;
pub mod index_cache;
pub mod layout_anim;
pub mod layout_edit;
pub mod layout_scene;
pub mod layouts;
pub mod models;
pub mod rig;
pub mod scene_anim;
pub mod script_types;
pub mod scripts;
pub mod symbols;
pub mod table_save;
pub mod tables;
pub mod textures;
pub mod versions;
pub mod walk;

use std::path::{Path, PathBuf};
use rayon::prelude::*;

/// Parallel directory walker returning `(path, byte_size)` for files matching `exts`.
/// Uses `DirEntry::file_type()` and `DirEntry::metadata()` directly (zero extra `stat()`
/// syscalls on Windows, since `WIN32_FIND_DATAW` already carries attributes and file size).
/// Unsorted — callers that need deterministic order sort their own output.
pub fn walk_ext_sized(dir: &Path, exts: &[&str]) -> Vec<(PathBuf, u64)> {
    fn visit(dir: &Path, exts: &[&str]) -> Vec<(PathBuf, u64)> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut subdirs = Vec::new();
        let mut files = Vec::new();
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            let is_symlink = ft.is_symlink();
            let is_dir = ft.is_dir() || (is_symlink && entry.path().is_dir());
            if is_dir {
                subdirs.push(entry.path());
            } else if ft.is_file() || (is_symlink && entry.path().is_file()) {
                let name = entry.file_name();
                let matched = Path::new(&name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| exts.iter().any(|e| e.eq_ignore_ascii_case(ext)));
                if matched {
                    let size = if is_symlink {
                        file_size(&entry.path())
                    } else {
                        entry.metadata().map(|m| m.len()).unwrap_or(0)
                    };
                    files.push((entry.path(), size));
                }
            }
        }
        if subdirs.len() == 1 {
            files.extend(visit(&subdirs[0], exts));
        } else if !subdirs.is_empty() {
            let nested: Vec<Vec<(PathBuf, u64)>> = subdirs
                .par_iter()
                .map(|sub| visit(sub, exts))
                .collect();
            for chunk in nested {
                files.extend(chunk);
            }
        }
        files
    }
    if !dir.is_dir() {
        return Vec::new();
    }
    visit(dir, exts)
}

#[cfg(test)]
pub fn walk_ext(dir: &Path, exts: &[&str]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = walk_ext_sized(dir, exts).into_iter().map(|(p, _)| p).collect();
    out.par_sort_unstable();
    out
}

pub fn walk_all(dir: &Path) -> Vec<PathBuf> {
    fn visit(dir: &Path) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut subdirs = Vec::new();
        let mut files = Vec::new();
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            let is_symlink = ft.is_symlink();
            if ft.is_dir() || (is_symlink && entry.path().is_dir()) {
                subdirs.push(entry.path());
            } else if ft.is_file() || (is_symlink && entry.path().is_file()) {
                files.push(entry.path());
            }
        }
        if subdirs.len() == 1 {
            files.extend(visit(&subdirs[0]));
        } else if !subdirs.is_empty() {
            let nested: Vec<Vec<PathBuf>> = subdirs.par_iter().map(|sub| visit(sub)).collect();
            for chunk in nested {
                files.extend(chunk);
            }
        }
        files
    }
    if !dir.is_dir() {
        return Vec::new();
    }
    let mut out = visit(dir);
    out.par_sort_unstable();
    out
}

pub fn walk_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() || (ft.is_symlink() && entry.path().is_dir()) {
                out.push(entry.path());
            }
        }
    }
    out.sort();
    out
}

pub fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

pub fn load_json(path: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn rel_string(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}
