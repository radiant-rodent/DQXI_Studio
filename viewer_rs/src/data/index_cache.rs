//! Persistent disk cache for the six startup asset indexes.
//!
//! Walking ~70,000 files and reading ~18,000 `.meta.json` / `.wav` headers on a cold
//! Windows NTFS cache takes several seconds even in parallel. Caching the built index
//! items in a single file (`build/viewer_index_cache.json`) turns subsequent startups
//! into one sequential read (~50-100 ms), while automatically invalidating whenever
//! the active game version, conversion run, catalog JSONs, or top-level asset
//! directories change.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use super::audio::{Archive, Stream};
use super::layouts::Layout;
use super::models::Model;
use super::scripts::Script;
use super::tables::Table;
use super::textures::Texture;
use crate::utils::Dirs;

const CACHE_VERSION: u32 = 2;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Stamp {
    path: String,
    mtime_secs: u64,
    mtime_nanos: u32,
    len: u64,
}

#[derive(Serialize, Deserialize)]
pub struct CachedIndexes {
    version: u32,
    root: String,
    stamps: Vec<Stamp>,
    pub textures: Vec<Texture>,
    pub models: Vec<Model>,
    pub layouts: Vec<Layout>,
    pub scripts: Vec<Script>,
    pub tables: Vec<Table>,
    pub audio_streams: Vec<Stream>,
    pub audio_archives: Vec<Archive>,
}

pub fn cache_path(dirs: &Dirs) -> PathBuf {
    dirs.build.join("viewer_index_cache.json")
}

/// Removes the cached index file so the next boot performs a fresh disk scan.
pub fn invalidate(dirs: &Dirs) {
    let _ = std::fs::remove_file(cache_path(dirs));
}

fn stamp_of(root: &Path, path: &Path) -> Stamp {
    let rel = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    match std::fs::metadata(path) {
        Ok(m) => {
            let dur = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .unwrap_or_default();
            Stamp {
                path: rel,
                mtime_secs: dur.as_secs(),
                mtime_nanos: dur.subsec_nanos(),
                len: if m.is_file() { m.len() } else { 0 },
            }
        }
        Err(_) => Stamp {
            path: rel,
            mtime_secs: 0,
            mtime_nanos: 0,
            len: 0,
        },
    }
}

fn collect_stamps(dirs: &Dirs) -> Vec<Stamp> {
    let assets = dirs.root.join("game_assets");
    let watched = [
        dirs.root.join("versions/active.json"),
        dirs.root.join("tools/table_schemas.json"),
        assets.join("conversion_run.json"),
        assets.join("textures_summary.json"),
        assets.join("models_summary.json"),
        assets.join("layouts_summary.json"),
        assets.join("scripts_summary.json"),
        assets.join("tables_summary.json"),
        assets.join("audio_summary.json"),
        dirs.layouts.join("layout_catalog.json"),
        dirs.scripts.join("script_index.json"),
        dirs.tables.join("table_titles.json"),
        dirs.models.join("model_names.json"),
        dirs.textures.clone(),
        dirs.models.clone(),
        dirs.layouts.clone(),
        dirs.scripts.clone(),
        dirs.tables.clone(),
        dirs.audio.clone(),
        dirs.audio.join("streams"),
        dirs.audio.join("archives"),
    ];
    watched.iter().map(|p| stamp_of(&dirs.root, p)).collect()
}

/// Loads the cached asset indexes if the cache file exists and every watched stamp matches.
pub fn load(dirs: &Dirs) -> Option<CachedIndexes> {
    let path = cache_path(dirs);
    let bytes = std::fs::read(&path).ok()?;
    let cached: CachedIndexes = serde_json::from_slice(&bytes).ok()?;
    if cached.version != CACHE_VERSION {
        return None;
    }
    if cached.root != dirs.root.to_string_lossy() {
        return None;
    }
    if cached.stamps != collect_stamps(dirs) {
        return None;
    }
    Some(cached)
}

/// Atomically writes the cached asset indexes to `build/viewer_index_cache.json`.
pub fn save(
    dirs: &Dirs,
    textures: Vec<Texture>,
    models: Vec<Model>,
    layouts: Vec<Layout>,
    scripts: Vec<Script>,
    tables: Vec<Table>,
    audio_streams: Vec<Stream>,
    audio_archives: Vec<Archive>,
) {
    let path = cache_path(dirs);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let payload = CachedIndexes {
        version: CACHE_VERSION,
        root: dirs.root.to_string_lossy().into_owned(),
        stamps: collect_stamps(dirs),
        textures,
        models,
        layouts,
        scripts,
        tables,
        audio_streams,
        audio_archives,
    };
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, &bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}
