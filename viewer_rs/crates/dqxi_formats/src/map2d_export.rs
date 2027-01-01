//! The 2D-mode maps for the Level Editor's 2D view: the port of `tools/map2d.py export` and `only2d`.
//!
//! Formats (CHIP container, level2d records, walk grids) are described in `tools/map2d.py`. Outputs:
//!
//! * `game_assets/textures/2d_maps/<level>_<time>.png` (+ `.meta.json`): rendered maps
//! * `game_assets/maps2d/<level>/`: `chipmap.json`, `indices.bin`, `rgb_<time>.png`, `rgba_<time>.png` (tile editor)
//! * `game_assets/maps/<level>/scene2d.json`: 2D objects and walk grids
//! * `game_assets/maps/sprites2d.json`: region -> actor id -> sprite name, first animation frame per sheet
//! * `game_assets/maps/only2d.json`: levels that exist only in 2D mode
//!
//! JSON outputs are byte-identical to the Python tool's, images pixel-identical.

use crate::paths::Shown;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::extract::write_text;
use crate::json::{dumps_compact, dumps_tight, dumps_with_indent, load_file, Py};

type R<T> = Result<T, String>;

const TIMES: [&str; 4] = ["daytime", "evening", "night", "morning"];
const ACTOR_ARRAYS: [&str; 2] = ["+0xD8", "+0xF8"];
const DOOR_ARRAYS: [&str; 3] = ["+0x128", "+0x130", "+0x138"];

/// array -> (record size, label, sprite-type offset, x offset, y offset, drop-row offset)
const GIMMICKS: [(&str, usize, &str, Option<usize>, usize, usize, Option<usize>); 13] = [
    ("+0x110", 28, "Treasure chest", Some(0x0A), 0x0E, 0x10, Some(0x0C)),
    ("+0x120", 28, "Pot", Some(0x0A), 0x0C, 0x0E, Some(0x12)),
    ("+0x128", 48, "Door", Some(0x1A), 0x1C, 0x1E, None),
    ("+0x130", 48, "Double door", Some(0x1A), 0x1C, 0x1E, None),
    ("+0x138", 48, "Gate", Some(0x1A), 0x1C, 0x1E, None),
    ("+0x140", 28, "Dresser", Some(0x0A), 0x0E, 0x10, Some(0x0C)),
    ("+0x148", 28, "Wardrobe", Some(0x0A), 0x0E, 0x10, Some(0x0C)),
    ("+0x150", 28, "Drawer", Some(0x0A), 0x0E, 0x10, Some(0x0C)),
    ("+0x158", 36, "Signboard", Some(0x12), 0x14, 0x16, None),
    ("+0x160", 28, "Object", Some(0x0A), 0x0C, 0x0E, None),
    ("+0x168", 28, "Sparkly spot", None, 0x0A, 0x0C, None),
    ("+0x170", 36, "Bookshelf", None, 0x14, 0x16, None),
    ("+0x280", 40, "Tockle spot", None, 0x12, 0x14, None),
];

fn party_name(id: u8) -> String {
    match id {
        1 => "Erik".into(),
        2 => "Veronica".into(),
        3 => "Serena".into(),
        4 => "Sylvando".into(),
        5 => "Jade".into(),
        6 => "Rab".into(),
        7 => "Hendrik".into(),
        27 => "Serena (story variant)".into(),
        n => format!("Party member {n}"),
    }
}

fn object_name(stem: &str) -> Option<&'static str> {
    match stem {
        "g0055" => Some("Book"),
        "g0050" => Some("Signboard"),
        "g0561" => Some("Ornate chest"),
        _ => None,
    }
}

/// Readable names of the light and effect sheets (`map2d.EFFECT_NAMES`).
fn effect_name(stem: &str) -> Option<&'static str> {
    Some(match stem {
        "g0800" | "g0806" | "g0811" | "g0812" => "Lamp glow",
        "g0801" | "g0813" => "Small glow",
        "g0803" | "g0814" | "g0841" | "g0842" => "Window glow",
        "g0804" | "g0805" => "Smoke puffs",
        "g0808" | "g0809" => "Water shimmer",
        "g0810" => "Falling water",
        "g0815" => "Red glow",
        "g0816" => "Statue glow",
        "g0817" => "Windmill",
        "g0818" => "Smoke column",
        "g0819" => "Dust clouds",
        "g0820" => "Window light",
        "g0821" => "Stained glass",
        "g0823" | "g0824" | "g0831" => "Rift spark",
        "g0825" | "g0826" | "g0829" => "Dark fissure",
        "g0827" | "g0828" | "g0830" => "Dark fissures",
        "g0832" => "Light orb",
        "g0833" | "g0834" => "Glowing eyes",
        "g0835" | "g0836" => "Mist",
        "g0837" | "g0859" => "Light beam",
        "g0838" => "Darkness",
        "g0839" => "Tall light rays",
        "g0840" => "Sun glow",
        "g0843" | "g0844" => "Grated window light",
        "g0845" | "g0860" | "g0861" => "Colour wash",
        "g0849" | "g0850" | "g0854" => "Light rays",
        "g0851" | "g0852" | "g0853" => "Glow shaft",
        "g0855" => "Diagonal light beam",
        "g0856" => "Clouds",
        "g0857" => "Gears",
        _ => return None,
    })
}

struct Paths {
    data: PathBuf,
    bg: PathBuf,
    models2d: PathBuf,
    out_maps: PathBuf,
    scenes: PathBuf,
    out_tiles: PathBuf,
    sprites: PathBuf,
}

impl Paths {
    fn new(root: &Path) -> Paths {
        let data = root.join("game_data").join("packs");
        Paths {
            bg: data.join("2d").join("bg"),
            models2d: data.join("2d").join("model"),
            data,
            out_maps: root.join("game_assets").join("textures").join("2d_maps"),
            scenes: root.join("game_assets").join("maps"),
            out_tiles: root.join("game_assets").join("maps2d"),
            sprites: root.join("game_assets").join("textures").join("2d_sprites"),
        }
    }
}

fn rd16(d: &[u8], at: usize) -> R<u16> {
    d.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or_else(|| "unpack_from out of range".into())
}

fn rd32(d: &[u8], at: usize) -> R<u32> {
    d.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| "unpack_from out of range".into())
}

fn names_sorted(dir: &Path, keep: impl Fn(&Path) -> bool) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| keep(&e.path()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort_by_key(|s| s.to_lowercase());
    v
}

// ------------------------------------------------------------------------------------------ CHIP container

/// `chp_sections`: name -> (payload offset, payload size); BlockData children as "BlockData00/<name>".
fn chp_sections(d: &[u8]) -> R<Vec<(String, (usize, usize))>> {
    let mut out: Vec<(String, (usize, usize))> = Vec::new();
    let mut put = |k: String, v: (usize, usize)| match out.iter_mut().find(|(n, _)| *n == k) {
        Some((_, old)) => *old = v,
        None => out.push((k, v)),
    };
    let header = |at: usize| -> R<(usize, usize, String)> {
        let hs = rd16(d, at)? as usize;
        let ps = rd32(d, at + 4)? as usize;
        let raw = d.get(at + 8..(at + 0x28).min(d.len())).unwrap_or(&[]);
        let raw = &raw[..raw.iter().position(|&b| b == 0).unwrap_or(raw.len())];
        Ok((hs, ps, raw.iter().map(|&b| if b < 0x80 { b as char } else { '\u{FFFD}' }).collect()))
    };
    let count = rd16(d, 0xC)? as usize;
    for i in 0..count {
        let at = rd32(d, 0x18 + 4 * i)? as usize;
        let (hs, ps, name) = header(at)?;
        put(name.clone(), (at + hs, ps));
        if name.starts_with("BlockData") {
            let base = at + hs;
            let sub = rd16(d, base + 0xC)? as usize;
            for k in 0..sub {
                let rel = rd32(d, base + 0x18 + 4 * k)? as usize;
                let (h2, p2, n2) = header(base + rel)?;
                put(format!("{name}/{n2}"), (base + rel + h2, p2));
            }
        }
    }
    Ok(out)
}

/// `map2d.chip_anims`: the tile animations of a .chp and the draw depth of the characters per walkable level.
fn chip_anims(d: &[u8]) -> R<(Py, Py)> {
    let s = chp_sections(d)?;
    let mut anims = Vec::new();
    if let (Ok((ao, asz)), Ok((data, dsz))) = (section(&s, "AnimRGBA"), section(&s, "AnimData")) {
        for at in (0..asz / 8).map(|k| ao + 8 * k) {
            let (len, first, count) = (rd16(d, at)?, rd16(d, at + 2)? as usize, rd16(d, at + 4)? as usize);
            let mut frames = Vec::new();
            for o in (first..first + count).filter(|f| 8 * f + 8 <= dsz).map(|f| data + 8 * f) {
                frames.push(Py::from(vec![rd16(d, o)?, rd16(d, o + 2)?, rd16(d, o + 4)? >> 8]));
            }
            let mut a = Py::dict();
            a.set("len", len).set("frames", Py::List(frames));
            anims.push(a);
        }
    }
    let depth = section(&s, "CharacterDepth").ok().and_then(|(o, n)| d.get(o..o + n)).unwrap_or(&[]);
    Ok((Py::List(anims), Py::List(depth.iter().map(|b| Py::Int(*b as i64)).collect())))
}

fn section(s: &[(String, (usize, usize))], key: &str) -> R<(usize, usize)> {
    s.iter().find(|(k, _)| k == key).map(|(_, v)| *v).ok_or_else(|| format!("KeyError: '{key}'"))
}

struct ChipMap {
    width: u16,
    height: u16,
    base_x: usize,
    base_y: usize,
    base_cols: usize,
    base_rows: usize,
    ov_x: usize,
    ov_y: usize,
    ov_cols: usize,
    ov_rows: usize,
    chips: Vec<[u8; 6]>,
    ids: Vec<u16>,
    base_layers: Vec<(usize, usize)>,
    overlays: Vec<(usize, usize)>,
    layer_starts: Vec<(&'static str, usize)>,
    chunks: usize,
}

impl ChipMap {
    fn new(data: &[u8], s: &[(String, (usize, usize))], block: &str) -> R<ChipMap> {
        let (bi, _) = section(s, &format!("{block}/BlockInfo"))?;
        let mut w = [0usize; 24];
        for (i, x) in w.iter_mut().enumerate() {
            *x = rd16(data, bi + 2 * i)? as usize;
        }
        let (co, cn) = section(s, &format!("{block}/ChipInfos"))?;
        let chips = (0..cn / 6)
            .map(|i| {
                let mut c = [0u8; 6];
                // a short slice (past the file end) is padded like the Python bytes slice would be short
                for (k, b) in c.iter_mut().enumerate() {
                    *b = data.get(co + 6 * i + k).copied().unwrap_or(0);
                }
                c
            })
            .collect();
        let (io, isz) = section(s, &format!("{block}/Indices"))?;
        let ids: Vec<u16> = (0..isz / 2).map(|i| rd16(data, io + 2 * i)).collect::<R<_>>()?;
        let base_rows = (w[18] as i64 - w[14] as i64 + 1).max(0) as usize;
        let ov_rows = (w[19] as i64 - w[15] as i64 + 1).max(0) as usize;
        let (base_cols, ov_cols) = (w[20], w[21]);
        let base = base_cols * base_rows;
        let size = ov_cols * ov_rows;
        let (lo, lsz) = section(s, &format!("{block}/Layers"))?;
        let mut starts: Vec<usize> = Vec::new();
        for i in 0..lsz / 4 {
            let o = rd32(data, lo + 4 * i)? as usize;
            if o >= ids.len() || starts.last().is_some_and(|&l| o <= l) {
                break;
            }
            starts.push(o);
        }
        if starts.first() != Some(&0) {
            starts = vec![0, base];
        }
        let mut cm = ChipMap {
            width: w[2] as u16,
            height: w[3] as u16,
            base_x: w[12],
            base_y: w[14],
            base_cols,
            base_rows,
            ov_x: w[13],
            ov_y: w[15],
            ov_cols,
            ov_rows,
            chips,
            base_layers: Vec::new(),
            overlays: Vec::new(),
            layer_starts: Vec::new(),
            ids,
            chunks: 1,
        };
        let n = cm.ids.len();
        let mut ends: Vec<usize> = starts[1..].to_vec();
        ends.push(n);
        for (&a0, &b) in starts.iter().zip(&ends) {
            let mut a = a0 as i64;
            let b = b as i64;
            let (base, size) = (base as i64, size as i64);
            if cm.overlays.is_empty() && b - a >= base && (b - a == base || (size != 0 && (b - a - base) % size == 0)) {
                cm.base_layers.push(slice(a, base, n));
                cm.layer_starts.push(("base", a as usize));
                a += base;
            }
            while size != 0 && b - a >= size {
                cm.overlays.push(slice(a, size, n));
                cm.layer_starts.push(("overlay", a as usize));
                a += size;
            }
        }
        if cm.base_layers.is_empty() {
            cm.base_layers = vec![slice(0, base as i64, n)];
            cm.layer_starts.insert(0, ("base", 0));
        }
        Ok(cm)
    }

    fn info(&self) -> Py {
        let mut d = Py::dict();
        d.set("width", self.width)
            .set("height", self.height)
            .set("base_grid", vec![self.base_x, self.base_y, self.base_cols, self.base_rows, 16])
            .set("overlay_grid", vec![self.ov_x, self.ov_y, self.ov_cols, self.ov_rows, 8])
            .set("overlay_layers", self.overlays.len())
            .set("chips", self.chips.len())
            .set("chunks", self.chunks);
        d
    }
}

/// `ids[a:a + len]` as (start, length) clipped to `n` ids.
/// Index ranges (start, end) in `BlockData00/Indices` of the base (16 px, rgb sheet) layers of a .chp. Retail maps
/// put animated chips only on overlay layers (0 base-layer uses in 178 maps); see `level_write::apply_chp`.
pub fn base_layer_ranges(raw: &[u8]) -> R<Vec<(usize, usize)>> {
    let s = chp_sections(raw)?;
    let cm = ChipMap::new(raw, &s, "BlockData00")?;
    Ok(cm.base_layers.iter().map(|&(a, n)| (a, a + n)).collect())
}

fn slice(a: i64, len: i64, n: usize) -> (usize, usize) {
    let a = a.clamp(0, n as i64) as usize;
    let e = ((a as i64) + len.max(0)).min(n as i64) as usize;
    (a, e - a)
}

/// (BlockDataNN names, floor count, map size in px).
fn chp_blocks(data: &[u8], s: &[(String, (usize, usize))]) -> R<(Vec<String>, u16, (u16, u16))> {
    let mut blocks: Vec<(i64, String)> = s
        .iter()
        .filter(|(k, _)| k.starts_with("BlockData") && !k.contains('/'))
        .map(|(k, _)| Ok((k[9..].parse::<i64>().map_err(|_| format!("ValueError: block name {k}"))?, k.clone())))
        .collect::<R<_>>()?;
    blocks.sort_by_key(|(n, _)| *n);
    let (h, _) = section(s, "Header")?;
    Ok((blocks.into_iter().map(|(_, k)| k).collect(), rd16(data, h + 0x1C)?, (rd16(data, h + 0x18)?, rd16(data, h + 0x1A)?)))
}

// ------------------------------------------------------------------------------------------------ render

#[derive(Clone)]
struct Sheet {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

/// `transform(sheet.crop(...), flags)`: one tile, out-of-sheet pixels transparent black, in one of 8 orientations.
fn tile(sheet: &Sheet, e: &[u8; 6], n: usize) -> Vec<u8> {
    let (x0, y0) = (e[0] as usize * n, e[1] as usize * n);
    let get = |x: usize, y: usize| -> [u8; 4] {
        let (sx, sy) = (x0 + x, y0 + y);
        if sx < sheet.w && sy < sheet.h {
            let i = (sy * sheet.w + sx) * 4;
            sheet.px[i..i + 4].try_into().unwrap()
        } else {
            [0; 4]
        }
    };
    let m = n - 1;
    let mut out = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let (sx, sy) = match e[5] & 0x0E {
                2 => (m - y, x),     // ROTATE_90 (counter-clockwise)
                4 => (m - x, m - y), // ROTATE_180
                6 => (y, m - x),     // ROTATE_270
                8 => (m - x, y),     // FLIP_LEFT_RIGHT
                10 => (x, m - y),    // FLIP_TOP_BOTTOM
                12 => (y, x),        // TRANSPOSE
                14 => (m - y, m - x), // TRANSVERSE
                _ => (x, y),
            };
            out[(y * n + x) * 4..(y * n + x) * 4 + 4].copy_from_slice(&get(sx, sy));
        }
    }
    out
}

struct Canvas {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

impl Canvas {
    fn paste(&mut self, t: &[u8], n: usize, x: usize, y: usize) {
        for ty in 0..n {
            let dy = y + ty;
            if dy >= self.h {
                break;
            }
            for tx in 0..n {
                let dx = x + tx;
                if dx >= self.w {
                    break;
                }
                let d = (dy * self.w + dx) * 4;
                self.px[d..d + 4].copy_from_slice(&t[(ty * n + tx) * 4..(ty * n + tx) * 4 + 4]);
            }
        }
    }

    /// `img.alpha_composite(tile, (x, y))`.
    fn composite(&mut self, t: &[u8], n: usize, x: usize, y: usize) {
        const P: u32 = 7;
        let div = |a: u32| ((a >> 8) + a) >> 8;
        for ty in 0..n {
            let dy = y + ty;
            if dy >= self.h {
                break;
            }
            for tx in 0..n {
                let dx = x + tx;
                if dx >= self.w {
                    break;
                }
                let s = &t[(ty * n + tx) * 4..(ty * n + tx) * 4 + 4];
                let sa = s[3] as u32;
                if sa == 0 {
                    continue;
                }
                let d = &mut self.px[(dy * self.w + dx) * 4..(dy * self.w + dx) * 4 + 4];
                let blend = d[3] as u32 * (255 - sa);
                let outa255 = sa * 255 + blend;
                let coef1 = sa * 255 * 255 * (1 << P) / outa255;
                let coef2 = 255 * (1 << P) - coef1;
                for c in 0..3 {
                    let v = s[c] as u32 * coef1 + d[c] as u32 * coef2;
                    d[c] = (div(v + (0x80 << P)) >> P) as u8;
                }
                d[3] = div(outa255 + 0x80) as u8;
            }
        }
    }
}

fn sheets(p: &Paths, level: &str) -> R<HashMap<String, Sheet>> {
    let path = p.bg.join(level).join(format!("{level}.bch"));
    let data = fs::read(&path).map_err(|e| format!("FileNotFoundError: {}: {e}", path.shown()))?;
    let parser = crate::bch::BchParser::new(&data, None)?;
    Ok(parser.extract_textures()?.into_iter().map(|(n, im)| (n, Sheet { w: im.w, h: im.h, px: im.rgba })).collect())
}

/// `render(level, time, tex)`: the map image and its first block's ChipMap.
fn render(p: &Paths, level: &str, time: &str, tex: &HashMap<String, Sheet>) -> R<(Canvas, ChipMap)> {
    let raw = fs::read(p.bg.join(level).join(format!("{level}.chp"))).map_err(|e| format!("FileNotFoundError: {e}"))?;
    let s = chp_sections(&raw)?;
    let (blocks, floors, size) = chp_blocks(&raw, &s)?;
    let chunked = floors == 1 && blocks.len() > 1;
    let use_blocks: Vec<String> = if chunked { blocks.clone() } else { blocks.iter().take(1).cloned().collect() };
    let mut maps: Vec<ChipMap> = use_blocks.iter().map(|b| ChipMap::new(&raw, &s, b)).collect::<R<_>>()?;
    if maps.is_empty() {
        return Err("IndexError: list index out of range".into());
    }
    if chunked {
        maps[0].width = size.0;
        maps[0].height = size.1;
        maps[0].chunks = maps.len();
    }
    let mut rgb = tex.get(&format!("{level}_rgb_{time}"));
    let mut rgba = tex.get(&format!("{level}_rgba_{time}"));
    if rgb.is_none_or(|r| r.w <= 16) {
        rgb = tex.get(&format!("{level}_rgb_daytime"));
        rgba = tex.get(&format!("{level}_rgba_daytime"));
    }
    let (w, h) = (maps[0].width as usize, maps[0].height as usize);
    let mut img = Canvas { w, h, px: [0u8, 0, 0, 255].repeat(w * h) };
    for part in &maps {
        let mut cache: HashMap<(bool, u16), Vec<u8>> = HashMap::new();
        let mut get_tile = |sheet: &Sheet, overlay: bool, chip: u16, n: usize| -> Vec<u8> {
            cache
                .entry((overlay, chip))
                .or_insert_with(|| {
                    let e = part.chips.get(chip as usize).copied().unwrap_or([0; 6]);
                    tile(sheet, &e, n)
                })
                .clone()
        };
        if let Some(sheet) = rgb {
            for &(a, len) in &part.base_layers {
                for (i, &c) in part.ids[a..a + len].iter().enumerate() {
                    if c != 0xFFFF && part.base_cols > 0 {
                        let t = get_tile(sheet, false, c, 16);
                        img.paste(&t, 16, (part.base_x + i % part.base_cols) * 16, (part.base_y + i / part.base_cols) * 16);
                    }
                }
            }
        }
        if let Some(sheet) = rgba {
            for &(a, len) in &part.overlays {
                for (i, &c) in part.ids[a..a + len].iter().enumerate() {
                    if c != 0xFFFF {
                        let t = get_tile(sheet, true, c, 8);
                        img.composite(&t, 8, (part.ov_x + i % part.ov_cols) * 8, (part.ov_y + i / part.ov_cols) * 8);
                    }
                }
            }
        }
    }
    let cm = maps.swap_remove(0);
    Ok((img, cm))
}

fn save_png(path: &Path, w: usize, h: usize, px: &[u8]) -> R<()> {
    crate::png_out::write_rgba(path, w as u32, h as u32, px, &[])
}

/// One level's export: (times, info) or an error text; partial results survive an error like in Python.
struct LevelResult {
    level: String,
    times: Vec<String>,
    info: Option<Py>,
    error: Option<String>,
}

fn export_level(p: &Paths, level: &str) -> LevelResult {
    let mut r = LevelResult { level: level.to_string(), times: Vec::new(), info: None, error: None };
    let run = |r: &mut LevelResult| -> R<()> {
        let tex = sheets(p, level)?;
        let mut last: Option<ChipMap> = None;
        for time in TIMES {
            let sheet = tex.get(&format!("{level}_rgb_{time}"));
            if time != "daytime" && sheet.is_none_or(|s| s.w <= 16) {
                continue;
            }
            let (img, cm) = render(p, level, time, &tex)?;
            save_png(&p.out_maps.join(format!("{level}_{time}.png")), img.w, img.h, &img.px)?;
            let mut meta = Py::dict();
            meta.set("width", img.w).set("height", img.h).set("format_name", format!("2D map ({time})"));
            write_text(&p.out_maps.join(format!("{level}_{time}.meta.json")), &dumps_compact(&meta, true)).map_err(|e| e.to_string())?;
            r.times.push(time.to_string());
            r.info = Some(cm.info());
            let out = p.out_tiles.join(level);
            fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            for kind in ["rgb", "rgba"] {
                if let Some(src) = tex.get(&format!("{level}_{kind}_{time}")) {
                    save_png(&out.join(format!("{kind}_{time}.png")), src.w, src.h, &src.px)?;
                }
            }
            last = Some(cm);
        }
        let chunks = r.info.as_ref().and_then(|i| i.get("chunks")).and_then(Py::as_int).unwrap_or(1);
        if chunks > 1 {
            for stale in ["chipmap.json", "indices.bin"] {
                let _ = fs::remove_file(p.out_tiles.join(level).join(stale));
            }
        } else if let (Some(cm), true) = (last, r.info.is_some()) {
            let out = p.out_tiles.join(level);
            let bytes: Vec<u8> = cm.ids.iter().flat_map(|v| v.to_le_bytes()).collect();
            fs::write(out.join("indices.bin"), bytes).map_err(|e| e.to_string())?;
            let mut meta = Py::dict();
            meta.set("format", "DQXI_CHIPMAP")
                .set("level", level)
                .set("width", cm.width)
                .set("height", cm.height)
                .set("base", vec![cm.base_cols, cm.base_rows, cm.base_x, cm.base_y])
                .set("overlay", vec![cm.ov_x, cm.ov_y, cm.ov_cols, cm.ov_rows])
                .set(
                    "layers",
                    Py::List(
                        cm.layer_starts
                            .iter()
                            .map(|(k, a)| {
                                let mut d = Py::dict();
                                d.set("kind", *k).set("start", *a);
                                d
                            })
                            .collect(),
                    ),
                )
                .set("chips", Py::List(cm.chips.iter().map(|c| Py::from(vec![c[0], c[1], c[3], c[4], c[5]])).collect()));
            let raw = fs::read(p.bg.join(level).join(format!("{level}.chp"))).map_err(|e| e.to_string())?;
            let (anims, depth) = chip_anims(&raw)?;
            meta.set("anims", anims).set("char_depth", depth);
            write_text(&out.join("chipmap.json"), &dumps_tight(&meta, true)).map_err(|e| e.to_string())?;
        }
        Ok(())
    };
    if let Err(e) = run(&mut r) {
        r.error = Some(e);
    }
    r
}

// ------------------------------------------------------------------------------------------------ sprites

/// `re.finditer(rb"[a-z]{1,4}\d{3,5}[a-z]?", data)`.
fn name_list(data: &[u8]) -> Vec<String> {
    let lower = |b: u8| b.is_ascii_lowercase();
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let mut l = 0;
        while l < 4 && i + l < data.len() && lower(data[i + l]) {
            l += 1;
        }
        let mut d = 0;
        while l > 0 && d < 5 && i + l + d < data.len() && data[i + l + d].is_ascii_digit() {
            d += 1;
        }
        if l == 0 || d < 3 {
            i += 1;
            continue;
        }
        let mut end = i + l + d;
        if end < data.len() && lower(data[end]) {
            end += 1;
        }
        out.push(String::from_utf8_lossy(&data[i..end]).into_owned());
        i = end;
    }
    out
}

fn sprite_names(p: &Paths) -> R<Vec<String>> {
    let path = p.data.join("gamecmn").join("res_model2d.bxon");
    let raw = fs::read(&path).map_err(|e| format!("{}: {e}", path.shown()))?;
    let first = raw.windows(5).position(|w| w == b"p0001").map(|i| i as i64).unwrap_or(-1);
    Ok(name_list(&raw[(first - 4).max(0) as usize..]))
}

fn npc_sprites(p: &Paths) -> R<Py> {
    let names = sprite_names(p)?;
    let have: HashSet<String> = names_sorted(&p.models2d, |_| true).into_iter().collect();
    let dir = p.data.join("param").join("region");
    let mut out = Py::dict();
    for bank in names_sorted(&dir, |q| q.join("npc_list.bxon").is_file()) {
        if !bank.starts_with('r') {
            continue;
        }
        let number: i64 = bank[1..].parse().map_err(|_| format!("region folder {bank}"))?;
        let raw = fs::read(dir.join(&bank).join("npc_list.bxon")).map_err(|e| e.to_string())?;
        let mut rows = Vec::new();
        for k in 0..raw.len().saturating_sub(0x2C) / 26 {
            let at = 0x2C + k * 26;
            let w10 = rd16(&raw, at + 20)? as usize;
            let w12 = rd16(&raw, at + 24)?;
            let mut name = String::new();
            if w10 < names.len() {
                let stem = &names[w10];
                let v = (b"abcdefghij"[((w12 & 0xFF) % 10) as usize]) as char;
                for variant in [v, 'a'] {
                    let cand = format!("{stem}{variant}");
                    if have.contains(&cand) {
                        name = cand;
                        break;
                    }
                }
            }
            rows.push(Py::Str(name));
        }
        out.set(&(number - 1).to_string(), Py::List(rows));
    }
    Ok(out)
}

fn png_size(path: &Path) -> Option<(usize, usize)> {
    let mut f = fs::File::open(path).ok()?;
    let mut head = [0u8; 24];
    std::io::Read::read_exact(&mut f, &mut head).ok()?;
    if &head[12..16] != b"IHDR" {
        return None;
    }
    Some((u32::from_be_bytes(head[16..20].try_into().ok()?) as usize, u32::from_be_bytes(head[20..24].try_into().ok()?) as usize))
}

fn sprite_frames(p: &Paths) -> R<Py> {
    // sorted(MODELS2D.glob("*/*.bspa")): by folder, then file name
    let mut files: Vec<(String, String)> = Vec::new();
    for sheet in names_sorted(&p.models2d, |q| q.is_dir()) {
        for f in names_sorted(&p.models2d.join(&sheet), |q| q.is_file()) {
            if f.to_lowercase().ends_with(".bspa") {
                files.push((sheet.clone(), f));
            }
        }
    }
    let mut out = Py::dict();
    for (sheet, f) in files {
        let png = p.sprites.join(format!("{sheet}.png"));
        if !png.is_file() {
            continue;
        }
        let (w_, h_) = png_size(&png).ok_or_else(|| format!("cannot read {}", png.shown()))?;
        let d = fs::read(p.models2d.join(&sheet).join(&f)).map_err(|e| e.to_string())?;
        let mut o = 0x40;
        while (o as i64) < d.len() as i64 - 24 {
            if &d[o + 21..o + 24] == b"@@@" {
                let t = rd32(&d, o)?;
                let (x, y, w, h) = (rd16(&d, o + 4)? as usize, rd16(&d, o + 6)? as usize, rd16(&d, o + 8)? as usize, rd16(&d, o + 10)? as usize);
                if t == 0 && 0 < w && w <= w_ && 0 < h && h <= h_ && x + w <= w_ && y + h <= h_ {
                    out.set(&sheet, vec![x, y, w, h]);
                    break;
                }
            }
            o += 4;
        }
    }
    Ok(out)
}

/// `map2d.sprite_anims`: animation stem (g0850 for the sheets g0850a, g0850b ...) -> its .bspa animations.
fn sprite_anims(p: &Paths) -> Py {
    let mut out = Py::dict();
    let mut seen = HashSet::new();
    for sheet in names_sorted(&p.models2d, Path::is_dir) {
        for f in names_sorted(&p.models2d.join(&sheet), Path::is_file) {
            let Some(stem) = f.strip_suffix(".bspa") else { continue };
            if seen.contains(stem) {
                continue;
            }
            let Some(mut anims) = fs::read(p.models2d.join(&sheet).join(&f)).ok().and_then(|d| crate::level_extras::parse_bspa(&d).ok()) else { continue };
            if let Ok(img) = crate::texture_write::read_png_rgba(&p.sprites.join(format!("{sheet}.png"))) {
                mark_additive(&mut anims, &img);
            }
            out.set(stem, anims);
            seen.insert(stem.to_string());
        }
    }
    out
}

/// A layer without alpha keys does not say how it is blended: an opaque picture on black is additive.
fn mark_additive(anims: &mut Py, (w, h, px): &(usize, usize, Vec<u8>)) {
    let Py::List(anims) = anims else { return };
    for anim in anims {
        let Some(Py::List(layers)) = anim.get_mut("layers") else { continue };
        for layer in layers {
            if layer.get("alpha").is_some() {
                continue;
            }
            let rect = layer.get("frames").and_then(Py::as_list).unwrap_or(&[]).iter().find_map(|k| {
                let v: Vec<usize> = k.as_list()?.iter().map(|n| n.as_int().unwrap_or(0) as usize).collect();
                (v.len() > 4 && v[3] > 0 && v[4] > 0).then(|| (v[1], v[2], v[3], v[4]))
            });
            let Some((x, y, rw, rh)) = rect else { continue };
            let (mut seen, mut dark, mut opaque) = (0usize, 0usize, 0usize);
            for (cx, cy) in (y..(y + rh).min(*h)).flat_map(|cy| (x..(x + rw).min(*w)).map(move |cx| (cx, cy))) {
                let q = &px[(cy * w + cx) * 4..][..4];
                opaque += usize::from(q[3] == 255);
                if q[3] > 16 {
                    seen += 1;
                    dark += usize::from(q[..3].iter().all(|c| *c < 40));
                }
            }
            if opaque as f64 / (rw * rh) as f64 > 0.5 && dark as f64 / seen.max(1) as f64 > 0.15 {
                layer.set("add", true);
            }
        }
    }
}

// ------------------------------------------------------------------------------------------ level2d objects

struct Tables {
    names: Vec<String>,
    have: HashSet<String>,
    glitter: Vec<u16>,
    enc_keys: HashSet<u32>,
}

fn tables(p: &Paths) -> R<Tables> {
    let mut have = HashSet::new();
    for base in [&p.models2d, &p.sprites] {
        for e in fs::read_dir(base).into_iter().flatten().flatten() {
            let path = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if path.is_file() {
                // Path.stem: the name without its last suffix (".x" alone keeps its dot)
                let stem = match name.rfind('.') {
                    Some(d) if d > 0 => name[..d].to_string(),
                    _ => name,
                };
                have.insert(stem);
            } else {
                have.insert(name);
            }
        }
    }
    let g = fs::read(p.data.join("fieldcmn").join("glitter_drop_param.bxon")).map_err(|e| e.to_string())?;
    let count = rd32(&g, 0x20)? as usize;
    let glitter = (0..count).map(|i| rd16(&g, 0x2C + 4 * i)).collect::<R<_>>()?;
    let enc_keys = match fs::read(p.data.join("gamecmn").join("encount_table.bxon")) {
        Ok(raw) => {
            let n = rd32(&raw, 0x20)? as usize;
            (0..n).map(|i| rd32(&raw, 0x2C + i * 96 + 0x5C)).collect::<R<_>>()?
        }
        Err(_) => HashSet::new(),
    };
    Ok(Tables { names: sprite_names(p)?, have, glitter, enc_keys })
}

fn items(node: Option<&Py>) -> Vec<&Py> {
    let Some(n) = node else { return Vec::new() };
    if !n.contains("$array") {
        return Vec::new();
    }
    match n.get("items") {
        Some(Py::List(l)) => l.iter().collect(),
        Some(other) => vec![other],
        None => Vec::new(),
    }
}

fn hex_int(s: &str) -> R<usize> {
    usize::from_str_radix(s.trim().trim_start_matches("0x").trim_start_matches("0X"), 16).map_err(|e| e.to_string())
}

fn fields(pairs: &[(&str, usize)]) -> Py {
    let mut d = Py::dict();
    for (k, v) in pairs {
        d.set(k, *v);
    }
    d
}

fn zone2d(raw: &[u8], off: usize, keys: &HashSet<u32>) -> R<Option<Vec<(String, Py)>>> {
    let mut props = Vec::new();
    for (phase, so) in [(1, 0x00usize), (2, 0x08), (3, 0x10)] {
        let count = rd32(raw, off + so)? as usize;
        let ptr = rd32(raw, off + so + 4)? as usize;
        if count == 0 {
            continue;
        }
        let base = off + so + 4 + ptr;
        if count > 40 || base + 12 * count > raw.len() {
            return Ok(None);
        }
        for j in 0..count {
            let e = base + 12 * j;
            let (a, b) = (rd32(raw, e)?, rd32(raw, e + 4)?);
            if [a, b].iter().any(|v| *v != 0xFFFF_FFFF && !keys.contains(v)) {
                return Ok(None);
            }
            let tag = format!("story {phase}{}", if count > 1 { format!(" #{}", j + 1) } else { String::new() });
            let hint = format!("encounter id (row +0x5C of gamecmn/encount_table), list +0x{so:02X} entry {j}; 4294967295 = none");
            let prop = |name: String, at: usize, ty: &str, v: Py, hint: String| {
                let mut d = Py::dict();
                d.set("name", name).set("offset", format!("0x{at:X}")).set("type", ty).set("value", v).set("editable", true).set("hint", hint);
                d
            };
            props.push(prop(format!("{tag} \u{b7} A"), e, "u32", Py::from(a), hint.clone()));
            props.push(prop(
                format!("{tag} \u{b7} B"),
                e + 4,
                "u32",
                Py::from(b),
                format!("{hint}. B instead of A when the spawn flag is 1 (as in 3D; unproven)"),
            ));
            props.push(prop(format!("{tag} \u{b7} when"), e + 8, "u8", Py::from(raw[e + 8]), "condition bits (as in 3D)".into()));
        }
    }
    if props.is_empty() {
        return Ok(None);
    }
    Ok(Some(vec![
        ("kind".into(), Py::from("monster_zone")),
        ("x".into(), Py::from(rd16(raw, off + 0x18)?)),
        ("y".into(), Py::from(rd16(raw, off + 0x1A)?)),
        ("w".into(), Py::from(rd16(raw, off + 0x1C)?)),
        ("h".into(), Py::from(rd16(raw, off + 0x1E)?)),
        ("props".into(), Py::List(props)),
    ]))
}

fn objects(p: &Paths, t: &Tables, level: &str) -> R<Vec<Py>> {
    let path = p.data.join("level2d").join(level).join("level2d.bxon");
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let raw = fs::read(&path).map_err(|e| e.to_string())?;
    let doc = crate::bxon::StructDecoder::new(&raw)?.decode()?;
    let empty = Py::dict();
    let root = doc.get("root").unwrap_or(&empty);
    // `root.get("+0x34") or {}`
    let groups = root.get("+0x34").filter(|g| !matches!(g, Py::Null) && !(matches!(g, Py::Dict(_)) && g.items().is_empty())).unwrap_or(&empty);
    let gbase = hex_int(groups.get("$array").and_then(Py::as_str).unwrap_or("0x0"))?;
    let gsize = groups.get("element_size").and_then(Py::as_int).unwrap_or(16) as usize;
    let mut out = Vec::new();
    for (gi, entry) in items(Some(groups)).into_iter().enumerate() {
        let wat = gbase + gi * gsize + 0x0C;
        let work = if wat < raw.len() { raw[wat] as usize } else { gi };
        for container in items(entry.get("+0x04")) {
            for (key, node) in container.items() {
                if !matches!(node, Py::Dict(_)) || !node.contains("$array") {
                    continue;
                }
                let es = node.get("element_size").and_then(Py::as_int).unwrap_or(0) as usize;
                let base = hex_int(node.get("$array").and_then(Py::as_str).unwrap_or("0"))?;
                let count = node.get("count").and_then(Py::as_int).unwrap_or(0) as usize;
                for i in 0..count {
                    let at = base + i * es;
                    let rec = &raw[at.min(raw.len())..(at + es).min(raw.len())];
                    let r16 = |o: usize| rd16(rec, o);
                    let mut obj = Py::dict();
                    obj.set("group", gi).set("work", work).set("array", key.as_str()).set("index", i).set("record_offset", format!("0x{at:x}")).set("size", es);
                    let k = key.as_str();
                    let mut layout: Option<&[(&str, usize)]> = None;
                    if ACTOR_ARRAYS.contains(&k) && es == 60 {
                        obj.set("kind", "actor").set("x", r16(0x22)?).set("y", r16(0x24)?).set("entity_id", r16(0x20)?).set("facing", r16(0x26)?);
                        layout = Some(&[("entity_id", 0x20), ("x", 0x22), ("y", 0x24)]);
                    } else if k == "+0xE0" && es == 60 {
                        let slot = r16(0x28)?;
                        let player = *rec.get(0x2A).ok_or("unpack_from out of range")?;
                        let (x, y, facing) = (r16(0x2C)?, r16(0x2E)?, r16(0x30)?);
                        let sprite = if player == 27 { "p0301a".to_string() } else { format!("p{player:02}01a") };
                        obj.set("kind", "actor")
                            .set("x", x)
                            .set("y", y)
                            .set("facing", facing)
                            .set("party_member", player)
                            .set("slot", slot)
                            .set("label", party_name(player))
                            .set("sprite", if t.have.contains(&sprite) { sprite } else { String::new() });
                        obj.set("fields", fields(&[("x", 0x2C), ("y", 0x2E)]));
                    } else if k == "+0xF0" && es == 36 {
                        let (x, y) = (r16(0x10)?, r16(0x12)?);
                        let kind_id = *rec.get(0x18).ok_or("index out of range")?;
                        let (label, sprite) = match kind_id {
                            2 => ("Forge".to_string(), "g0536a"),
                            4 => ("Horse".to_string(), "a0001a"),
                            n => (format!("Camp object {n}"), ""),
                        };
                        obj.set("kind", "gimmick")
                            .set("x", x)
                            .set("y", y)
                            .set("camp_prop", kind_id)
                            .set("label", label)
                            .set("sprite", if t.have.contains(sprite) { sprite } else { "" });
                        obj.set("fields", fields(&[("x", 0x10), ("y", 0x12)]));
                    } else if k == "+0x00" && es == 48 {
                        let Some(zone) = zone2d(&raw, at, &t.enc_keys)? else { continue };
                        for (zk, zv) in zone {
                            obj.set(&zk, zv);
                        }
                        obj.set("fields", fields(&[("x", 0x18), ("y", 0x1A), ("w", 0x1C), ("h", 0x1E)]));
                    } else if k == "+0xC0" && es == 36 {
                        obj.set("kind", "trigger").set("x", r16(0x10)?).set("y", r16(0x12)?).set("w", r16(0x14)?).set("h", r16(0x16)?);
                        layout = Some(&[("x", 0x10), ("y", 0x12), ("w", 0x14), ("h", 0x16)]);
                    } else if k == "+0x50" && es == 28 {
                        let word = rd32(rec, 0x10)?;
                        obj.set("kind", "exit").set("destination_map", word & 0xFFFF).set("locator", word >> 16);
                        obj.set("fields", fields(&[("destination_map", 0x10), ("locator", 0x12)]));
                    } else if k == "+0x178" && es == 20 {
                        let variant = *rec.get(1).ok_or("index out of range")?;
                        let (id, level, time) = (r16(2)?, r16(0x0A)?, r16(0x0C)?);
                        let stem = t.names.get(id as usize).cloned().unwrap_or_else(|| format!("#{id}"));
                        let when = match time >> 8 {
                            1 => "day".into(),
                            2 => "night".into(),
                            3 => "always".into(),
                            _ => format!("0x{time:04X}"),
                        };
                        let what = effect_name(&stem).map_or_else(|| format!("Effect {stem}"), String::from);
                        obj.set("kind", "effect")
                            .set("x", r16(4)?)
                            .set("y", r16(6)?)
                            .set("sprite", if variant < 26 { format!("{stem}{}", (b'a' + variant) as char) } else { stem.clone() })
                            .set("sprite_type", stem)
                            .set("sprite_id", id)
                            .set("variant", variant)
                            .set("level", level)
                            .set("time", time)
                            .set("label", format!("{what} ({when})"));
                        layout = Some(&[("head", 0), ("sprite_id", 2), ("x", 0x04), ("y", 0x06), ("level", 0x0A), ("time", 0x0C)]);
                    } else if k == "+0x300" && es == 20 {
                        obj.set("kind", "point").set("x", r16(2)?).set("y", r16(4)?);
                        layout = Some(&[("x", 0x02), ("y", 0x04)]);
                    } else if let Some(&(_, _, label, t_off, x_off, y_off, d_off)) = GIMMICKS.iter().find(|g| g.0 == k && g.1 == es) {
                        obj.set("kind", "gimmick").set("label", label).set("x", r16(x_off)?).set("y", r16(y_off)?);
                        let mut f: Vec<(&str, usize)> = vec![("x", x_off), ("y", y_off)];
                        if let Some(t_off) = t_off {
                            let ty = r16(t_off)? as usize;
                            let stem = t.names.get(ty).cloned().unwrap_or_default();
                            let sprite = if stem.is_empty() {
                                String::new()
                            } else {
                                ('a'..='z').map(|v| format!("{stem}{v}")).find(|c| t.have.contains(c)).unwrap_or_default()
                            };
                            obj.set("sprite", sprite);
                            if DOOR_ARRAYS.contains(&k) && !stem.is_empty() {
                                let b = *rec.get(0x19).ok_or("index out of range")?;
                                let look = if b < 26 { format!("{stem}{}", (b'a' + b) as char) } else { String::new() };
                                if t.have.contains(&look) {
                                    obj.set("sprite", look);
                                }
                                obj.set("look", b);
                            }
                            obj.set("sprite_type", stem.as_str());
                            if let Some(n) = object_name(&stem) {
                                obj.set("label", n);
                            }
                        }
                        if let Some(d_off) = d_off {
                            obj.set("drop_row", r16(d_off)?);
                            f.push(("drop_row", d_off));
                        }
                        if k == "+0x280" {
                            obj.set("spirit_row", r16(0x1C)?);
                        }
                        if k == "+0x168" {
                            let row = r16(0x12)?;
                            obj.set("glitter_row", row);
                            let item = t.glitter.get(row as usize).copied().unwrap_or(0xFFFF);
                            obj.set("glitter_item", if item == 0xFFFF { Py::Null } else { Py::from(item) });
                            f.push(("glitter_row", 0x12));
                        }
                        if k == "+0x170" {
                            obj.set("book_item", r16(0x1A)?);
                            f.push(("book_item", 0x1A));
                        }
                        obj.set("fields", fields(&f));
                    } else {
                        continue;
                    }
                    if let Some(l) = layout {
                        obj.set("fields", fields(l));
                    }
                    out.push(obj);
                }
            }
        }
    }
    Ok(out)
}

fn hexs(b: impl Iterator<Item = u8>) -> String {
    b.map(|x| format!("{x:02x}")).collect()
}

/// The walk grids of `level2d/<level>/leveldmap.bxon` (empty when the file is short).
fn collision(p: &Paths, level: &str) -> Vec<Py> {
    let path = p.data.join("level2d").join(level).join("leveldmap.bxon");
    let Ok(d) = fs::read(&path) else { return Vec::new() };
    let run = || -> R<Vec<Py>> {
        let mut out = Vec::new();
        let count = rd32(&d, 0x3C)? as usize;
        let base = 0x40 + rd32(&d, 0x40)? as usize;
        for e in 0..count {
            let at = base + 60 * e;
            let n = rd32(&d, at)? as usize;
            let (x, y, w, h) = (rd16(&d, at + 0x30)?, rd16(&d, at + 0x32)?, rd16(&d, at + 0x34)?, rd16(&d, at + 0x36)?);
            if n == 0 || w as usize * h as usize != n {
                continue;
            }
            let rf = at + 4 + rd32(&d, at + 4)? as usize;
            let cells = &d[rf.min(d.len())..(rf + 2 * n).min(d.len())];
            let mut g = Py::dict();
            g.set("index", e)
                .set("x", x)
                .set("y", y)
                .set("w", w)
                .set("h", h)
                .set("offset", rf)
                .set("flags", hexs(cells.iter().step_by(2).copied()))
                .set("zones", hexs(cells.iter().skip(1).step_by(2).copied()));
            out.push(g);
        }
        Ok(out)
    };
    run().unwrap_or_default()
}

/// level -> the level whose 2D tile map it shows (`syscmn/level_map` +0x0E).
fn bg_donors(p: &Paths, names: &[String]) -> R<HashMap<String, String>> {
    let raw = fs::read(p.data.join("syscmn").join("level_map.bxon")).map_err(|e| e.to_string())?;
    let mut out = HashMap::new();
    for (i, name) in names.iter().enumerate() {
        let at = 0x2C + i * 28;
        if name.is_empty() || at + 28 > raw.len() {
            continue;
        }
        let d = rd16(&raw, at + 0x0E)? as usize;
        if d < names.len() && !names[d].is_empty() && names[d] != *name {
            out.insert(name.clone(), names[d].clone());
        }
    }
    Ok(out)
}

fn map_names(p: &Paths) -> R<Vec<String>> {
    let em = load_file(&p.scenes.join("entity_models.json"))?;
    Ok(em.get("maps").and_then(Py::as_list).unwrap_or(&[]).iter().map(|v| v.as_str().unwrap_or("").to_string()).collect())
}

/// `map2d.py export`: rendered maps, tile editor files, sprites2d.json and every scene2d.json.
pub fn export(root: &Path, log: &dyn Fn(String)) -> R<()> {
    let p = Paths::new(root);
    fs::create_dir_all(&p.out_maps).map_err(|e| e.to_string())?;
    let levels = names_sorted(&p.bg, |q| q.file_name().is_some_and(|n| q.join(format!("{}.chp", n.to_string_lossy())).is_file()));
    let results: Vec<LevelResult> = levels.par_iter().map(|l| export_level(&p, l)).collect();
    let mut maps: HashMap<String, LevelResult> = HashMap::new();
    for r in results {
        if let Some(e) = &r.error {
            log(format!("  {}: {e}", r.level));
        }
        maps.insert(r.level.clone(), r);
    }
    let rendered = maps.values().filter(|r| !r.times.is_empty()).count();
    log(format!("rendered {rendered}/{} 2D maps", levels.len()));

    let mut sp = Py::dict();
    sp.set("format", "DQXI_SPRITES2D").set("npc_sprites", npc_sprites(&p)?).set("frames", sprite_frames(&p)?);
    sp.set("anims", sprite_anims(&p)).set("names", sprite_names(&p)?);
    write_text(&p.scenes.join("sprites2d.json"), &dumps_compact(&sp, true)).map_err(|e| e.to_string())?;
    if !crate::level_extras::registry(root).items().is_empty() {
        crate::level_extras::refresh_sprites2d(root)?; // the animations of the project's own effect sheets
    }

    let names = map_names(&p)?;
    let donors = bg_donors(&p, &names)?;
    let t = tables(&p)?;
    let has_times = |l: &str| maps.get(l).is_some_and(|r| !r.times.is_empty());
    let scene_dirs = names_sorted(&p.scenes, |q| q.join("scene.json").is_file());
    let written: Vec<bool> = scene_dirs
        .par_iter()
        .map(|level| -> R<bool> {
            let mut bg = if has_times(level) { Some(level.clone()) } else { None };
            if bg.is_none() {
                if let Some(d) = donors.get(level).filter(|d| has_times(d)) {
                    bg = Some(d.clone());
                }
            }
            if bg.is_none() {
                let stem = &level[..level.len() - level.chars().last().map_or(0, char::len_utf8)];
                for letter in ['a', 'b', 'c', 'd'] {
                    let sib = format!("{stem}{letter}");
                    if has_times(&sib) {
                        bg = Some(sib);
                        break;
                    }
                }
            }
            let objs = objects(&p, &t, level)?;
            if bg.is_none() && objs.is_empty() {
                return Ok(false);
            }
            let m = bg.as_ref().and_then(|b| maps.get(b));
            let mut doc = Py::dict();
            doc.set("format", "DQXI_LEVEL2D")
                .set("id", level.as_str())
                .set("background", bg.clone().map_or(Py::Null, Py::Str))
                .set("times", m.map_or(Vec::new(), |r| r.times.clone()))
                .set("map", m.and_then(|r| r.info.clone()).unwrap_or(Py::Null))
                .set("unit", 8)
                .set("source", format!("game_data/packs/level2d/{level}/level2d.bxon"))
                .set("collision", Py::List(collision(&p, level)))
                .set("objects", Py::List(objs));
            write_text(&p.scenes.join(level).join("scene2d.json"), &dumps_with_indent(&doc, 1)).map_err(|e| e.to_string())?;
            Ok(true)
        })
        .collect::<R<_>>()?;
    let written = written.iter().filter(|w| **w).count();
    log(format!("wrote {written} scene2d.json files and game_assets/maps/sprites2d.json"));
    Ok(())
}

/// `scene2d.json` of a level of the project after its files changed.
pub(crate) fn refresh_level(root: &Path, level: &str) -> R<()> {
    let p = Paths::new(root);
    let path = p.scenes.join(level).join("scene2d.json");
    let mut doc = load_file(&path)?;
    doc.set("objects", Py::List(objects(&p, &tables(&p)?, level)?)).set("collision", Py::List(collision(&p, level)));
    write_text(&path, &dumps_with_indent(&doc, 1)).map_err(|e| e.to_string())
}

/// `map2d.py only2d`: levels with a real level2d but no 3D room of their own or through `level_map` +0x10.
pub fn only2d(root: &Path) -> R<String> {
    let p = Paths::new(root);
    let names = map_names(&p)?;
    let raw = fs::read(p.data.join("syscmn").join("level_map.bxon")).map_err(|e| e.to_string())?;
    let mut room: HashMap<String, String> = HashMap::new();
    for (i, name) in names.iter().enumerate() {
        let at = 0x2C + i * 28;
        if !name.is_empty() && at + 28 <= raw.len() {
            let d = rd16(&raw, at + 0x10)? as usize;
            if d < names.len() && !names[d].is_empty() {
                room.insert(name.clone(), names[d].clone());
            }
        }
    }
    let bg3: HashSet<String> = names_sorted(&p.data.join("3d").join("bg"), |_| true).into_iter().collect();
    let mut out = Vec::new();
    let l3dir = p.data.join("level3d");
    for lv in names_sorted(&l3dir, |_| true) {
        let l3 = l3dir.join(&lv).join("level3d.bxon");
        let l2 = p.data.join("level2d").join(&lv).join("level2d.bxon");
        let (Ok(m3), Ok(m2)) = (fs::metadata(&l3), fs::metadata(&l2)) else { continue };
        if !m3.is_file() || !m2.is_file() {
            continue;
        }
        if m3.len() < 400 && m2.len() > 1500 && !bg3.contains(&lv) && !room.get(&lv).is_some_and(|r| bg3.contains(r)) {
            out.push(Py::Str(lv));
        }
    }
    let n = out.len();
    let mut doc = Py::dict();
    doc.set("format", 1).set("levels", Py::List(out));
    write_text(&p.scenes.join("only2d.json"), &dumps_with_indent(&doc, 0)).map_err(|e| e.to_string())?;
    Ok(format!("game_assets/maps/only2d.json: {n} 2D-only levels"))
}

/// `map2d.py refresh-objects`: only the "objects" of every existing scene2d.json.
pub fn refresh_objects(root: &Path) -> R<String> {
    let p = Paths::new(root);
    let t = tables(&p)?;
    let mut n = 0;
    for level in names_sorted(&p.scenes, |q| q.join("scene2d.json").is_file()) {
        let path = p.scenes.join(&level).join("scene2d.json");
        let mut doc = load_file(&path)?;
        doc.set("objects", Py::List(objects(&p, &t, &level)?));
        write_text(&path, &dumps_with_indent(&doc, 1)).map_err(|e| e.to_string())?;
        n += 1;
    }
    Ok(format!("refreshed the objects of {n} scene2d.json files"))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_orientations() {
        // 2x2 sheet tile: a b / c d
        let sheet = Sheet { w: 2, h: 2, px: vec![1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0] };
        let first = |f: u8| -> Vec<u8> { tile(&sheet, &[0, 0, 0, 0, 0, f], 2).chunks(4).map(|c| c[0]).collect() };
        assert_eq!(first(0), [1, 2, 3, 4]);
        assert_eq!(first(2), [2, 4, 1, 3]); // ROTATE_90 ccw
        assert_eq!(first(4), [4, 3, 2, 1]);
        assert_eq!(first(6), [3, 1, 4, 2]); // ROTATE_270 = cw
        assert_eq!(first(8), [2, 1, 4, 3]);
        assert_eq!(first(10), [3, 4, 1, 2]);
        assert_eq!(first(12), [1, 3, 2, 4]);
        assert_eq!(first(14), [4, 2, 3, 1]);
    }
}
