//! BCH files without a mesh that hold pictures: item icons, location banners, tutorial and story art, the 2D
//! mode's sprites, tile sheets, monsters and effects. `convert` only writes the BCH files that have a model.
//!
//! Each picture becomes `game_assets/textures/<group>/<file>.png` (`<group>/<file>/<texture>.png` when the file
//! holds several), with its size and source in a `.meta.json` beside it.

use crate::paths::Shown;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Whether this project was built by a version whose setup had no picture step.
pub fn missing(root: &Path) -> bool {
    root.join("game_data/romfs/ui/item").is_dir() && !root.join("game_assets/textures/ui/item").is_dir()
}

/// The folder below `game_assets/textures` for a BCH, `rel` being its path below `game_data`.
fn folder(rel: &str) -> String {
    let tail: Vec<&str> = rel.split('/').skip(1).collect();
    let at = |i: usize| tail.get(i).copied().unwrap_or("");
    match (at(0), at(1)) {
        ("ui", dir) => return format!("ui/{}", if tail.len() > 2 { dir } else { "ui_bch" }),
        ("2d", "model") => "2d_sprites",
        ("2d", "bg") => "2d_tilesets",
        ("2d", "battle2") if tail.len() > 2 => match at(2) {
            "enemy" => "2d_battle_enemies",
            "background" | "bg" => "2d_battle_backgrounds",
            "parts_effect" => "2d_battle_effects",
            "enemy_anim" => "2d_battle_enemy_anims",
            _ => "2d_battle_common",
        },
        ("2d", "weather") => "2d_weather",
        ("effect2d", _) => "2d_effects",
        (d, _) if d.starts_with("2dcmn") => "2d_common",
        _ => "misc_bch",
    }
    .into()
}

/// Writes the pictures of one BCH below `assets` (a `game_assets` folder); returns how many there were.
pub fn export(bytes: &[u8], rel: &str, assets: &Path) -> Result<usize, String> {
    let pictures = crate::bch::BchParser::new(bytes, None)?.extract_textures()?;
    let base = assets.join("textures").join(folder(rel));
    let stem = Path::new(rel).file_stem().unwrap_or_default().to_string_lossy().into_owned();
    for (name, img) in &pictures {
        let (dir, file) = if pictures.len() == 1 { (base.clone(), &stem) } else { (base.join(&stem), name) };
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        crate::png_out::write_rgba(&dir.join(format!("{file}.png")), img.w as u32, img.h as u32, &img.rgba, &[])?;
        let meta = json!({"width": img.w, "height": img.h, "format_name": "BCH texture", "texture": name, "source": rel});
        std::fs::write(dir.join(format!("{file}.meta.json")), meta.to_string()).map_err(|e| e.to_string())?;
    }
    Ok(pictures.len())
}

/// The BCH files `convert` wrote as models, lower case, relative to `game_data`.
fn models(root: &Path) -> Result<HashSet<String>, String> {
    let p = root.join("game_assets/models_manifest.jsonl");
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.shown()))?;
    Ok(text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok()?["source"].as_str().map(|s| s.replace('\\', "/").to_lowercase()))
        .collect())
}

/// `dqxi pictures`: every picture of the original game, then the ones each imported version changed.
pub fn export_all(root: &Path, log: &(dyn Fn(String) + Sync)) -> Result<(), String> {
    let data = root.join("game_data");
    let assets = root.join("game_assets");
    let models = models(root)?;
    let original = crate::game_version::load_manifest(root, crate::game_version::ORIGINAL)?;
    let srcs: Vec<String> = ["romfs", "arcs", "packs"]
        .iter()
        .flat_map(|d| crate::convert::rglob(&data.join(d), "bch"))
        .map(|p| p.strip_prefix(&data).unwrap_or(&p).to_string_lossy().replace('\\', "/"))
        .filter(|rel| !models.contains(&rel.to_lowercase()))
        .collect();
    let results: Vec<Result<usize, String>> = srcs
        .par_iter()
        .map(|rel| {
            // game_data holds the active version; the original of a file that version changed is in the store
            let src = match original["files"].get(format!("game_data/{rel}")) {
                Some(Value::String(digest)) => crate::game_version::blob_path(root, digest),
                Some(_) => return Ok(0),
                None => data.join(rel),
            };
            std::fs::read(src).map_err(|e| e.to_string()).and_then(|b| export(&b, rel, &assets)).map_err(|e| format!("{rel}: {e}"))
        })
        .collect();
    let written: usize = results.iter().flatten().sum();
    for e in results.iter().filter_map(|r| r.as_ref().err()).take(20) {
        log(format!("  skipped {e}"));
    }
    log(format!("wrote {written} pictures"));
    if written == 0 {
        return Err("no pictures were found in the game data".into());
    }
    let n = crate::game_version::add_pictures(root, &|rel| models.contains(&rel.to_lowercase()))?;
    if n > 0 {
        log(format!("wrote {n} pictures of the imported translations"));
    }
    Ok(())
}

/// Exports the pictures of `files` (path below `game_data`, stored bytes) into the empty folder `tmp`.
pub(crate) fn export_changed(files: &[(String, PathBuf)], tmp: &Path) {
    files.par_iter().for_each(|(rel, blob)| {
        if let Ok(b) = std::fs::read(blob) {
            let _ = export(&b, rel, tmp);
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn pictures_go_to_the_folders_the_editor_reads() {
        for (rel, want) in [
            ("romfs/ui/item/Armor_0100.bch", "ui/item"),
            ("packs/ui/loose.bch", "ui/ui_bch"),
            ("packs/2d/model/a0001a/a0001a.bch", "2d_sprites"),
            ("packs/2d/battle2/enemy/x/x.bch", "2d_battle_enemies"),
            ("packs/2dcmn/a.bch", "2d_common"),
            ("packs/syscmn/a.bch", "misc_bch"),
        ] {
            assert_eq!(super::folder(rel), want, "{rel}");
        }
    }
}
