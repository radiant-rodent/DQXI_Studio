//! Preview pictures for the Level card's gallery, made on demand from the game files on this PC (mod/ first, so
//! custom maps and replaced pictures show as they are in the mod). Port of `tools/preview_cache.py`:
//!
//! ```text
//!     preview_cache list [--mod mod]                       what the gallery can show (JSON)
//!     preview_cache make [--mod mod] [--only bg2d|map3d|map2d] [--force]
//!                                                          decode missing / outdated pictures into
//!                                                          <out>/{bg2d,map3d,map2d}/ (one JSON line per file)
//!     preview_cache music <BGM_T03> [--mod mod]            decode one music track into <out>/music/<name>.wav
//! ```
//!
//! `--out` is the previews folder (default build/previews). 2D backdrops are the largest texture of
//! `2d/battle2/background/<stem>_<time><letter>.bch` (daytime first), cut out of its padded texture; maps are
//! the level picture of `ui/map/<level>_{3d,2d}.pack` (level_map_image get), scaled to fit 256 px. 3D battle
//! places are rendered by the editor itself. A picture is remade when its source file is newer than it.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::tools::ToolOut;

/// The file as the game would load it: mod/romfs first, then the retail romfs.
fn src(root: &Path, m: &Path, rel: &str) -> Option<PathBuf> {
    [m.join("romfs"), root.join("game_data").join("romfs")].into_iter().map(|b| b.join(rel)).find(|p| p.is_file())
}

fn fresh(dst: &Path, src: &Path) -> bool {
    let mtime = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).ok();
    matches!((mtime(dst), mtime(src)), (Some(d), Some(s)) if d >= s)
}

fn bg2d_source(root: &Path, m: &Path, name: &str) -> Option<PathBuf> {
    let (stem, letter) = name.rsplit_once('_').unwrap_or(("", name));
    "2143".chars().find_map(|t| src(root, m, &format!("2d/battle2/background/{stem}_{t}{letter}.bch")))
}

fn map_levels(root: &Path, m: &Path, mode: &str) -> Vec<String> {
    let suffix = format!("_{mode}.pack");
    let mut names = std::collections::BTreeSet::new();
    for base in [root.join("game_data").join("romfs"), m.join("romfs")] {
        for e in fs::read_dir(base.join("ui").join("map")).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.len() > suffix.len() && n.to_lowercase().ends_with(&suffix) && e.path().is_file() {
                names.insert(n[..n.len() - suffix.len()].to_string());
            }
        }
    }
    names.into_iter().filter(|n| !n.starts_with("world_map")).collect()
}

fn level_music(root: &Path, m: &Path, cmd: &str) -> Result<Value, String> {
    let args = [cmd.to_string(), "--mod".into(), m.display().to_string()];
    let text = crate::level_tools::cmd_level_music(root, &args).map_err(|e| format!("level_music {cmd}: {e:?}"))?;
    serde_json::from_str(&text).map_err(|e| format!("level_music {cmd}: {e}"))
}

fn listing(root: &Path, m: &Path, out: &Path) -> Result<Value, String> {
    let truthy = |v: &Value| !matches!(v, Value::Null | Value::Bool(false)) && v.as_i64() != Some(0) && v.as_str() != Some("");
    let mut bg3d = vec![];
    for s in level_music(root, m, "stages")?.as_array().into_iter().flatten() {
        if s.get("level").is_some_and(truthy) {
            bg3d.push(json!({"id": s["id"], "level": s["level"], "place": s.get("place"), "bg2d": s.get("bg2d")}));
        }
    }
    let mut bg2d = vec![];
    for b in level_music(root, m, "bg2d-list")?.as_array().into_iter().flatten() {
        let name = b.get("name").and_then(Value::as_str).unwrap_or("");
        if b.get("id").is_some_and(truthy) && bg2d_source(root, m, name).is_some() {
            bg2d.push(json!({"id": b["id"], "name": name, "place": b.get("place")}));
        }
    }
    Ok(json!({
        "out": out.display().to_string(),
        "bg3d": bg3d,
        "bg2d": bg2d,
        "map3d": map_levels(root, m, "3d"),
        "map2d": map_levels(root, m, "2d"),
    }))
}

fn save_rgba(path: &Path, w: usize, h: usize, rgba: &[u8]) -> Result<(), String> {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    crate::png_out::write_rgba(path, w as u32, h as u32, rgba, &[])
}

/// The backdrop picture: the largest texture, without the padding around it and its 2 px white frame.
fn make_bg2d(root: &Path, m: &Path, out: &Path, name: &str, force: bool) -> Option<PathBuf> {
    let source = bg2d_source(root, m, name)?;
    let dst = out.join("bg2d").join(format!("{name}.png"));
    if !force && fresh(&dst, &source) {
        return Some(dst);
    }
    let data = fs::read(&source).ok()?;
    let textures = crate::bch::BchParser::new(&data, None).ok()?.extract_textures().ok()?;
    // `max()` keeps the first of equal sizes
    let mut best: Option<&crate::bch::Image> = None;
    for (_, img) in &textures {
        if best.is_none_or(|b| img.w * img.h > b.w * b.h) {
            best = Some(img);
        }
    }
    let im = best?;
    let (w, h) = (im.w, im.h);
    let px = |x: usize, y: usize| &im.rgba[(y * w + x) * 4..(y * w + x) * 4 + 4];
    let pad = px(w - 1, h - 1).to_vec();
    // ImageChops.difference -> convert("L") (ITU-R 601-2 luma of the RGB difference) -> > 8 -> getbbox
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for y in 0..h {
        for x in 0..w {
            let p = px(x, y);
            let d = |c: usize| (p[c] as i32 - pad[c] as i32).unsigned_abs();
            let l = (d(0) * 19595 + d(1) * 38470 + d(2) * 7471 + 0x8000) >> 16;
            if l > 8 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    let (cx0, cy0, cx1, cy1) = if x0 != usize::MAX && x1 - x0 > 8 && y1 - y0 > 8 { (x0 + 2, y0 + 2, x1 - 2, y1 - 2) } else { (0, 0, w, h) };
    let mut cropped = Vec::with_capacity((cx1 - cx0) * (cy1 - cy0) * 4);
    for y in cy0..cy1 {
        cropped.extend_from_slice(&im.rgba[(y * w + cx0) * 4..(y * w + cx1) * 4]);
    }
    save_rgba(&dst, cx1 - cx0, cy1 - cy0, &cropped).ok()?;
    Some(dst)
}

fn read_png_rgba(path: &Path) -> Option<(usize, usize, Vec<u8>)> {
    let mut dec = png::Decoder::new(std::io::BufReader::new(fs::File::open(path).ok()?));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width as usize, info.height as usize);
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..w * h * 4].to_vec(),
        png::ColorType::Rgb => buf[..w * h * 3].chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf[..w * h * 2].chunks_exact(2).flat_map(|c| [c[0], c[0], c[0], c[1]]).collect(),
        png::ColorType::Grayscale => buf[..w * h].iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    Some((w, h, rgba))
}

/// The level's bottom-screen map picture, scaled to fit 256 x 256 (`Image.thumbnail`).
fn make_map(root: &Path, m: &Path, out: &Path, level: &str, mode: &str, force: bool) -> Option<PathBuf> {
    let source = src(root, m, &format!("ui/map/{level}_{mode}.pack"))?;
    let dst = out.join(format!("map{mode}")).join(format!("{level}.png"));
    if !force && fresh(&dst, &source) {
        return Some(dst);
    }
    fs::create_dir_all(dst.parent()?).ok()?;
    let args: Vec<String> =
        ["get", level, "--mod", &m.display().to_string(), "--png", &dst.display().to_string(), "--mode", mode].map(String::from).to_vec();
    // layouts without a level picture ("nomap") fail here: no preview for them
    crate::level_map_image::cmd(root, &args).ok()?;
    let (w, h, rgba) = read_png_rgba(&dst)?;
    if let Some(small) = crate::pil::thumbnail(&crate::pil::Img::rgba(w, h, rgba), 256, 256) {
        save_rgba(&dst, small.w, small.h, &small.px).ok()?;
    }
    Some(dst)
}

/// One music track as WAV for listening in the editor.
fn make_music(root: &Path, m: &Path, out: &Path, stem: &str, force: bool) -> Option<PathBuf> {
    let source = src(root, m, &format!("sound/str/{stem}.dspadpcm.bcstm"))?;
    let dst = out.join("music").join(format!("{stem}.wav"));
    if force || !fresh(&dst, &source) {
        let tmp = dst.with_extension("part");
        crate::audio::bcstm_to_wav(&fs::read(&source).ok()?, &tmp).ok()?;
        fs::rename(&tmp, &dst).ok()?;
    }
    Some(dst)
}

pub fn run_cli(root: &Path, args: &[String]) -> ToolOut {
    let usage = |msg: &str| ToolOut { stdout: String::new(), stderr: format!("preview_cache: {msg}\n"), code: 2 };
    let (mut pos, mut m, mut only, mut force, mut out) = (vec![], root.join("mod"), None, false, root.join("build").join("previews"));
    let abs = |v: &str| {
        let p = PathBuf::from(v);
        if p.is_absolute() { p } else { root.join(p) }
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--mod" | "--out" | "--only" => {
                let Some(v) = it.next() else { return usage(&format!("argument {a}: expected one argument")) };
                match a.as_str() {
                    "--mod" => m = abs(v),
                    "--out" => out = abs(v),
                    _ if ["bg2d", "map3d", "map2d"].contains(&v.as_str()) => only = Some(v.clone()),
                    _ => return usage(&format!("argument --only: invalid choice: '{v}'")),
                }
            }
            "--force" => force = true,
            s if s.starts_with("--") => return usage(&format!("unrecognized argument {s}")),
            s => pos.push(s.to_string()),
        }
    }
    let line = |v: Value| serde_json::to_string(&v).unwrap() + "\n";
    match pos.first().map(String::as_str) {
        Some("music") => {
            let name = pos.get(1).cloned().unwrap_or_default();
            let wav = make_music(root, &m, &out, &name, force);
            let code = if wav.is_some() { 0 } else { 1 };
            ToolOut { stdout: line(json!({"name": name, "wav": wav.map(|p| p.display().to_string())})), stderr: String::new(), code }
        }
        Some(cmd @ ("list" | "make")) => {
            let lst = match listing(root, &m, &out) {
                Ok(l) => l,
                Err(e) => return ToolOut { stdout: String::new(), stderr: e + "\n", code: 1 },
            };
            if cmd == "list" {
                return ToolOut { stdout: line(lst), stderr: String::new(), code: 0 };
            }
            let mut stdout = String::new();
            let mut done = 0;
            if only.as_deref().is_none_or(|o| o == "bg2d") {
                for b in lst["bg2d"].as_array().into_iter().flatten() {
                    if make_bg2d(root, &m, &out, b["name"].as_str().unwrap_or(""), force).is_some() {
                        done += 1;
                        stdout += &line(json!({"kind": "bg2d", "key": b["id"].to_string()}));
                    }
                }
            }
            for mode in ["3d", "2d"] {
                let kind = format!("map{mode}");
                if only.as_deref().is_none_or(|o| o == kind) {
                    for lv in lst[&kind].as_array().into_iter().flatten().filter_map(Value::as_str) {
                        if make_map(root, &m, &out, lv, mode, force).is_some() {
                            done += 1;
                            stdout += &line(json!({"kind": kind, "key": lv}));
                        }
                    }
                }
            }
            stdout += &line(json!({"done": done}));
            ToolOut { stdout, stderr: String::new(), code: 0 }
        }
        _ => usage("the first argument must be list, make or music"),
    }
}
