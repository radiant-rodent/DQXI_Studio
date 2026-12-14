//! Model library index (`game_models/by_category/<Category>/<Model>/<Model>.obj`).

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use rayon::prelude::*;

use super::rel_string;
use crate::utils::Dirs;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Model {
    pub name: String,
    pub display_name: Option<String>,
    pub category: String,
    pub obj: PathBuf,
    pub rel_dir: String,
    pub size: u64,
    pub has_mtl: bool,
    pub has_gltf: bool,
    pub has_bin: bool,
}

impl Model {
    pub fn sidecars(&self) -> String {
        let mut parts = Vec::new();
        if self.has_mtl {
            parts.push("mtl");
        }
        if self.has_gltf {
            parts.push("gltf");
        }
        if self.has_bin {
            parts.push("bin");
        }
        if parts.is_empty() {
            "-".into()
        } else {
            parts.join(", ")
        }
    }
}

#[derive(Clone, Default)]
pub struct ModelIndex {
    pub items: Vec<Model>,
    pub ready: bool,
    pub total_bytes: u64,
    categories: Vec<(String, usize)>,
    by_name: HashMap<String, usize>,
}

impl ModelIndex {
    pub fn ensure(&mut self, dirs: &Dirs) {
        if self.ready {
            return;
        }
        let mut items = Vec::new();
        let names: HashMap<String, String> = std::fs::read_to_string(dirs.models.join("model_names.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        // Parallel walk checking sibling sidecars (.mtl/.gltf/.bin) right inside each
        // directory's `read_dir` — skips ~35k texture PNGs without allocating paths and
        // reads .obj file size from `WIN32_FIND_DATAW` (zero extra stat syscalls).
        struct RawObj {
            obj: PathBuf,
            size: u64,
            has_mtl: bool,
            has_gltf: bool,
            has_bin: bool,
        }
        fn walk_objs(dir: &Path) -> Vec<RawObj> {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return Vec::new();
            };
            let mut subdirs = Vec::new();
            let mut objs: Vec<(PathBuf, OsString, u64)> = Vec::new();
            let mut mtls: HashSet<OsString> = HashSet::new();
            let mut gltfs: HashSet<OsString> = HashSet::new();
            let mut bins: HashSet<OsString> = HashSet::new();
            for entry in entries.flatten() {
                let Ok(ft) = entry.file_type() else { continue };
                let is_symlink = ft.is_symlink();
                if ft.is_dir() || (is_symlink && entry.path().is_dir()) {
                    subdirs.push(entry.path());
                } else if ft.is_file() || (is_symlink && entry.path().is_file()) {
                    let name = entry.file_name();
                    let p = Path::new(&name);
                    let Some(ext) = p.extension().and_then(|e| e.to_str()) else { continue };
                    if ext.eq_ignore_ascii_case("obj") {
                        let stem = p.file_stem().unwrap_or_default().to_os_string();
                        let path = entry.path();
                        let size = if is_symlink {
                            super::file_size(&path)
                        } else {
                            entry.metadata().map(|m| m.len()).unwrap_or(0)
                        };
                        objs.push((path, stem, size));
                    } else if ext.eq_ignore_ascii_case("mtl") {
                        mtls.insert(p.file_stem().unwrap_or_default().to_os_string());
                    } else if ext.eq_ignore_ascii_case("gltf") {
                        gltfs.insert(p.file_stem().unwrap_or_default().to_os_string());
                    } else if ext.eq_ignore_ascii_case("bin") {
                        bins.insert(p.file_stem().unwrap_or_default().to_os_string());
                    }
                }
            }
            let mut out: Vec<RawObj> = objs
                .into_iter()
                .map(|(obj, stem, size)| RawObj {
                    has_mtl: mtls.contains(&stem),
                    has_gltf: gltfs.contains(&stem),
                    has_bin: bins.contains(&stem),
                    obj,
                    size,
                })
                .collect();
            if subdirs.len() == 1 {
                out.extend(walk_objs(&subdirs[0]));
            } else if !subdirs.is_empty() {
                let nested: Vec<Vec<RawObj>> = subdirs.par_iter().map(|s| walk_objs(s)).collect();
                for chunk in nested {
                    out.extend(chunk);
                }
            }
            out
        }

        let raw_objs = if dirs.models.is_dir() {
            walk_objs(&dirs.models)
        } else {
            Vec::new()
        };
        for raw in raw_objs {
            let obj = raw.obj;
            let rel = obj.strip_prefix(&dirs.models).unwrap_or(&obj);
            let parts: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            let (name, category) = if parts.first().map(|p| p == "by_category").unwrap_or(false) {
                if parts.len() >= 3 {
                    (parts[parts.len() - 2].clone(), parts[parts.len() - 3].clone())
                } else {
                    (
                        obj.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                        parts.get(1).cloned().unwrap_or_default(),
                    )
                }
            } else if parts.len() >= 3 {
                // game_assets/models/packs/3d/<bg|model>/<asset>/<asset>/<asset>.obj
                let stem = obj.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let folder = parts.get(2).map(String::as_str).unwrap_or("");
                let category = category_of(&stem, folder);
                (stem, category)
            } else if parts.len() == 2 {
                (
                    obj.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                    parts[0].clone(),
                )
            } else {
                (
                    obj.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                    String::new(),
                )
            };
            let dir = obj.parent().map(|p| p.to_path_buf()).unwrap_or_default();
            let display_name = names.get(&name.to_lowercase()).cloned();
            items.push(Model {
                name,
                display_name,
                category,
                rel_dir: rel_string(&dir, &dirs.models),
                size: raw.size,
                has_mtl: raw.has_mtl,
                has_gltf: raw.has_gltf,
                has_bin: raw.has_bin,
                obj,
            });
        }
        items.sort_by_cached_key(|m| (m.category.to_lowercase(), m.name.to_lowercase(), m.obj.clone()));
        *self = Self::from_items(items);
    }

    pub fn from_items(items: Vec<Model>) -> Self {
        let total_bytes = items.iter().map(|m| m.size).sum();
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut by_name: HashMap<String, usize> = HashMap::with_capacity(items.len());
        for (i, m) in items.iter().enumerate() {
            *counts.entry(m.category.clone()).or_insert(0) += 1;
            by_name.entry(m.name.to_lowercase()).or_insert(i);
        }
        let mut categories: Vec<(String, usize)> = counts.into_iter().collect();
        categories.sort_by_cached_key(|(name, _)| name.to_lowercase());
        Self {
            items,
            ready: true,
            total_bytes,
            categories,
            by_name,
        }
    }

    pub fn categories(&self) -> &[(String, usize)] {
        &self.categories
    }

    pub fn get(&self, name: &str) -> Option<&Model> {
        self.by_name.get(&name.to_lowercase()).map(|i| &self.items[*i])
    }

    pub fn search(&self, query: &str, category: Option<&str>) -> Vec<usize> {
        let q = query.trim().to_lowercase();
        self.items
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                category.map(|c| m.category == c).unwrap_or(true)
                    && (q.is_empty()
                        || m.name.to_lowercase().contains(&q)
                        || m.display_name
                            .as_deref()
                            .map(|n| n.to_lowercase().contains(&q))
                            .unwrap_or(false)
                        || m.category.to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect()
    }
}

/// Library category from the game's file naming: maps live under `bg/`, models
/// are named by kind (cha = character, m = monster, w = weapon, ...).
pub fn category_of(stem: &str, folder: &str) -> String {
    if folder == "bg" {
        return "Maps".into();
    }
    let s = stem.to_ascii_lowercase();
    let digit_after = |prefix: &str| s.strip_prefix(prefix).and_then(|r| r.chars().next()).is_some_and(|c| c.is_ascii_digit());
    let category = if digit_after("cha") {
        "Characters"
    } else if digit_after("ccg") || digit_after("fcg") {
        "Cutscene models"
    } else if digit_after("ani") {
        "Animals"
    } else if digit_after("m") {
        "Monsters"
    } else if digit_after("w") {
        "Weapons"
    } else if digit_after("g") {
        "Props"
    } else if digit_after("r") {
        "Mounts"
    } else {
        "Other"
    };
    category.into()
}
