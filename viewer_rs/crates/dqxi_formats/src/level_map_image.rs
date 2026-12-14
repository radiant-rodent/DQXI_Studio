//! Port of `tools/level_map_image.py`: the bottom-screen map picture of a level. `get` reads it, `set`
//! replaces it with a PNG, `generate` draws one from the hero collision (the Pillow steps are in `pil.rs`),
//! `reset` removes the mod's copy. Every command prints one JSON line.

use std::path::{Path, PathBuf};

use crate::json::{self, Py};
use crate::layout::{self, PaneFields};
use crate::level_tools::{
    self as lt, abs, base_rcb, f32at, level_map_bytes, map_id, mkdirs, pstr, py_sum, read, rcb_sections, u16at, u32at, ui_bytes, wrap, write,
    Args, Exit, R,
};
use crate::pil::{self, Img};
use crate::{bflim, sarc, texture_write as tw};

const UI_PACKS: [&str; 3] = ["common_2d", "common_2way", "common_3d"];
const HIDE_PREFIXES: [&str; 7] = ["mask_", "stop_", "txt_", "Txt_", "Parts_", "area", "null_map"];
const FULL_NAME: &str = "map_full";
const NOT_MAP: [&str; 4] = ["icon_", "dungeon_background", "menu_map_frame", "nomap"];

struct Ctx<'a> {
    root: &'a Path,
}

fn map_pack_rel(level: &str, mode: &str) -> String {
    format!("ui/map/{level}_{mode}.pack")
}

struct Arc {
    name: String,
    raw: Vec<u8>,
    members: Vec<(String, Vec<u8>)>,
    modded: bool,
}

impl Arc {
    fn names(&self) -> Vec<&str> {
        self.members.iter().map(|(n, _)| n.as_str()).collect()
    }
    fn member(&self, name: &str) -> R<&[u8]> {
        self.members.iter().find(|(n, _)| n == name).map(|(_, d)| d.as_slice()).ok_or_else(|| Exit::Err(format!("'{name}'")))
    }
}

#[derive(Clone, Debug)]
struct Pane {
    name: String,
    kind: String,
    parent: Option<String>,
    translate: Option<Vec<f64>>,
    texture: Option<usize>,
}

struct Pick {
    shape: &'static str,
    pic: String,
    holder: Option<String>,
    texture: String,
}

fn hex_payload(sec: &Py) -> R<Vec<u8>> {
    layout::from_hex(sec.get("payload_hex").and_then(Py::as_str).unwrap_or("")).map_err(Exit::Err)
}

fn info_of(tex: &[u8]) -> R<bflim::BflimInfo> {
    bflim::info(tex).map_err(Exit::Err)
}

#[derive(Clone, Copy, Default)]
struct MapOpts {
    /// Custom Bounding_00 size [w, h] in layout pixels (None = default max(tex_w, 320) x max(tex_h, 240))
    bounds_size: Option<[f64; 2]>,
    /// Offset [dx, dy] added to Bounding_00 translate relative to picture center (cx, cy)
    bounds_offset: [f64; 2],
    /// Keep retail `area*` exit-label panes visible instead of hiding them
    keep_areas: bool,
}

impl Ctx<'_> {
    fn state_dir(&self) -> PathBuf {
        self.root.join("build").join("map_image")
    }
    fn no_mod(&self) -> PathBuf {
        self.root.join("build").join("__no_mod__")
    }

    fn load_arc(&self, level: &str, m: &Path, mode: &str) -> R<Arc> {
        let rel = map_pack_rel(level, mode);
        let mp = m.join("romfs").join(&rel);
        let (raw, modded) = if mp.is_file() {
            (read(&mp)?, true)
        } else {
            let r = self.root.join("game_data").join("romfs").join(&rel);
            if !r.is_file() {
                return Err(Exit::Sys(format!("{level} has no {} bottom-screen map ({rel})", mode.to_uppercase())));
            }
            (read(&r)?, false)
        };
        let p = crate::pack::Pack::parse(&raw).map_err(Exit::Err)?;
        let e = p.entries.iter().find(|e| e.name.ends_with(".arc")).ok_or_else(|| Exit::Sys(format!("{rel} has no .arc")))?;
        let data = p.data(e).to_vec();
        let s = sarc::Sarc::parse(&data).map_err(Exit::Err)?;
        let members = s.nodes.iter().map(|n| (n.name.clone(), s.data(n).to_vec())).collect();
        Ok(Arc { name: e.name.clone(), raw: data.clone(), members, modded })
    }

    fn scale_entries(data: &[u8], row: usize) -> R<Vec<usize>> {
        if row >= u32at(data, 0x20)? as usize {
            return Ok(vec![]);
        }
        let rec = wrap(0x24, u32at(data, 0x24)?) + row * 24;
        let (n, p) = (u32at(data, rec + 8)?, u32at(data, rec + 12)?);
        if n == 0 || n > 64 {
            return Ok(vec![]);
        }
        let base = wrap(rec + 12, p);
        Ok((0..n as usize).map(|f| base + 36 * f).collect())
    }

    fn floor_value(&self, level: &str, m: &Path, at: usize) -> R<Option<f64>> {
        let data = ui_bytes(self.root, m, "common_3d")?.ok_or_else(|| Exit::Err("ui_map_param missing".into()))?;
        let fl = Self::scale_entries(&data, map_id(&level_map_bytes(self.root, m)?, level)?)?;
        Ok(match fl.first() {
            Some(&f) => Some(f32at(&data, f + at)? as f64),
            None => None,
        })
    }
    fn get_scale(&self, level: &str, m: &Path) -> R<Option<f64>> {
        self.floor_value(level, m, 0x1C)
    }
    fn get_rotation(&self, level: &str, m: &Path) -> R<f64> {
        Ok(self.floor_value(level, m, 0x20)?.unwrap_or(0.0))
    }
    fn retail_scale(&self, level: &str) -> R<Option<f64>> {
        self.get_scale(level, &self.no_mod())
    }

    fn write_scale(&self, level: &str, scale: f64, m: &Path, work: &Path) -> R<usize> {
        let row = map_id(&level_map_bytes(self.root, m)?, level)?;
        let mut n = 0;
        for pk in UI_PACKS {
            let mut data = ui_bytes(self.root, m, pk)?.ok_or_else(|| Exit::Err("cannot convert 'NoneType' object to bytearray".into()))?;
            let fls = Self::scale_entries(&data, row)?;
            for &fl in &fls {
                if fl + 0x24 > data.len() {
                    return Err(Exit::Err("pack_into requires a buffer".into()));
                }
                data[fl + 0x1C..fl + 0x20].copy_from_slice(&(scale as f32).to_le_bytes());
                data[fl + 0x20..fl + 0x24].copy_from_slice(&0f32.to_le_bytes());
            }
            if fls.is_empty() {
                continue;
            }
            write(&work.join(format!("ui_map_param_{pk}.bxon")), &data)?;
            crate::modfs::stage_member(self.root, &format!("ui/{pk}.pack"), "ui_map_param.bxon", &data, m, Some(&work.join("staged"))).map_err(Exit::Err)?;
            n += fls.len();
        }
        Ok(n)
    }

    fn state_path(&self, level: &str, mode: &str) -> PathBuf {
        self.state_dir().join(if mode == "3d" { format!("{level}.json") } else { format!("{level}_{mode}.json") })
    }

    fn read_state(&self, level: &str, mode: &str) -> Py {
        match json::load_file(&self.state_path(level, mode)) {
            Ok(v @ Py::Dict(_)) => v,
            _ => Py::dict(),
        }
    }
}

fn layout_member(arc: &Arc, level: &str) -> R<String> {
    let names = arc.names();
    let own = format!("blyt/{level}.bflyt");
    if names.contains(&own.as_str()) {
        return Ok(own);
    }
    let mut lays: Vec<&str> = names.into_iter().filter(|n| n.starts_with("blyt/") && !NOT_MAP.iter().any(|p| n[5..].starts_with(p))).collect();
    if lays.is_empty() {
        return Err(Exit::Sys(format!("{level}: this map pack has no map layout (it shows \"no map\")")));
    }
    let area: String = level.chars().take(4).collect();
    lays.sort_by_key(|n| (!n[5..].starts_with(level), !n[5..].starts_with(&area), n.to_string()));
    Ok(lays[0].to_string())
}

fn materials(doc: &Py) -> R<Vec<Option<usize>>> {
    let secs = doc.get("raw_sections").and_then(Py::as_list).unwrap_or(&[]);
    let Some(sec) = secs.iter().find(|s| s.get("magic").and_then(Py::as_str) == Some("mat1")) else { return Ok(vec![]) };
    let p = hex_payload(sec)?;
    let n = u16at(&p, 0)? as usize;
    let mut out = vec![];
    for i in 0..n {
        let at = (u32at(&p, 4 + 4 * i)? as usize).wrapping_sub(8);
        let flags = u32at(&p, at + 36)?;
        out.push(if flags & 3 != 0 { Some(u16at(&p, at + 40)? as usize) } else { None });
    }
    Ok(out)
}

fn analyse(doc: &Py) -> R<Vec<Pane>> {
    let mats = materials(doc)?;
    let panes_doc = doc.get("panes").and_then(Py::as_list).unwrap_or(&[]);
    let mut it = panes_doc.iter();
    let mut panes = vec![];
    let mut stack: Vec<String> = vec![];
    let mut last: Option<String> = None;
    for sec in doc.get("raw_sections").and_then(Py::as_list).unwrap_or(&[]) {
        let m = sec.get("magic").and_then(Py::as_str).unwrap_or("");
        if m == "pas1" {
            if let Some(l) = &last {
                stack.push(l.clone());
            }
        } else if m == "pae1" {
            stack.pop();
        } else if layout::PANE_MAGICS.contains(&m) {
            let pane = it.next().ok_or_else(|| Exit::Err("StopIteration".into()))?;
            let name = pane.get("name").and_then(Py::as_str).unwrap_or("").to_string();
            let translate = pane.get("translate").and_then(Py::as_list).map(|l| l.iter().map(|v| v.as_float().unwrap_or(0.0)).collect());
            let mut texture = None;
            if m == "pic1" {
                let p = hex_payload(sec)?;
                let mi = u16at(&p, 0x5C)? as usize;
                texture = mats.get(mi).copied().flatten();
            }
            panes.push(Pane { name: name.clone(), kind: m.to_string(), parent: stack.last().cloned(), translate, texture });
            last = Some(name);
        }
    }
    Ok(panes)
}

fn textures(doc: &Py) -> Vec<String> {
    doc.get("textures").and_then(Py::as_list).unwrap_or(&[]).iter().map(|t| t.as_str().unwrap_or("").to_string()).collect()
}

fn pick_picture(level: &str, doc: &Py, arc: &Arc) -> R<Pick> {
    let panes = analyse(doc)?;
    let texs = textures(doc);
    let names = arc.names();
    let tex_size = |ti: Option<usize>| -> R<usize> {
        match ti {
            Some(t) if t < texs.len() && names.contains(&format!("timg/{}", texs[t]).as_str()) => {
                let i = info_of(arc.member(&format!("timg/{}", texs[t]))?)?;
                Ok(i.width as usize * i.height as usize)
            }
            _ => Ok(0),
        }
    };
    let tex = |t: usize| texs.get(t).cloned().ok_or_else(|| Exit::Err("list index out of range".into()));
    if let Some(simple) = panes.iter().find(|p| p.kind == "pic1" && p.name == level) {
        let t = simple.texture.ok_or_else(|| Exit::Err("list indices must be integers or slices, not NoneType".into()))?;
        return Ok(Pick { shape: "simple", pic: simple.name.clone(), holder: None, texture: tex(t)? });
    }
    let mut cands = vec![];
    for p in panes.iter().filter(|p| p.kind == "pic1" && p.texture.is_some()) {
        if tex(p.texture.unwrap())?.starts_with(level) {
            cands.push(p.clone());
        }
    }
    if cands.is_empty() {
        cands = panes
            .iter()
            .filter(|p| {
                p.kind == "pic1"
                    && p.texture.is_some_and(|t| t < texs.len() && !NOT_MAP.iter().any(|n| texs[t].starts_with(n)) && names.contains(&format!("timg/{}", texs[t]).as_str()))
            })
            .cloned()
            .collect();
    }
    if cands.is_empty() {
        return Err(Exit::Sys(format!("{level}: no map picture pane found in its layout")));
    }
    let sizes: Vec<usize> = cands.iter().map(|p| tex_size(p.texture)).collect::<R<_>>()?;
    let best = *sizes.iter().max().unwrap();
    let big: Vec<&Pane> = cands.iter().zip(&sizes).filter(|(_, s)| **s == best).map(|(p, _)| p).collect();
    let pic = big.iter().find(|p| p.name == "mask_1_0").copied().unwrap_or(big[0]);
    let holder = pic.parent.clone().filter(|p| p != "RootPane");
    Ok(Pick { shape: "masks", pic: pic.name.clone(), holder, texture: tex(pic.texture.unwrap())? })
}

fn layout_center(doc: &Py, pick: &Pick, scale: f64, rotation: f64) -> R<Vec<f64>> {
    let panes = analyse(doc)?;
    let find = |n: &str| panes.iter().rev().find(|p| p.name == n);
    let mut t = [0.0f64, 0.0];
    for name in [pick.holder.as_deref(), Some(pick.pic.as_str())].into_iter().flatten() {
        if let Some(tr) = find(name).and_then(|p| p.translate.as_ref()).filter(|tr| !tr.is_empty()) {
            t = [t[0] + tr[0], t[1] + tr[1]];
        }
    }
    let (mx, mz) = (t[0] / scale, -t[1] / scale);
    let a = rotation.to_radians();
    Ok(vec![mx * a.cos() - mz * a.sin(), mx * a.sin() + mz * a.cos()])
}

fn opt_f(v: Option<f64>) -> Py {
    v.map(Py::Float).unwrap_or(Py::Null)
}

fn truthy_f(v: Option<f64>) -> Option<f64> {
    v.filter(|x| *x != 0.0)
}

fn save_png(p: &Path, im: &Img) -> R<()> {
    crate::png_out::write_rgba(p, im.w as u32, im.h as u32, &im.px, &[]).map_err(Exit::Err)
}

impl Ctx<'_> {
    fn get(&self, level: &str, m: &Path, png: Option<(&Path, String)>, mode: &str) -> R<Py> {
        let arc = self.load_arc(level, m, mode)?;
        let mut doc = layout::parse_bflyt(arc.member(&layout_member(&arc, level)?)?).map_err(Exit::Err)?;
        let _ = &mut doc;
        let pick = pick_picture(level, &doc, &arc)?;
        let tex = arc.member(&format!("timg/{}", pick.texture))?;
        let info = info_of(tex)?;
        let st = self.read_state(level, mode);
        let (scale, rotation) = if mode == "3d" { (self.get_scale(level, m)?, self.get_rotation(level, m)?) } else { (None, 0.0) };
        let mut center = st.get("center").cloned().unwrap_or(Py::Null);
        if center == Py::Null
            && let Some(s) = truthy_f(scale) {
                center = Py::from(layout_center(&doc, &pick, s, rotation)?);
            }
        let mut out = Py::dict();
        out.set("level", level).set("mode", mode).set("shape", pick.shape).set("texture", pick.texture.as_str());
        out.set("width", info.width).set("height", info.height).set("format", info.format_name.as_str()).set("scale", opt_f(scale));
        out.set("retail_scale", if mode == "3d" { opt_f(self.retail_scale(level)?) } else { Py::Null });
        out.set("changed", arc.modded).set("center", center).set("rotation", rotation).set("source", st.get("source").cloned().unwrap_or(Py::Null));
        if mode == "3d" {
            let panes_doc = doc.get("panes").and_then(Py::as_list).unwrap_or(&[]);
            if let Some(bp) = panes_doc.iter().find(|p| p.get("name").and_then(Py::as_str) == Some("Bounding_00")) {
                let sz = bp.get("size").and_then(Py::as_list);
                let tr = bp.get("translate").and_then(Py::as_list);
                let bw = sz.and_then(|s| s.first()).and_then(Py::as_float).unwrap_or(info.width.max(320) as f64);
                let bh = sz.and_then(|s| s.get(1)).and_then(Py::as_float).unwrap_or(info.height.max(240) as f64);
                let bx = tr.and_then(|t| t.first()).and_then(Py::as_float).unwrap_or(0.0);
                let by = tr.and_then(|t| t.get(1)).and_then(Py::as_float).unwrap_or(0.0);
                out.set("has_bounding", true);
                out.set("bounds_size", vec![bw, bh]);
                out.set("bounds_pos", vec![bx, by]);
            } else {
                out.set("has_bounding", false);
            }
            if let Some(bo) = st.get("bounds_offset").cloned() {
                out.set("bounds_offset", bo);
            }
            if let Some(ka) = st.get("keep_areas").cloned() {
                out.set("keep_areas", ka);
            }
            let area_panes: Vec<Py> = panes_doc
                .iter()
                .filter_map(|p| p.get("name").and_then(Py::as_str))
                .filter(|n| n.starts_with("area"))
                .map(Py::from)
                .collect();
            out.set("area_panes", Py::List(area_panes));
        }
        if let Some((p, text)) = png {
            let (rgba, i) = bflim::decode(tex).map_err(Exit::Err)?;
            if let Some(d) = p.parent() {
                mkdirs(d)?;
            }
            save_png(p, &Img::rgba(i.width as usize, i.height as usize, rgba))?;
            out.set("png", text);
        }
        Ok(out)
    }

    /// `_fit`: the image scaled into w x h keeping its aspect, centred on transparent.
    fn fit(img: Img, w: usize, h: usize) -> Img {
        if img.w == w && img.h == h {
            return img;
        }
        let k = (w as f64 / img.w as f64).min(h as f64 / img.h as f64);
        let (sw, sh) = (((img.w as f64 * k).round_ties_even() as usize).max(1), ((img.h as f64 * k).round_ties_even() as usize).max(1));
        let small = pil::resize_lanczos(&img, sw, sh);
        let mut canvas = Img::new(w, h, 4, &[0, 0, 0, 0]);
        pil::paste(&mut canvas, &small, py_floor_div(w as i64 - sw as i64, 2), py_floor_div(h as i64 - sh as i64, 2));
        canvas
    }

    fn parchment(&self, w: usize, h: usize) -> Img {
        let tile = (|| -> Result<Img, String> {
            let raw = std::fs::read(self.root.join("game_data").join("romfs").join("ui").join("map").join("d001_001a_3d.pack")).map_err(|e| e.to_string())?;
            let p = crate::pack::Pack::parse(&raw)?;
            let e = p.entries.iter().find(|e| e.name.ends_with(".arc")).ok_or("no arc")?;
            let s = sarc::Sarc::parse(p.data(e))?;
            let n = s.nodes.iter().find(|n| n.name == "timg/dungeon_background-0.bflim").ok_or("no tile")?;
            let (rgba, i) = bflim::decode(s.data(n))?;
            Ok(Img::rgba(i.width as usize, i.height as usize, rgba))
        })();
        let Ok(tile) = tile else { return Img::new(w, h, 4, &[214, 196, 156, 255]) };
        let mut canvas = Img::new(w, h, 4, &[0, 0, 0, 0]);
        let mut y = 0;
        while y < h {
            let mut x = 0;
            while x < w {
                pil::paste(&mut canvas, &tile, x as i64, y as i64);
                x += tile.w.max(1);
            }
            y += tile.h.max(1);
        }
        canvas
    }

    fn open_png(p: &Path) -> R<Img> {
        let (w, h, px) = tw::read_png_rgba(p).map_err(Exit::Err)?;
        Ok(Img::rgba(w, h, px))
    }

    #[allow(clippy::too_many_arguments)]
    fn set_picture(&self, level: &str, png: &Path, m: &Path, scale: Option<f64>, center: Option<Vec<Py>>, source: &str, mode: &str, opts: MapOpts) -> R<Py> {
        if mode != "3d" {
            return self.set_picture_2d(level, png, m, source);
        }
        let work = self.state_dir().join(level);
        mkdirs(&work)?;
        let arc = self.load_arc(level, &self.no_mod(), "3d")?;
        let bflyt_name = layout_member(&arc, level)?;
        let mut doc = layout::parse_bflyt(arc.member(&bflyt_name)?).map_err(Exit::Err)?;
        let pick = pick_picture(level, &doc, &arc)?;
        let tex_name = format!("timg/{}", pick.texture);
        let orig_tex = arc.member(&tex_name)?.to_vec();
        let info = info_of(&orig_tex)?;
        let (w, h) = (info.width as usize, info.height as usize);
        let scale = match scale {
            Some(s) => s,
            None => truthy_f(self.get_scale(level, m)?).or(truthy_f(self.retail_scale(level)?)).unwrap_or(3.0),
        };
        let center: Vec<Py> = match center {
            Some(c) => c,
            None => match self.read_state(level, "3d").get("center") {
                Some(c) if lt::truthy(c) => c.as_list().map(<[Py]>::to_vec).ok_or_else(|| Exit::Err("center".into()))?,
                _ => vec![Py::Float(0.0), Py::Float(0.0)],
            },
        };
        let cf = |i: usize| center.get(i).and_then(Py::as_float).ok_or_else(|| Exit::Err("center".into()));
        let (cx, cy) = (cf(0)? * scale, -cf(1)? * scale);
        let mut img = Self::fit(Self::open_png(png)?, w, h);
        if ["ETC1", "RGB565", "RGB8"].contains(&info.format_name.as_str()) {
            let mut bg = self.parchment(w, h);
            pil::alpha_composite(&mut bg, &img);
            img = bg;
        }
        let new_tex = tw::encode_bflim(&img.px, w, h, &tw::TexInfo::from(&info), Some(&orig_tex)).map_err(Exit::Err)?;
        let full_uv = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        let (wf, hf) = (w as f64, h as f64);
        let panes = analyse(&doc)?;
        let mut set = |name: &str, f: PaneFields| layout::set_pane_fields(&mut doc, name, &f).map_err(Exit::Err);
        if pick.shape == "simple" {
            set(&pick.pic, PaneFields { translate: Some([cx, cy, 0.0]), size: Some([wf, hf]), visible: Some(true), uvs: Some(full_uv), ..Default::default() })?;
        } else {
            for p in &panes {
                let keep = p.name == pick.pic
                    || Some(&p.name) == pick.holder.as_ref()
                    || (opts.keep_areas && p.name.starts_with("area"));
                if !keep && HIDE_PREFIXES.iter().any(|x| p.name.starts_with(x)) {
                    set(&p.name, PaneFields { visible: Some(false), ..Default::default() })?;
                }
            }
            if let Some(holder) = &pick.holder {
                let new_name = (holder == "mask_1").then_some(FULL_NAME);
                set(holder, PaneFields { translate: Some([cx, cy, 0.0]), size: Some([wf, hf]), visible: Some(true), new_name, ..Default::default() })?;
                set(&pick.pic, PaneFields { translate: Some([0.0, 0.0, 0.0]), size: Some([wf, hf]), visible: Some(true), uvs: Some(full_uv), ..Default::default() })?;
            } else {
                set(&pick.pic, PaneFields { translate: Some([cx, cy, 0.0]), size: Some([wf, hf]), visible: Some(true), uvs: Some(full_uv), ..Default::default() })?;
            }
            if panes.iter().any(|p| p.name == "mask_1") && pick.holder.as_deref() != Some("mask_1") {
                set("mask_1", PaneFields { new_name: Some(FULL_NAME), visible: Some(false), ..Default::default() })?;
            }
            if panes.iter().any(|p| p.name == "dungeon_background") {
                let s = [(1024usize.max(w * 2)) as f64, (1024usize.max(h * 2)) as f64];
                set("dungeon_background", PaneFields { translate: Some([cx, cy, 0.0]), size: Some(s), ..Default::default() })?;
            }
        }
        if panes.iter().any(|p| p.name == "Bounding_00") {
            let s = opts.bounds_size.unwrap_or([(w.max(320)) as f64, (h.max(240)) as f64]);
            let t = [cx + opts.bounds_offset[0], cy + opts.bounds_offset[1], 0.0];
            set("Bounding_00", PaneFields { translate: Some(t), size: Some(s), ..Default::default() })?;
        }
        let (bflyt, _warnings) = layout::build_bflyt(&mut doc).map_err(Exit::Err)?;
        let new_arc = sarc::build_sarc(&arc.raw, &[(tex_name.as_str(), &new_tex[..]), (bflyt_name.as_str(), &bflyt[..])]).map_err(Exit::Err)?;
        let arc_path = work.join(&arc.name);
        write(&arc_path, &new_arc)?;
        crate::modfs::stage_member(self.root, &map_pack_rel(level, "3d"), &arc.name, &new_arc, m, Some(&work.join("staged"))).map_err(Exit::Err)?;
        self.write_scale(level, scale, m, &work)?;
        let picture = work.join("picture.png");
        save_png(&picture, &img)?;
        let mut state = Py::dict();
        state.set("scale", scale).set("center", Py::List(center.clone())).set("source", source).set("width", w).set("height", h);
        if let Some(bs) = opts.bounds_size {
            state.set("bounds_size", vec![bs[0], bs[1]]);
        }
        if opts.bounds_offset != [0.0, 0.0] {
            state.set("bounds_offset", vec![opts.bounds_offset[0], opts.bounds_offset[1]]);
        }
        if opts.keep_areas {
            state.set("keep_areas", true);
        }
        lt::write_text(&self.state_path(level, "3d"), &json::dumps_compact(&state, true))?;
        let mut out = Py::dict();
        out.set("level", level).set("shape", pick.shape).set("texture", pick.texture.as_str()).set("width", w).set("height", h);
        out.set("scale", scale).set("center", Py::List(center)).set("picture", pstr(&picture)).set("source", source);
        Ok(out)
    }

    fn set_picture_2d(&self, level: &str, png: &Path, m: &Path, source: &str) -> R<Py> {
        let work = self.state_dir().join(format!("{level}_2d"));
        mkdirs(&work)?;
        let arc = self.load_arc(level, &self.no_mod(), "2d")?;
        let doc = layout::parse_bflyt(arc.member(&layout_member(&arc, level)?)?).map_err(Exit::Err)?;
        let pick = pick_picture(level, &doc, &arc)?;
        let tex_name = format!("timg/{}", pick.texture);
        let orig_tex = arc.member(&tex_name)?.to_vec();
        let info = info_of(&orig_tex)?;
        let (w, h) = (info.width as usize, info.height as usize);
        let mut img = Self::fit(Self::open_png(png)?, w, h);
        if ["ETC1", "RGB565", "RGB8"].contains(&info.format_name.as_str()) {
            let mut bg = Img::new(w, h, 4, &[0, 0, 0, 255]);
            pil::alpha_composite(&mut bg, &img);
            img = bg;
        }
        let new_tex = tw::encode_bflim(&img.px, w, h, &tw::TexInfo::from(&info), Some(&orig_tex)).map_err(Exit::Err)?;
        let arc_path = work.join(&arc.name);
        let built = sarc::build_sarc(&arc.raw, &[(tex_name.as_str(), &new_tex[..])]).map_err(Exit::Err)?;
        write(&arc_path, &built)?;
        crate::modfs::stage_member(self.root, &map_pack_rel(level, "2d"), &arc.name, &built, m, Some(&work.join("staged"))).map_err(Exit::Err)?;
        let picture = work.join("picture.png");
        save_png(&picture, &img)?;
        let mut state = Py::dict();
        state.set("source", source).set("width", w).set("height", h);
        lt::write_text(&self.state_path(level, "2d"), &json::dumps_compact(&state, true))?;
        let mut out = Py::dict();
        out.set("level", level).set("mode", "2d").set("shape", pick.shape).set("texture", pick.texture.as_str()).set("width", w).set("height", h);
        out.set("picture", pstr(&picture)).set("source", source);
        Ok(out)
    }

    fn reset(&self, level: &str, m: &Path, mode: &str) -> R<Py> {
        let p = m.join("romfs").join(map_pack_rel(level, mode));
        let removed = p.is_file();
        if removed {
            std::fs::remove_file(&p).map_err(|e| Exit::Err(lt::os_error(&e, &p)))?;
        }
        let mut out = Py::dict();
        out.set("level", level);
        let sp = self.state_path(level, mode);
        if mode != "3d" {
            if sp.is_file() {
                std::fs::remove_file(&sp).map_err(|e| Exit::Err(lt::os_error(&e, &sp)))?;
            }
            out.set("mode", mode).set("removed", removed);
            return Ok(out);
        }
        let rs = self.retail_scale(level)?;
        if let Some(r) = rs
            && self.get_scale(level, m)? != Some(r) {
                let work = self.state_dir().join(level);
                mkdirs(&work)?;
                self.write_scale(level, r, m, &work)?;
            }
        if sp.is_file() {
            std::fs::remove_file(&sp).map_err(|e| Exit::Err(lt::os_error(&e, &sp)))?;
        }
        out.set("removed", removed).set("scale", opt_f(rs));
        Ok(out)
    }
}

fn py_floor_div(a: i64, b: i64) -> i64 {
    a.div_euclid(b)
}

// ---------------------------------------------------------------------------------------------- generate

type P3 = [f64; 3];

struct Mark {
    x: f64,
    z: f64,
    sx: f64,
    sz: f64,
    yaw: f64,
}

impl Ctx<'_> {
    /// (floor triangles, wall triangles) of the hero collision.
    fn collision_triangles(&self, level: &str) -> R<(Vec<[P3; 3]>, Vec<[P3; 3]>)> {
        let bg = crate::level_write::bg_name(self.root, level);
        let (mut out, mut walls) = (vec![], vec![]);
        for s in rcb_sections(&base_rcb(self.root, &bg, "chit")?)? {
            let v = &s.vertices;
            for t in &s.triangles {
                let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
                if a.max(b).max(c) >= v.len() {
                    continue;
                }
                let (p, q, r) = (v[a], v[b], v[c]);
                let (ux, uy, uz) = (q[0] - p[0], q[1] - p[1], q[2] - p[2]);
                let (vx, vy, vz) = (r[0] - p[0], r[1] - p[1], r[2] - p[2]);
                let (nx, ny, nz) = (uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx);
                let ln = (nx * nx + ny * ny + nz * nz).sqrt();
                if ln > 1e-9 && ny / ln > 0.7 {
                    out.push([p, q, r]);
                } else if ln > 1e-9 && (ny / ln).abs() < 0.35 {
                    walls.push([p, q, r]);
                }
            }
        }
        Ok((out, walls))
    }

    fn level_marks(&self, level: &str) -> Vec<Mark> {
        let dir = self.root.join("game_assets").join("maps").join(level);
        let objs = match json::load_file(&dir.join("scene.json")) {
            Ok(d) => d.get("objects").and_then(Py::as_list).map(<[Py]>::to_vec).unwrap_or_default(),
            Err(_) => return vec![],
        };
        let raw = std::fs::read(dir.join("level3d.source.bxon")).unwrap_or_default();
        let mut out = vec![];
        for o in &objs {
            let Some(pos) = o.get("position").filter(|p| lt::truthy(p)).and_then(Py::as_list) else { continue };
            if o.get("kind").and_then(Py::as_str) != Some("exit") {
                continue;
            }
            let f = |i: usize| pos.get(i).and_then(Py::as_float).unwrap_or(0.0);
            let mut m = Mark { x: f(0), z: f(2), sx: 2.0, sz: 1.0, yaw: 0.0 };
            let box_ = o.get("field_offsets").and_then(|f| f.get("position")).filter(|b| lt::truthy(b)).and_then(Py::as_list);
            if let (Some(b), false) = (box_, raw.is_empty())
                && let Some(at) = b.first().and_then(Py::as_str).and_then(crate::bxon::py_int16) {
                    let at = at as usize;
                    if at + 0x3C <= raw.len() {
                        let fl = |o: usize| f32::from_le_bytes(raw[o..o + 4].try_into().unwrap()) as f64;
                        let (sx, sz) = (fl(at + 0x30), fl(at + 0x38));
                        if 0.0 < sx && sx < 100.0 && 0.0 < sz && sz < 100.0 {
                            m.sx = sx;
                            m.sz = sz;
                            m.yaw = fl(at + 0x1C);
                        }
                    }
                }
            out.push(m);
        }
        out
    }

    /// `render`: top-down picture of the walkable floor (image, scale px/unit, world centre).
    fn render(&self, level: &str, w: usize, h: usize, marks: bool, max_scale: f64) -> R<(Img, f64, (f64, f64))> {
        let (tris, walls) = self.collision_triangles(level)?;
        if tris.is_empty() {
            return Err(Exit::Sys(format!("{level}: the hero collision has no floor")));
        }
        let (mut x0, mut x1, mut z0, mut z1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        let mut first = true;
        for t in &tris {
            for p in t {
                if first {
                    (x0, x1, z0, z1) = (p[0], p[0], p[2], p[2]);
                    first = false;
                }
                if p[0] < x0 {
                    x0 = p[0];
                }
                if p[0] > x1 {
                    x1 = p[0];
                }
                if p[2] < z0 {
                    z0 = p[2];
                }
                if p[2] > z1 {
                    z1 = p[2];
                }
            }
        }
        let pad = 24.0;
        let pmax = |a: f64, b: f64| if b > a { b } else { a };
        let cands = [(w as f64 - 2.0 * pad) / pmax(x1 - x0, 1e-3), (h as f64 - 2.0 * pad) / pmax(z1 - z0, 1e-3), max_scale];
        let mut scale = cands[0];
        for c in &cands[1..] {
            if *c < scale {
                scale = *c;
            }
        }
        let center = ((x0 + x1) / 2.0, (z0 + z1) / 2.0);
        let ss = 2usize;
        let (bw, bh) = (w * ss, h * ss);
        let px = |x: f64, z: f64| (((w as f64) / 2.0 + (x - center.0) * scale) * ss as f64, ((h as f64) / 2.0 + (z - center.1) * scale) * ss as f64);
        let mean_y = |t: &[P3; 3]| py_sum(t.iter().map(|p| p[1])) / 3.0;
        let band = |t: &[P3; 3]| (mean_y(t) * 2.0).round_ties_even() / 2.0;
        let mut bands: Vec<f64> = tris.iter().map(band).collect();
        bands.sort_by(|a, b| a.partial_cmp(b).unwrap());
        bands.dedup_by(|a, b| a == b);
        let tone = |b: f64| -> f64 {
            let i = bands.iter().position(|x| *x == b).unwrap_or(0);
            i as f64 / ((bands.len() as i64 - 1).max(1)) as f64
        };
        let mut floor = Img::new(bw, bh, 4, &[0, 0, 0, 0]);
        let mut mask = Img::new(bw, bh, 1, &[0]);
        let mut order: Vec<&[P3; 3]> = tris.iter().collect();
        order.sort_by(|a, b| mean_y(a).partial_cmp(&mean_y(b)).unwrap_or(std::cmp::Ordering::Equal));
        for t in order {
            let k = tone(band(t));
            let col = [(220.0 + 14.0 * k) as u8, (168.0 + 16.0 * k) as u8, (70.0 + 16.0 * k) as u8, 255];
            let poly: Vec<(f64, f64)> = t.iter().map(|p| px(p[0], p[2])).collect();
            pil::polygon(&mut floor, &poly, &col);
            pil::polygon(&mut mask, &poly, &[255]);
        }
        let grow = pil::max_filter(&mask, 7);
        let mut edge = pil::subtract(&grow, &mask);
        let halo = pil::gaussian_blur(&pil::max_filter(&mask, 25), 8.0);
        let mut out = Img::new(bw, bh, 4, &[0, 0, 0, 0]);
        let mut shadow = Img::new(bw, bh, 4, &[204, 138, 39, 0]);
        pil::putalpha(&mut shadow, &pil::point(&halo, |v| (v as u32 * 230 / 255) as u8));
        pil::alpha_composite(&mut out, &shadow);
        pil::alpha_composite(&mut out, &floor);
        let mut wall_mask = Img::new(bw, bh, 1, &[0]);
        let mut floor_y: Vec<f64> = tris.iter().map(band).collect();
        floor_y.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let near_floor = |y: f64| {
            let i = floor_y.partition_point(|v| *v < y - 0.3);
            i < floor_y.len() && floor_y[i] <= y + 2.5
        };
        for t in &walls {
            let ymin = {
                let m = if t[1][1] < t[0][1] { t[1][1] } else { t[0][1] };
                if t[2][1] < m { t[2][1] } else { m }
            };
            if !near_floor(ymin) {
                continue;
            }
            let mut pts: Vec<(f64, f64)> = t.iter().map(|p| px(p[0], p[2])).collect();
            pts.push(pts[0]);
            pil::lines(&mut wall_mask, &pts, &[255], 2.max(ss as i32 + 1));
        }
        let wall_mask = pil::multiply(&wall_mask, &grow);
        edge = pil::lighter(&edge, &wall_mask);
        let mut ink = Img::new(bw, bh, 4, &[150, 88, 22, 255]);
        pil::putalpha(&mut ink, &edge);
        pil::alpha_composite(&mut out, &ink);
        if marks {
            for m in self.level_marks(level) {
                let (x, y) = px(m.x, m.z);
                let along_x = m.sx >= m.sz;
                let longer = if m.sz > m.sx { m.sz } else { m.sx };
                let v = 0.5 * longer * scale;
                let length = (if 6.0 > (if 14.0 < v { 14.0 } else { v }) { 6.0 } else if 14.0 < v { 14.0 } else { v }) * ss as f64;
                let thick = 3.0 * ss as f64;
                let (hx, hy) = if along_x { (length / 2.0, thick / 2.0) } else { (thick / 2.0, length / 2.0) };
                let (c, s) = (m.yaw.cos(), m.yaw.sin());
                let corners: Vec<(f64, f64)> =
                    [(-hx, -hy), (hx, -hy), (hx, hy), (-hx, hy)].iter().map(|&(cx, cy)| (x + cx * c - cy * s, y + cx * s + cy * c)).collect();
                pil::polygon(&mut out, &corners, &[0, 255, 0, 255]);
            }
        }
        Ok((pil::resize_lanczos(&out, w, h), scale, center))
    }

    fn generate(&self, level: &str, m: &Path, marks: bool, preview: Option<(PathBuf, String)>, dry_run: bool, opts: MapOpts) -> R<Py> {
        let arc = self.load_arc(level, &self.no_mod(), "3d")?;
        let doc = layout::parse_bflyt(arc.member(&layout_member(&arc, level)?)?).map_err(Exit::Err)?;
        let pick = pick_picture(level, &doc, &arc)?;
        let info = info_of(arc.member(&format!("timg/{}", pick.texture))?)?;
        let max_scale = truthy_f(self.retail_scale(level)?).unwrap_or(4.0);
        let (img, scale, center) = self.render(level, info.width as usize, info.height as usize, marks, max_scale)?;
        let work = self.state_dir().join(level);
        mkdirs(&work)?;
        let (png, png_text) = match preview {
            Some(p) => p,
            None => {
                // a fresh name each run: a picture viewer that still has the last one open must not block the next
                if let Ok(rd) = std::fs::read_dir(&work) {
                    for e in rd.flatten() {
                        let n = e.file_name().to_string_lossy().to_lowercase();
                        if n.starts_with("generated_") && n.ends_with(".png") {
                            let _ = std::fs::remove_file(e.path());
                        }
                    }
                }
                let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                let p = work.join(format!("generated_{ms}.png"));
                let t = pstr(&p);
                (p, t)
            }
        };
        save_png(&png, &img)?;
        if dry_run {
            let mut r = Py::dict();
            r.set("level", level).set("png", png_text).set("scale", scale).set("center", vec![center.0, center.1]);
            r.set("width", info.width).set("height", info.height).set("written", false);
            return Ok(r);
        }
        let mut out = self.set_picture(level, &png, m, Some(scale), Some(vec![Py::Float(center.0), Py::Float(center.1)]), "generated", "3d", opts)?;
        out.set("png", png_text).set("written", true);
        Ok(out)
    }
}

/// `python -m tools.level_map_image get|set|generate|reset LEVEL ...`
pub fn cmd(root: &Path, args: &[String]) -> R<String> {
    let a = Args::parse(
        args,
        &[
            ("--mod", 1),
            ("--png", 1),
            ("--scale", 1),
            ("--center", 2),
            ("--bounds-size", 2),
            ("--bounds-offset", 2),
            ("--preview", 1),
            ("--mode", 1),
        ],
        &["--no-marks", "--dry-run", "--keep-areas"],
    )?;
    let cmd = a.choice(0, "cmd", &["get", "set", "generate", "reset"])?;
    let level = a.pos.get(1).cloned().ok_or_else(|| Exit::Usage("the following arguments are required: level".into()))?;
    if a.pos.len() > 2 {
        return Err(Exit::Usage(format!("unrecognized arguments: {}", a.pos[2..].join(" "))));
    }
    let mode = a.opt("--mode").unwrap_or("3d").to_string();
    if mode != "3d" && mode != "2d" {
        return Err(Exit::Usage(format!("argument --mode: invalid choice: '{mode}' (choose from '3d', '2d')")));
    }
    let scale = a.float("--scale")?;
    let center = a.floats("--center")?;
    let bounds_size = a.floats("--bounds-size")?.map(|v| [v[0].max(1.0), v[1].max(1.0)]);
    let bounds_offset = a.floats("--bounds-offset")?.map(|v| [v[0], v[1]]).unwrap_or([0.0, 0.0]);
    let opts = MapOpts { bounds_size, bounds_offset, keep_areas: a.flag("--keep-areas") };
    let m = a.path(root, "--mod").unwrap_or_else(|| root.join("mod"));
    let path_arg = |k: &str| a.opt(k).map(|v| (abs(root, v), pstr(Path::new(v))));
    let c = Ctx { root };
    if mode == "2d" && cmd == "generate" {
        return Err(Exit::Sys("generate is 3D only (the 2D map transform is not decoded); use set --mode 2d --png".into()));
    }
    let out = match cmd.as_str() {
        "get" => {
            let png = path_arg("--png");
            c.get(&level, &m, png.as_ref().map(|(p, t)| (p.as_path(), t.clone())), &mode)?
        }
        "set" => {
            let Some((png, _)) = path_arg("--png") else { return Err(Exit::Sys("set needs --png".into())) };
            c.set_picture(&level, &png, &m, scale, center.map(|v| v.into_iter().map(Py::Float).collect()), "import", &mode, opts)?
        }
        "generate" => c.generate(&level, &m, !a.flag("--no-marks"), path_arg("--preview"), a.flag("--dry-run"), opts)?,
        _ => c.reset(&level, &m, &mode)?,
    };
    Ok(json::dumps_compact(&out, false) + "\n")
}
