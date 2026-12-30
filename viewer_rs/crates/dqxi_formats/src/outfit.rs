//! Outfits of your own: a character model or a 2D sprite sheet with pictures the user painted, under a new letter
//! (`cha05001l`, `p0501k`) or in place of the game's file.
//!
//! `editor_projects/outfits.json` lists them, `editor_projects/outfits/<code>/` holds the pictures (PNG) and, for a
//! model that came from a .glb, its BCH files. [`build`] makes the game files in `mod/romfs` and the preview in
//! `build/outfits` from those. The game takes any letter whose files exist (`%s%s_h.pack`, 0x6363D0).

use crate::paths::Shown;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::json::{self, Py};
use crate::pack::Pack;
use crate::pil::Img;

type R<T> = Result<T, String>;

#[derive(Clone, Debug, PartialEq)]
pub struct Outfit {
    pub name: String,
    /// the game file it started from; the same as its own code when it replaces that file
    pub base: String,
}

fn registry(root: &Path) -> PathBuf {
    root.join("editor_projects/outfits.json")
}

/// Where the pictures of an outfit are.
pub fn folder(root: &Path, code: &str) -> PathBuf {
    root.join("editor_projects/outfits").join(code)
}

pub fn preview_dir(root: &Path) -> PathBuf {
    root.join("build/outfits")
}

fn is_model(code: &str) -> bool {
    code.starts_with("cha")
}

fn game_dir(code: &str) -> &'static str {
    if is_model(code) { "3d/model" } else { "2d/model" }
}

/// Near model, far model, or the only one.
fn files(root: &Path, base: &str) -> Vec<&'static str> {
    let dir = root.join("game_data/romfs").join(game_dir(base));
    ["_h", "_l", ""].into_iter().filter(|s| dir.join(format!("{base}{s}.pack")).is_file()).collect()
}

fn io<T>(p: &Path, r: std::io::Result<T>) -> R<T> {
    r.map_err(|e| format!("{}: {e}", p.shown()))
}

fn put(p: &Path, data: &[u8]) -> R<()> {
    io(p, std::fs::create_dir_all(p.parent().unwrap_or(Path::new("."))))?;
    let tmp = p.with_extension("tmp");
    io(p, std::fs::write(&tmp, data))?;
    io(p, std::fs::rename(&tmp, p))
}

pub fn list(root: &Path) -> BTreeMap<String, Outfit> {
    let Ok(doc) = json::load_file(&registry(root)) else { return BTreeMap::new() };
    let text = |v: &Py, k: &str| v.get(k).and_then(|t| t.as_str()).unwrap_or("").to_string();
    doc.items().iter().map(|(code, v)| (code.clone(), Outfit { name: text(v, "name"), base: text(v, "base") })).filter(|x| !x.1.base.is_empty()).collect()
}

fn store(root: &Path, all: &BTreeMap<String, Outfit>) -> R<()> {
    let mut doc = Py::dict();
    for (code, o) in all {
        let mut v = Py::dict();
        v.set("name", o.name.as_str()).set("base", o.base.as_str());
        doc.set(code, v);
    }
    put(&registry(root), json::dumps_compact(&doc, false).as_bytes())
}

/// The first letter no file of the game, the mod or the list uses. `code` ends with its letter.
pub fn free_code(root: &Path, code: &str) -> Option<String> {
    let stem = code.strip_suffix(|c: char| c.is_ascii_lowercase())?;
    let all = list(root);
    let taken = |c: &str| {
        all.contains_key(c) || ["game_data/romfs", "mod/romfs"].iter().any(|b| ["_h", "_l", ""].iter().any(|s| root.join(b).join(game_dir(c)).join(format!("{c}{s}.pack")).is_file()))
    };
    ('a'..='z').map(|l| format!("{stem}{l}")).find(|c| !taken(c))
}

/// A new outfit that looks like `base` (a file of the game or another outfit); `own` false edits the file itself.
pub fn create(root: &Path, base: &str, name: &str, own: bool) -> R<String> {
    let mut all = list(root);
    let from = all.get(base).cloned();
    let game = from.as_ref().map_or(base, |o| o.base.as_str()).to_string();
    if files(root, &game).is_empty() {
        return Err(format!("the game has no file for {base}"));
    }
    let code = if own { free_code(root, base).ok_or("all 26 letters of this character are taken")? } else { base.to_string() };
    if all.contains_key(&code) {
        return Ok(code);
    }
    let dir = folder(root, &code);
    if from.is_some() {
        for e in io(&dir, std::fs::read_dir(folder(root, base)))?.flatten().filter(|e| e.path().is_file()) {
            io(&dir, std::fs::create_dir_all(&dir))?;
            io(&dir, std::fs::copy(e.path(), dir.join(e.file_name())))?;
        }
    } else {
        for (tex, im) in textures(root, &game, None)? {
            let p = dir.join(format!("{tex}.png"));
            io(&dir, std::fs::create_dir_all(&dir))?;
            crate::png_out::write_rgba(&p, im.w as u32, im.h as u32, &im.px, &[])?;
        }
    }
    all.insert(code.clone(), Outfit { name: name.to_string(), base: game });
    build_as(root, &code, &all[&code])?;
    store(root, &all)?;
    Ok(code)
}

pub fn rename(root: &Path, code: &str, name: &str) -> R<()> {
    let mut all = list(root);
    all.get_mut(code).ok_or("no such outfit")?.name = name.to_string();
    store(root, &all)
}

/// Takes the outfit out of the mod. Its pictures move to `editor_projects/archive`.
pub fn remove(root: &Path, code: &str) -> R<()> {
    let mut all = list(root);
    let o = all.remove(code).ok_or("no such outfit")?;
    for s in files(root, &o.base) {
        for p in [root.join("mod/romfs").join(game_dir(code)).join(format!("{code}{s}.pack")), preview_dir(root).join(format!("{code}{s}.bch"))] {
            if p.is_file() {
                io(&p, std::fs::remove_file(&p))?;
            }
        }
    }
    let dir = folder(root, code);
    if dir.is_dir() {
        let keep = root.join("editor_projects/archive");
        io(&keep, std::fs::create_dir_all(&keep))?;
        let to = (1..).map(|n| keep.join(format!("outfit_{code}_{n}"))).find(|p| !p.exists()).unwrap_or_default();
        io(&dir, std::fs::rename(&dir, to))?;
    }
    store(root, &all)
}

/// The BCH the pictures go onto: the user's own model, else the game's.
fn bare(root: &Path, base: &str, suffix: &str, code: Option<&str>) -> R<Vec<u8>> {
    if let Some(p) = code.map(|c| folder(root, c).join(format!("model{suffix}.bch"))).filter(|p| p.is_file()) {
        return io(&p, std::fs::read(&p));
    }
    let p = root.join("game_data/romfs").join(game_dir(base)).join(format!("{base}{suffix}.pack"));
    let pack = Pack::parse(&io(&p, std::fs::read(&p))?)?;
    let name = format!("{base}{suffix}.bch");
    pack.entries.iter().find(|e| e.name == name).map(|e| pack.data(e).to_vec()).ok_or(format!("{} has no {name}", p.shown()))
}

fn decode(bch: &[u8]) -> R<Vec<(String, Img)>> {
    let parser = crate::bch::BchParser::new(bch, None)?;
    Ok(parser.extract_textures()?.into_iter().map(|(n, i)| (n, Img::rgba(i.w, i.h, i.rgba))).collect())
}

/// The pictures of a model or sprite sheet, as they are without the user's changes.
pub fn textures(root: &Path, base: &str, code: Option<&str>) -> R<Vec<(String, Img)>> {
    let first = *files(root, base).first().ok_or(format!("the game has no file for {base}"))?;
    decode(&bare(root, base, first, code)?)
}

/// `bch` with the PNG files of `dir` that differ from its own pictures. The far model has the same pictures as
/// the near one, `.._low` at half the size of `.._high`.
fn paint(mut bch: Vec<u8>, dir: &Path, exact: bool) -> R<Vec<u8>> {
    for (tex, old) in decode(&bch)? {
        let names = [tex.clone(), tex.strip_suffix("_low").map(|s| format!("{s}_high")).unwrap_or_default()];
        let Some(p) = names.iter().map(|n| dir.join(format!("{n}.png"))).find(|p| p.is_file()) else { continue };
        let (w, h, px) = crate::texture_write::read_png_rgba(&p)?;
        let new = Img::rgba(w, h, px);
        // the painted picture is untouched when it equals the one this picture was made from
        if (w, h) == (old.w, old.h) && new.px == old.px || p == dir.join(format!("{}.png", names[1])) && !changed(dir, &names[1], &new) {
            continue;
        }
        if exact && (w, h) != (old.w, old.h) {
            return Err(format!("{} has to stay {} x {} pixels, it is {w} x {h} now", p.file_name().unwrap_or_default().to_string_lossy(), old.w, old.h));
        }
        put_texture(&mut bch, &tex, &new)?;
    }
    Ok(bch)
}

/// `<tex>.png` is no longer what the game has (its checksum was noted when the outfit was made).
fn changed(dir: &Path, tex: &str, now: &Img) -> bool {
    std::fs::read_to_string(dir.join("originals.txt")).ok().and_then(|t| t.lines().find_map(|l| l.strip_prefix(tex)?.strip_prefix(' ')?.parse::<u64>().ok())) != Some(sum(now))
}

fn sum(i: &Img) -> u64 {
    i.px.iter().fold(0xCBF2_9CE4_8422_2325, |h: u64, b| (h ^ *b as u64).wrapping_mul(0x100_0000_01B3))
}

/// Writes a picture into a texture, with its smaller copies for the distance.
fn put_texture(bch: &mut [u8], tex: &str, im: &Img) -> R<()> {
    let bad = |e| format!("{tex}: {e:?}");
    let infos = crate::bch_edit::texture_infos(bch).map_err(bad)?;
    let mut t = infos.into_iter().find(|t| t.name == tex).ok_or(format!("no picture {tex}"))?;
    let (mut at, end) = (t.offset as usize, (t.offset + t.available) as usize);
    for level in 0..t.mip_levels {
        if level > 0 {
            (t.stored_width, t.stored_height) = (t.stored_width / 2, t.stored_height / 2);
            (t.width, t.height) = ((t.width / 2).max(1), (t.height / 2).max(1));
            if t.stored_width < 8 || t.stored_height < 8 {
                break;
            }
        }
        let (w, h) = (t.width as usize, t.height as usize);
        let px = if (im.w, im.h) == (w, h) { im.px.clone() } else { crate::pil::resize_lanczos(im, w, h).px };
        let data = crate::bch_edit::encode_for_info(&t, w, h, &px).map_err(bad)?;
        if at + data.len() > end || end > bch.len() {
            if level > 0 {
                break;
            }
            return Err(format!("{tex} does not fit into the model"));
        }
        bch[at..at + data.len()].copy_from_slice(&data);
        at += data.len();
    }
    Ok(())
}

/// Makes the game files and the preview again from the pictures.
pub fn build(root: &Path, code: &str) -> R<()> {
    let all = list(root);
    build_as(root, code, all.get(code).ok_or("no such outfit")?)
}

fn build_as(root: &Path, code: &str, o: &Outfit) -> R<()> {
    let dir = folder(root, code);
    if !dir.join("originals.txt").is_file() {
        let text: String = textures(root, &o.base, Some(code))?.iter().map(|(n, i)| format!("{n} {}\n", sum(i))).collect();
        put(&dir.join("originals.txt"), text.as_bytes())?;
    }
    let mut done = Vec::new();
    for s in files(root, &o.base) {
        let mut bch = paint(bare(root, &o.base, s, Some(code))?, &dir, !is_model(code))?;
        if !is_model(code) {
            name_sheet(&mut bch, &o.base, code);
        }
        let p = root.join("game_data/romfs").join(game_dir(code)).join(format!("{}{s}.pack", o.base));
        let pack = crate::pack::rebuild(&io(&p, std::fs::read(&p))?, &format!("{}{s}.bch", o.base), &bch)?;
        done.push((s, bch, crate::pack::rename_members(&pack, &format!("{}{s}", o.base), &format!("{code}{s}"))?));
    }
    // nothing is written when one of the files failed
    for (s, bch, pack) in done {
        put(&root.join("mod/romfs").join(game_dir(code)).join(format!("{code}{s}.pack")), &pack)?;
        put(&preview_dir(root).join(format!("{code}{s}.bch")), &bch)?;
    }
    preview(root, code, o)
}

/// The game finds the picture of a sheet by the name inside the file; without it the character is invisible.
fn name_sheet(bch: &mut [u8], old: &str, new: &str) {
    let (old, new) = (format!("{old}\0"), format!("{new}\0"));
    let mut i = 0;
    while old.len() == new.len() && i + old.len() <= bch.len() {
        if bch[i..].starts_with(old.as_bytes()) {
            bch[i..i + new.len()].copy_from_slice(new.as_bytes());
        }
        i += 1;
    }
}

/// `build/outfits/<code>/<code>.obj` or `<code>.png`.
fn preview(root: &Path, code: &str, o: &Outfit) -> R<()> {
    let suffix = *files(root, &o.base).first().ok_or("no files")?;
    let bch = preview_dir(root).join(format!("{code}{suffix}.bch"));
    let data = io(&bch, std::fs::read(&bch))?;
    if !is_model(code) {
        let (_, im) = decode(&data)?.into_iter().next().ok_or("the sheet has no picture")?;
        return crate::png_out::write_rgba(&preview_dir(root).join(format!("{code}.png")), im.w as u32, im.h as u32, &im.px, &[]);
    }
    let key = format!("game_data/packs/3d/model/{code}/{code}.bch");
    let model = crate::bch::BchParser::new(&data, Some(key.clone()))?.parse_model(code, &crate::h3d::maps_of(&key, &data)?)?.ok_or("the model has no parts")?;
    crate::model_export::write_model(&model, &preview_dir(root).join(code), code)
}

/// Pictures only the game needs to look at: reflections and light effects.
pub fn is_effect(tex: &str) -> bool {
    tex.contains("env") || tex.starts_with("runway")
}

/// When the user last changed something: the newest of the pictures and the model from Blender.
pub fn stamp(root: &Path, code: &str) -> Option<std::time::SystemTime> {
    let dir = folder(root, code);
    let files = std::fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "png"));
    files.chain([blender_file(root, code)]).filter_map(|p| p.metadata().ok()?.modified().ok()).max()
}

/// Where Blender saves the changed model. The Studio takes it from there.
pub fn blender_file(root: &Path, code: &str) -> PathBuf {
    folder(root, code).join("blender/model.glb")
}

/// Writes the outfit as it is now for Blender, and the game's own model to compare the result with.
pub fn for_blender(root: &Path, code: &str) -> R<PathBuf> {
    let o = list(root).remove(code).ok_or("no such outfit")?;
    let dir = folder(root, code).join("blender");
    let suffix = *files(root, &o.base).first().ok_or("no files")?;
    let glb = |bch: &[u8]| crate::glb_write::build(bch, code, &[], false).map(|x| x.0);
    put(&dir.join("game.glb"), &glb(&paint(bare(root, &o.base, suffix, None)?, &folder(root, code), false)?)?)?;
    let now = preview_dir(root).join(format!("{code}{suffix}.bch"));
    let to = dir.join("edit.glb");
    put(&to, &glb(&io(&now, std::fs::read(&now))?)?)?;
    Ok(to)
}

/// Takes the shape (and changed pictures) of a .glb and makes the outfit again.
pub fn take_model(root: &Path, code: &str, glb: &Path) -> R<crate::gltf_import::outfit_model::Report> {
    let o = list(root).remove(code).ok_or("no such outfit")?;
    let dir = folder(root, code);
    if !dir.join("blender/game.glb").is_file() {
        for_blender(root, code)?;
    }
    let lods = files(root, &o.base);
    let donors = lods.iter().map(|s| bare(root, &o.base, s, None)).collect::<R<Vec<_>>>()?;
    let work = preview_dir(root).join("work");
    let got = crate::gltf_import::outfit_model::import(&dir.join("blender/game.glb"), glb, &donors, &work)?;
    // a model the game's format cannot hold must not replace one that works
    for m in &got.models {
        decode(m)?;
    }
    for (s, m) in lods.iter().zip(&got.models) {
        put(&dir.join(format!("model{s}.bch")), m)?;
    }
    for (tex, w, h, px) in &got.pictures {
        crate::png_out::write_rgba(&dir.join(format!("{tex}.png")), *w as u32, *h as u32, px, &[])?;
    }
    for (tex, im) in decode(&got.models[0])?.into_iter().filter(|x| x.0.starts_with("own_")) {
        crate::png_out::write_rgba(&dir.join(format!("{tex}.png")), im.w as u32, im.h as u32, &im.px, &[])?;
    }
    build(root, code)?;
    Ok(got.report)
}

pub fn has_own_model(root: &Path, code: &str) -> bool {
    ["_h", "_l", ""].iter().any(|s| folder(root, code).join(format!("model{s}.bch")).is_file())
}

/// Back to the game's shape; the pictures stay.
pub fn drop_model(root: &Path, code: &str) -> R<()> {
    let dir = folder(root, code);
    for e in io(&dir, std::fs::read_dir(&dir))?.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with("model") && n.ends_with(".bch") || n.starts_with("own_") && n.ends_with(".png") {
            io(&e.path(), std::fs::remove_file(e.path()))?;
        }
    }
    let glb = blender_file(root, code);
    if glb.is_file() {
        io(&glb, std::fs::rename(&glb, glb.with_file_name("model_before.glb")))?;
    }
    build(root, code)
}

/// Outfits whose game files are missing (another translation is in use now) are made again.
pub fn restore(root: &Path) -> Vec<String> {
    let there = |c: &str, b: &str| files(root, b).iter().all(|s| root.join("mod/romfs").join(game_dir(c)).join(format!("{c}{s}.pack")).is_file()) && preview_bch(root, c).is_some();
    list(root).iter().filter(|(c, o)| !there(c, &o.base)).filter_map(|(c, _)| build(root, c).err().map(|e| format!("{c}: {e}"))).collect()
}

pub fn preview_model(root: &Path, code: &str) -> PathBuf {
    preview_dir(root).join(code).join(format!("{code}.obj"))
}

/// The BCH the preview was made from.
pub fn preview_bch(root: &Path, code: &str) -> Option<PathBuf> {
    ["_h", "_l", ""].iter().map(|s| preview_dir(root).join(format!("{code}{s}.bch"))).find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> Option<PathBuf> {
        let root = std::env::var("DQXI_PROJECT_ROOT").map(PathBuf::from).unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../..").into());
        root.join("game_data/romfs/3d/model/cha05001i_h.pack").is_file().then_some(root)
    }

    /// A project of its own with a few game files, so nothing is written into the real one.
    fn sample(name: &str, codes: &[&str]) -> Option<PathBuf> {
        let from = project()?;
        let to = std::env::temp_dir().join(format!("dqxi_outfit_{name}_{}", std::process::id()));
        for c in codes {
            for s in files(&from, c) {
                let rel = format!("game_data/romfs/{}/{c}{s}.pack", game_dir(c));
                put(&to.join(&rel), &std::fs::read(from.join(&rel)).unwrap()).unwrap();
            }
        }
        Some(to)
    }

    fn tint(p: &Path) {
        let (w, h, mut px) = crate::texture_write::read_png_rgba(p).unwrap();
        for c in px.chunks_mut(4) {
            c.copy_from_slice(&[c[2], c[0], c[1], c[3]]);
        }
        crate::png_out::write_rgba(p, w as u32, h as u32, &px, &[]).unwrap();
    }

    #[test]
    fn a_painted_copy_gets_its_own_letter() {
        let Some(root) = sample("copy", &["cha05001i", "p0501f"]) else { return };
        let code = create(&root, "cha05001i", "My suit", true).unwrap();
        assert_eq!(code, "cha05001a", "the first letter without a file");
        let game = root.join("game_data/romfs/3d/model/cha05001i_h.pack");
        let read = |c: &str| Pack::parse(&std::fs::read(root.join(format!("mod/romfs/3d/model/{c}_l.pack"))).unwrap()).unwrap();
        let plain = Pack::parse(&std::fs::read(root.join("game_data/romfs/3d/model/cha05001i_l.pack")).unwrap()).unwrap();
        assert_eq!(read(&code).entries[0].name, "cha05001a_l.bch");
        assert_eq!(read(&code).datas(), plain.datas(), "an unpainted copy is the same model");
        tint(&folder(&root, &code).join("cha05001i_body_high.png"));
        build(&root, &code).unwrap();
        assert_ne!(read(&code).datas(), plain.datas(), "painting the near model paints the far one");
        assert!(preview_model(&root, &code).is_file() && game.is_file());
        // a copy of the copy, then without the first one
        let two = create(&root, &code, "Second", true).unwrap();
        assert_eq!((two.as_str(), read(&two).datas() == read(&code).datas()), ("cha05001b", true));
        remove(&root, &code).unwrap();
        assert_eq!(list(&root).keys().collect::<Vec<_>>(), vec![&two]);
        assert!(!root.join("mod/romfs/3d/model/cha05001a_h.pack").exists());
        // a model back from Blender
        let edit = for_blender(&root, &two).unwrap();
        assert_eq!(take_model(&root, &two, &edit).unwrap(), Default::default());
        assert!(has_own_model(&root, &two) && preview_model(&root, &two).is_file());
        drop_model(&root, &two).unwrap();
        assert!(!has_own_model(&root, &two));
        std::fs::remove_dir_all(root.join("mod")).unwrap();
        assert!(restore(&root).is_empty() && root.join("mod/romfs/3d/model/cha05001b_l.pack").is_file());
        // a copied sheet carries its own name
        let q = create(&root, "p0501f", "Copy", true).unwrap();
        let sheet = decode(&std::fs::read(preview_bch(&root, &q).unwrap()).unwrap()).unwrap();
        assert_eq!((q.as_str(), sheet[0].0.as_str()), ("p0501a", "p0501a"));
        // a sheet keeps its size
        let s = create(&root, "p0501f", "Sheet", false).unwrap();
        assert_eq!(s, "p0501f");
        crate::png_out::write_rgba(&folder(&root, &s).join("p0501f.png"), 8, 8, &[255; 256], &[]).unwrap();
        assert!(build(&root, &s).unwrap_err().contains("256 x 32"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Files for the emulator check: `DQXI_OUTFIT_PROBE=<dir>` gets a recoloured hero as cha01000m / p0001q.
    #[test]
    #[ignore]
    fn probe_files() {
        let root = sample("probe", &["cha01000a", "p0001a"]).unwrap();
        for (base, code) in [("cha01000a", "cha01000m"), ("p0001a", "p0001q")] {
            let mut all = list(&root);
            all.insert(code.into(), Outfit { name: "x".into(), base: base.into() });
            for (tex, im) in textures(&root, base, None).unwrap() {
                let p = folder(&root, code).join(format!("{tex}.png"));
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                crate::png_out::write_rgba(&p, im.w as u32, im.h as u32, &im.px, &[]).unwrap();
            }
            store(&root, &all).unwrap();
            build(&root, code).unwrap();
            for e in std::fs::read_dir(folder(&root, code)).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "png") && !e.file_name().to_string_lossy().contains("face")) {
                tint(&e.path());
            }
            build(&root, code).unwrap();
        }
        let to = PathBuf::from(std::env::var("DQXI_OUTFIT_PROBE").unwrap());
        let _ = std::fs::remove_dir_all(&to);
        std::fs::rename(root.join("mod"), &to).unwrap();
        std::fs::rename(root.join("build/outfits"), to.join("preview")).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }
}
