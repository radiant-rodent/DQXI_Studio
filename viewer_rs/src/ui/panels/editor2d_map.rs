//! Tile and collision data of the Level Editor's 2D view (the editable part of the map itself).
//!
//! * Tiles: `game_assets/maps2d/<background>/` from `python tools/map2d.py export`: `chipmap.json` (grids, layers,
//!   chips), `indices.bin` (the CHIP file's Indices section: u16 chip id per cell, layer after layer) and the two
//!   tile sheets per time of day (`rgb_<time>.png` 16 px ground tiles, `rgba_<time>.png` 8 px overlay tiles).
//!   The map picture is composed here from those, so a changed cell shows at once.
//! * Collision: the walk grids of `level2d/<level>/leveldmap.bxon`, listed in `scene2d.json` under `collision`
//!   (one flag byte per 8 px cell, bit 1 = blocked).
//!
//! Saving: the changed cells go into the `level2d` section of the project file as `tiles` (index in Indices, chip)
//! and `cells` (file offset of the flag byte, value); `tools/asset_replace.py` writes them into the `.chp` and
//! `leveldmap.bxon` with same-size writes and stages `2d/bg/<background>.pack` and `level2d/<level>.pack`.

use std::path::Path;

use eframe::egui;

pub const EMPTY: u16 = 0xFFFF;

#[derive(Clone, Copy, Debug)]
pub struct Layer {
    /// 16 px ground layer (rgb sheet) or 8 px overlay layer (rgba sheet)
    pub base: bool,
    /// first index of the layer in `ids`
    pub start: usize,
}

/// Cell grid of a layer in map pixels.
#[derive(Clone, Copy, Debug)]
pub struct Geom {
    pub cell: usize,
    pub ox: usize,
    pub oy: usize,
    pub cols: usize,
    pub rows: usize,
}

pub struct TileMap {
    pub bg: String,
    pub width: usize,
    pub height: usize,
    /// columns, rows, origin cell x, origin cell y (16 px cells; the origin is (0, 0) in all but a few maps)
    base: (usize, usize, usize, usize),
    overlay: (usize, usize, usize, usize),
    pub layers: Vec<Layer>,
    /// per chip: sheet column, sheet row, attribute, animation, flags
    pub chips: Vec<[u8; 5]>,
    pub ids: Vec<u16>,
    pub original: Vec<u16>,
    /// chips of the game file; the ones behind them were created in the editor (a sheet tile in an orientation the
    /// map did not have) and are appended to the map's chip table on save
    pub retail_chips: usize,
    rgb: Option<egui::ColorImage>,
    rgba: Option<egui::ColorImage>,
    pub rgb_tex: Option<egui::TextureHandle>,
    pub rgba_tex: Option<egui::TextureHandle>,
    pub time: String,
    image: egui::ColorImage,
    pub tex: Option<egui::TextureHandle>,
    /// the chips the game draws over the characters (`chip_upper`: roofs, battlements, pews, candle stands);
    /// transparent elsewhere. `image` holds every other chip.
    upper: egui::ColorImage,
    pub upper_tex: Option<egui::TextureHandle>,
    /// per layer: hidden in the editor (eye toggle of the Layers panel; the game always draws every layer)
    pub hidden: Vec<bool>,
    /// tiles drawn into free slots of the sheets in the editor (imported pictures, tiles copied from other maps);
    /// Save to mod writes them into every time-of-day sheet of the map's .bch
    pub custom: Vec<SheetTile>,
    /// chip animations (.chp AnimRGBA / AnimData): a chip's animation byte (chips[i][3]) is a 1-based index
    pub anims: Vec<super::editor2d::anim2d::ChipAnim>,
    /// animations of the game file; the ones behind are new (Save to mod appends them, tools/map2d.py add_anims)
    pub retail_anims: usize,
    /// CharacterDepth of the map: the depth class of its characters (Cobblestone church 11)
    pub char_depth: Vec<u8>,
    /// animated overlay chips on the map, plus any static overlay chips stacked on top of them at the same cell
    /// (`(x, y px, chip, drawn over the characters, is_anim)`); rebuilt after each compose.
    /// The composed images leave animated chips out: `anim_shapes` draws them (and any static chips above them)
    /// every frame in exact layer order.
    anim_cells: Option<Vec<(usize, usize, u16, bool, bool)>>,
    /// time-of-day ambient tint for 2D sprites (gimmicks & actors), derived from the current rgb sheet vs daytime
    pub sprite_tint: egui::Color32,
}

/// Source pixel of a tile drawn in orientation `o` (0..7) at tile pixel (u, v); `m` = tile size - 1.
pub fn orient_src(o: u8, m: usize, u: usize, v: usize) -> (usize, usize) {
    match o & 7 {
        1 => (m - v, u),
        2 => (m - u, m - v),
        3 => (v, m - u),
        4 => (m - u, v),
        5 => (u, m - v),
        6 => (v, u),
        7 => (m - v, m - u),
        _ => (u, v),
    }
}

/// One tile drawn into a sheet slot in the editor.
#[derive(Clone, Debug)]
pub struct SheetTile {
    pub base: bool,
    pub col: u8,
    pub row: u8,
    /// size x size pixels, row by row (unmultiplied RGBA, already quantised to the sheet's format)
    pub pixels: Vec<egui::Color32>,
}

/// The eight orientations as source-pixel maps around the tile centre: drawn pixel d shows source pixel A * d.
/// Index = chip orientation (flags & 0x0E) >> 1, the same lookup as `chip_pixel`.
const ORIENT_MATRIX: [[i8; 4]; 8] = [
    [1, 0, 0, 1],
    [0, -1, 1, 0],
    [-1, 0, 0, -1],
    [0, 1, -1, 0],
    [-1, 0, 0, 1],
    [1, 0, 0, -1],
    [0, 1, 1, 0],
    [0, -1, -1, 0],
];

/// What a picture operation does, as an orientation: rotate left / right, mirror, flip upside down.
pub const OP_ROTATE_LEFT: u8 = 1;
pub const OP_ROTATE_RIGHT: u8 = 3;
pub const OP_MIRROR: u8 = 4;
pub const OP_FLIP: u8 = 5;

fn mat_mul(a: [i8; 4], b: [i8; 4]) -> [i8; 4] {
    [a[0] * b[0] + a[1] * b[2], a[0] * b[1] + a[1] * b[3], a[2] * b[0] + a[3] * b[2], a[2] * b[1] + a[3] * b[3]]
}

/// Orientation of a tile in orientation `a` after the picture operation `op` (one of the OP_ constants or any
/// orientation) is applied to what is drawn.
pub fn orient_then(a: u8, op: u8) -> u8 {
    let m = mat_mul(ORIENT_MATRIX[(a & 7) as usize], ORIENT_MATRIX[(op & 7) as usize]);
    ORIENT_MATRIX.iter().position(|x| *x == m).unwrap_or(0) as u8
}

/// Whether an operation swaps width and height (quarter turns, transposes).
pub fn op_swaps_axes(op: u8) -> bool {
    ORIENT_MATRIX[(op & 7) as usize][0] == 0
}

/// Cell (ix, iy) of a w x h block that ends up at (ox, oy) of the block after `op` (size (W, H) = swapped or not).
pub fn op_source_cell(op: u8, w: usize, h: usize, ox: usize, oy: usize) -> (usize, usize) {
    let (nw, nh) = if op_swaps_axes(op) { (h, w) } else { (w, h) };
    let m = ORIENT_MATRIX[(op & 7) as usize];
    // doubled coordinates around the block centre keep everything integer
    let (x, y) = (2 * ox as i64 - (nw as i64 - 1), 2 * oy as i64 - (nh as i64 - 1));
    let (sx, sy) = (m[0] as i64 * x + m[1] as i64 * y, m[2] as i64 * x + m[3] as i64 * y);
    (((sx + w as i64 - 1) / 2).clamp(0, w as i64 - 1) as usize, ((sy + h as i64 - 1) / 2).clamp(0, h as i64 - 1) as usize)
}

/// Plain words for an orientation.
pub fn orient_name(o: u8) -> &'static str {
    ["as drawn", "rotated left", "rotated 180\u{b0}", "rotated right", "mirrored", "upside down", "mirrored, rotated left", "mirrored, rotated right"][(o & 7) as usize]
}

/// A sheet picture of a map (`rgb` 16 px ground tiles or `rgba` 8 px overlay tiles) for a time of day.
pub fn load_sheet_image(root: &Path, bg: &str, base: bool, time: &str) -> Option<egui::ColorImage> {
    load_sheet(&root.join("game_assets/maps2d").join(bg), if base { "rgb" } else { "rgba" }, time)
}

/// The sheet formats of every 2D map: RGB565 ground sheets, RGBA5551 overlay sheets (all 1,064 of each).
pub fn quantise(c: egui::Color32, base: bool) -> egui::Color32 {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    // round to 5 / 6 bits and expand back as tools/texture_tool decodes (v * 255 / max): a tile read back from
    // the game file then compares equal
    let q = |v: u8, max: u32| ((((v as u32 * max + 127) / 255) * 255) / max) as u8;
    let q5 = |v: u8| q(v, 31);
    let q6 = |v: u8| q(v, 63);
    if base {
        // ground sheets have no alpha: what is see-through in a picture shows black, as in the game
        let k = |v: u8| (v as u32 * a as u32 / 255) as u8;
        egui::Color32::from_rgb(q5(k(r)), q6(k(g)), q5(k(b)))
    } else if a < 128 {
        egui::Color32::TRANSPARENT
    } else {
        egui::Color32::from_rgb(q5(r), q5(g), q5(b))
    }
}

/// Pixels of one tile of a sheet picture.
pub fn tile_pixels(img: &egui::ColorImage, size: usize, col: usize, row: usize) -> Vec<egui::Color32> {
    let mut out = Vec::with_capacity(size * size);
    for v in 0..size {
        for u in 0..size {
            let (x, y) = (col * size + u, row * size + v);
            out.push(if x < img.size[0] && y < img.size[1] { img.pixels[y * img.size[0] + x] } else { egui::Color32::TRANSPARENT });
        }
    }
    out
}

/// Nothing drawn in a tile: fully transparent, or (opaque ground sheets) black.
pub fn tile_blank(px: &[egui::Color32]) -> bool {
    px.iter().all(|c| c.a() == 0 || (c.r() <= 4 && c.g() <= 4 && c.b() <= 4))
}

fn load_sheet(dir: &Path, kind: &str, time: &str) -> Option<egui::ColorImage> {
    [time, "daytime"].iter().find_map(|t| {
        let img = crate::utils::decode_image(&dir.join(format!("{kind}_{t}.png")), None).ok()?;
        // a 16x16 sheet is the placeholder of a time of day the map has no tiles for
        (img.size[0] > 16).then_some(img)
    })
}

/// Fallback ambient tint for 2D sprites when no time-of-day sheet comparison is available.
pub fn default_time_tint(time: &str) -> egui::Color32 {
    match time {
        "evening" => egui::Color32::from_rgb(255, 226, 152),
        "night" => egui::Color32::from_rgb(130, 130, 154),
        _ => egui::Color32::WHITE,
    }
}

/// Ambient tint for 2D sprites (gimmicks & characters) at `time`, derived from the median per-channel
/// ratio of the map's `rgb_<time>.png` sheet against `rgb_daytime.png`.
fn compute_sprite_tint(dir: &Path, time: &str, cur: Option<&egui::ColorImage>) -> egui::Color32 {
    if time == "daytime" {
        return egui::Color32::WHITE;
    }
    let Some(cur) = cur else { return default_time_tint(time) };
    let Some(day) = load_sheet(dir, "rgb", "daytime") else { return default_time_tint(time) };
    if day.size != cur.size || day.pixels.len() != cur.pixels.len() {
        return default_time_tint(time);
    }
    let step = (day.pixels.len() / 8192).max(1);
    let (mut rs, mut gs, mut bs) = (Vec::new(), Vec::new(), Vec::new());
    for i in (0..day.pixels.len()).step_by(step) {
        let d = day.pixels[i];
        if d.r() > 40 && d.g() > 40 && d.b() > 40 {
            let c = cur.pixels[i];
            rs.push(c.r() as f32 / d.r() as f32);
            gs.push(c.g() as f32 / d.g() as f32);
            bs.push(c.b() as f32 / d.b() as f32);
        }
    }
    if rs.len() < 32 {
        return default_time_tint(time);
    }
    let median = |v: &mut Vec<f32>| {
        v.sort_by(|a, b| a.total_cmp(b));
        (v[v.len() / 2].clamp(0.0, 1.0) * 255.0).round() as u8
    };
    egui::Color32::from_rgb(median(&mut rs), median(&mut gs), median(&mut bs))
}

impl TileMap {
    pub fn load(ctx: &egui::Context, root: &Path, bg: &str, time: &str) -> Option<Self> {
        let dir = root.join("game_assets/maps2d").join(bg);
        let meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("chipmap.json")).ok()?).ok()?;
        let n = |v: &serde_json::Value| v.as_u64().unwrap_or(0) as usize;
        let raw = std::fs::read(dir.join("indices.bin")).ok()?;
        let ids: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let layers: Vec<Layer> = meta["layers"]
            .as_array()?
            .iter()
            .map(|l| Layer { base: l["kind"].as_str() == Some("base"), start: n(&l["start"]) })
            .collect();
        let chips: Vec<[u8; 5]> = meta["chips"]
            .as_array()?
            .iter()
            .map(|c| {
                let mut out = [0u8; 5];
                for (i, slot) in out.iter_mut().enumerate() {
                    *slot = c.get(i).and_then(|v| v.as_u64()).unwrap_or(0) as u8;
                }
                out
            })
            .collect();
        let (width, height) = (n(&meta["width"]), n(&meta["height"]));
        let mut map = Self {
            bg: bg.to_string(),
            width,
            height,
            base: (n(&meta["base"][0]), n(&meta["base"][1]), n(&meta["base"][2]), n(&meta["base"][3])),
            overlay: (n(&meta["overlay"][0]), n(&meta["overlay"][1]), n(&meta["overlay"][2]), n(&meta["overlay"][3])),
            layers,
            chips,
            original: ids.clone(),
            ids,
            retail_chips: 0,
            rgb: None,
            rgba: None,
            rgb_tex: None,
            rgba_tex: None,
            time: String::new(),
            image: egui::ColorImage::filled([width.max(1), height.max(1)], egui::Color32::BLACK),
            tex: None,
            upper: egui::ColorImage::filled([width.max(1), height.max(1)], egui::Color32::TRANSPARENT),
            upper_tex: None,
            hidden: Vec::new(),
            custom: Vec::new(),
            anims: super::editor2d::anim2d::ChipAnim::parse(&meta["anims"]),
            char_depth: meta["char_depth"].as_array().map(|a| a.iter().filter_map(|v| v.as_u64()).map(|v| v as u8).collect()).unwrap_or_default(),
            anim_cells: None,
            retail_anims: 0,
            sprite_tint: egui::Color32::WHITE,
        };
        // a layer must fit into the index list
        map.layers.retain(|l| {
            let g = if l.base { (map.base.0, map.base.1) } else { (map.overlay.2, map.overlay.3) };
            l.start + g.0 * g.1 <= map.ids.len()
        });
        map.retail_chips = map.chips.len();
        map.retail_anims = map.anims.len();
        map.hidden = vec![false; map.layers.len()];
        map.set_time(ctx, root, time);
        Some(map)
    }

    /// Loads the tile sheets of a time of day and redraws the whole map.
    pub fn set_time(&mut self, ctx: &egui::Context, root: &Path, time: &str) {
        if self.time == time && self.tex.is_some() {
            return;
        }
        self.time = time.to_string();
        let dir = root.join("game_assets/maps2d").join(&self.bg);
        self.rgb = load_sheet(&dir, "rgb", time);
        self.rgba = load_sheet(&dir, "rgba", time);
        for t in self.custom.clone() {
            self.write_slot(&t);
        }
        self.rgb_tex = self.rgb.clone().map(|i| ctx.load_texture(format!("map2d/{}/rgb", self.bg), i, egui::TextureOptions::NEAREST));
        self.rgba_tex = self.rgba.clone().map(|i| ctx.load_texture(format!("map2d/{}/rgba", self.bg), i, egui::TextureOptions::NEAREST));
        self.sprite_tint = compute_sprite_tint(&dir, time, self.rgb.as_ref());
        self.redraw(ctx);
    }

    pub fn redraw(&mut self, ctx: &egui::Context) {
        self.compose(0, 0, self.width, self.height);
        self.tex = Some(ctx.load_texture(format!("map2d/{}/map", self.bg), self.image.clone(), egui::TextureOptions::NEAREST));
        self.upper_tex = Some(ctx.load_texture(format!("map2d/{}/upper", self.bg), self.upper.clone(), egui::TextureOptions::NEAREST));
    }

    /// The chip is drawn over the characters. Measured from the game's GPU draws (tools/emu/depth2d_probe.py,
    /// Cobblestone church, two camera positions): every chip and sprite is depth-tested (larger depth in front);
    /// a chip's depth is its top + 12 + 8 x attribute px (the attribute byte = chip record byte 3), a character's is
    /// its sprite top + 104 + (sprite top on screen) / 8 px. So a chip covers characters when
    /// 12 + 8a > 104 + screen_y / 8: attribute <= 11 never (floors, carpets, house fronts), >= 16 always (pews,
    /// candle stands, roofs, battlements), 12..15 depending on the screen row, decided here at mid-screen (a >= 14);
    /// the maps leave 12..25 unused. The map's CharacterDepth byte is the characters' class (church 11, so 14 there):
    /// a chip is in front when its attribute is more than 2 above it (the first value when the map lists several).
    pub fn chip_upper(&self, chip: u16) -> bool {
        let limit = self.char_depth.first().map(|d| *d as u16 + 3).unwrap_or(14);
        self.chips.get(chip as usize).is_some_and(|e| e[2] as u16 >= limit)
    }

    /// The chip's animation (overlay chips only: the frames are tiles of the rgba sheet).
    pub fn chip_anim(&self, chip: u16) -> Option<&super::editor2d::anim2d::ChipAnim> {
        let e = self.chips.get(chip as usize)?;
        if e[3] == 0 || e[4] & 0x10 == 0 {
            return None;
        }
        self.anims.get(e[3] as usize - 1).filter(|a| !a.frames.is_empty())
    }

    /// The chip that shows the same tile as `chip` (sheet tile, depth byte, orientation) with animation `anim`
    /// (1-based, 0 = none): an existing one, else a new chip.
    pub fn chip_with_anim(&mut self, chip: u16, anim: u8) -> Option<u16> {
        let mut e = *self.chips.get(chip as usize)?;
        e[3] = anim;
        if let Some(i) = self.chips.iter().position(|c| *c == e) {
            return Some(i as u16);
        }
        if self.chips.len() >= 0xFFFE {
            return None;
        }
        self.chips.push(e);
        self.anim_cells = None;
        Some((self.chips.len() - 1) as u16)
    }

    /// A new animation: `count` sheet tiles from (col, row) to the right, `dur` frames each. Its 1-based id.
    pub fn add_anim(&mut self, col: u8, row: u8, count: usize, dur: u32) -> Option<u8> {
        if self.anims.is_empty() || self.anims.len() >= 255 {
            return None; // no animation table in this map's file (85 maps), or full
        }
        let frames: Vec<(u16, u16, u32)> = (0..count).map(|k| (((col as usize + k) * 8) as u16, row as u16 * 8, dur.clamp(1, 255))).collect();
        self.anims.push(super::editor2d::anim2d::ChipAnim { len: frames.iter().map(|f| f.2).sum(), frames });
        self.anim_cells = None;
        Some(self.anims.len() as u8)
    }

    /// Does the map have animated chips?
    pub fn has_anims(&mut self) -> bool {
        self.anim_cells().iter().any(|c| c.4)
    }

    fn anim_cells(&mut self) -> &[(usize, usize, u16, bool, bool)] {
        if self.anim_cells.is_none() {
            let mut cells = Vec::new();
            let overlay_layers: Vec<usize> = (0..self.layers.len())
                .filter(|&li| !self.layers[li].base && !self.hidden.get(li).copied().unwrap_or(false))
                .collect();
            if let Some(&first_li) = overlay_layers.first() {
                let g = self.geom(first_li);
                for cy in 0..g.rows {
                    for cx in 0..g.cols {
                        let mut seen_lower = false;
                        let mut seen_upper = false;
                        for &li in &overlay_layers {
                            let chip = self.ids[self.layers[li].start + cy * g.cols + cx];
                            if chip == EMPTY {
                                continue;
                            }
                            let upper = self.chip_upper(chip);
                            let is_anim = self.chip_anim(chip).is_some();
                            if is_anim {
                                if upper {
                                    seen_upper = true;
                                } else {
                                    seen_lower = true;
                                }
                                cells.push(((g.ox + cx) * g.cell, (g.oy + cy) * g.cell, chip, upper, true));
                            } else if (upper && seen_upper) || (!upper && seen_lower) {
                                // Static overlay chip stacked on a higher layer above an animated chip:
                                // draw it after the animated chip so Overlay 2+ stays in front of Overlay 1.
                                cells.push(((g.ox + cx) * g.cell, (g.oy + cy) * g.cell, chip, upper, false));
                            }
                        }
                    }
                }
            }
            self.anim_cells = Some(cells);
        }
        self.anim_cells.as_deref().unwrap_or(&[])
    }

    /// The animated chips at frame `t` (plus any static overlay chips above them) as screen meshes:
    /// the ones under the characters (`upper` false) or over them.
    pub fn anim_shapes(&mut self, t: u64, upper: bool, to_screen: impl Fn(egui::Pos2) -> egui::Pos2) -> Vec<egui::Shape> {
        let cells: Vec<_> = self.anim_cells().iter().copied().filter(|c| c.3 == upper).collect();
        let mut out = Vec::new();
        for (x, y, chip, _, is_anim) in cells {
            let Some((col, row)) = (if is_anim {
                self.chip_anim(chip).and_then(|a| a.tile_at(t))
            } else {
                self.chips.get(chip as usize).map(|e| (e[0], e[1]))
            }) else {
                continue;
            };
            let flags = self.chips[chip as usize][4];
            let Some((tex, mut uv)) = self.tile_uv(col, row, flags, false) else { continue };
            // pull the corners into the tile by half a screen pixel (+ a bit): the viewer renders with MSAA, which
            // shades a partly covered edge pixel at its centre, up to half a pixel outside the quad, and nearest
            // sampling there picks a column of the neighbouring frame in the sheet (a thin line flashing by the flame)
            if let Some(t) = self.rgba_tex.as_ref() {
                let c = egui::pos2((uv[0].x + uv[2].x) / 2.0, (uv[0].y + uv[2].y) / 2.0);
                let texel = ((to_screen(egui::pos2(8.0, 0.0)).x - to_screen(egui::pos2(0.0, 0.0)).x) / 8.0).max(0.01);
                let inset = (0.6 / texel).clamp(1.0 / 16.0, 0.45);
                let (ex, ey) = (inset / t.size()[0] as f32, inset / t.size()[1] as f32);
                for p in uv.iter_mut() {
                    p.x += if p.x < c.x { ex } else { -ex };
                    p.y += if p.y < c.y { ey } else { -ey };
                }
            }
            let rect = egui::Rect::from_min_max(to_screen(egui::pos2(x as f32, y as f32)), to_screen(egui::pos2(x as f32 + 8.0, y as f32 + 8.0)));
            let mut mesh = egui::Mesh::with_texture(tex);
            for (pos, uv) in [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()].into_iter().zip(uv) {
                mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: egui::Color32::WHITE });
            }
            mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
            out.push(egui::Shape::mesh(mesh));
        }
        out
    }

    pub fn geom(&self, layer: usize) -> Geom {
        match self.layers.get(layer) {
            Some(l) if !l.base => Geom { cell: 8, ox: self.overlay.0, oy: self.overlay.1, cols: self.overlay.2, rows: self.overlay.3 },
            _ => Geom { cell: 16, ox: self.base.2, oy: self.base.3, cols: self.base.0, rows: self.base.1 },
        }
    }

    pub fn layer_name(&self, layer: usize) -> String {
        let Some(l) = self.layers.get(layer) else { return String::new() };
        let nth = self.layers[..layer].iter().filter(|o| o.base == l.base).count() + 1;
        if l.base {
            if nth == 1 { "Ground (16 px)".into() } else { format!("Ground {nth} (16 px)") }
        } else {
            format!("Overlay {nth} (8 px)")
        }
    }

    /// Cell of a layer under a map pixel.
    pub fn cell_at(&self, layer: usize, px: f32, py: f32) -> Option<(usize, usize)> {
        let g = self.geom(layer);
        let (cx, cy) = ((px / g.cell as f32).floor() as i64 - g.ox as i64, (py / g.cell as f32).floor() as i64 - g.oy as i64);
        (cx >= 0 && cy >= 0 && (cx as usize) < g.cols && (cy as usize) < g.rows).then_some((cx as usize, cy as usize))
    }

    pub fn index(&self, layer: usize, cx: usize, cy: usize) -> usize {
        self.layers[layer].start + cy * self.geom(layer).cols + cx
    }

    pub fn get(&self, layer: usize, cx: usize, cy: usize) -> u16 {
        self.ids.get(self.index(layer, cx, cy)).copied().unwrap_or(EMPTY)
    }

    /// What "no tile" is on a layer: the first ground layer has no empty cell, its chip 0 is the plain ground.
    pub fn blank(&self, layer: usize) -> u16 {
        if layer == 0 && self.layers.first().is_some_and(|l| l.base) { 0 } else { EMPTY }
    }

    /// Sets one cell; returns (index, old, new) when it changed.
    pub fn set(&mut self, layer: usize, cx: usize, cy: usize, chip: u16) -> Option<(usize, u16, u16)> {
        let g = self.geom(layer);
        if cx >= g.cols || cy >= g.rows || layer >= self.layers.len() {
            return None;
        }
        let i = self.index(layer, cx, cy);
        let old = self.ids[i];
        if old == chip {
            return None;
        }
        self.ids[i] = chip;
        self.refresh((g.ox + cx) * g.cell, (g.oy + cy) * g.cell, g.cell, g.cell);
        Some((i, old, chip))
    }

    /// Writes a value by its index in `ids` (undo / redo / loading saved edits).
    pub fn set_index(&mut self, index: usize, chip: u16) {
        if index >= self.ids.len() {
            return;
        }
        self.ids[index] = chip;
        if let Some(layer) = (0..self.layers.len()).rev().find(|l| self.layers[*l].start <= index) {
            let g = self.geom(layer);
            let rel = index - self.layers[layer].start;
            if g.cols > 0 && rel < g.cols * g.rows {
                self.refresh((g.ox + rel % g.cols) * g.cell, (g.oy + rel / g.cols) * g.cell, g.cell, g.cell);
            }
        }
    }

    pub fn changed(&self) -> Vec<(usize, u16)> {
        self.ids.iter().zip(&self.original).enumerate().filter(|(_, (a, b))| a != b).map(|(i, (a, _))| (i, *a)).collect()
    }

    pub fn change_count(&self) -> usize {
        self.ids.iter().zip(&self.original).filter(|(a, b)| a != b).count()
    }

    /// Recomposes a pixel rectangle and uploads it.
    fn refresh(&mut self, x: usize, y: usize, w: usize, h: usize) {
        let (x1, y1) = ((x + w).min(self.width), (y + h).min(self.height));
        if x >= x1 || y >= y1 {
            return;
        }
        self.compose(x, y, x1, y1);
        let cut = |img: &egui::ColorImage| {
            let mut part = egui::ColorImage::filled([x1 - x, y1 - y], egui::Color32::TRANSPARENT);
            for row in y..y1 {
                let src = row * self.width + x;
                let dst = (row - y) * (x1 - x);
                part.pixels[dst..dst + (x1 - x)].copy_from_slice(&img.pixels[src..src + (x1 - x)]);
            }
            part
        };
        let (part, upper) = (cut(&self.image), cut(&self.upper));
        if let Some(tex) = &mut self.tex {
            tex.set_partial([x, y], part, egui::TextureOptions::NEAREST);
        }
        if let Some(tex) = &mut self.upper_tex {
            tex.set_partial([x, y], upper, egui::TextureOptions::NEAREST);
        }
    }

    /// Source pixel of a chip for the tile pixel (u, v): the chip's orientation (flags & 0x0E) is a lookup of the
    /// eight ways to place a square tile (tools/map2d.py `transform`).
    fn chip_pixel(&self, chip: u16, base: bool, u: usize, v: usize) -> Option<egui::Color32> {
        let e = self.chips.get(chip as usize)?;
        let s = if base { 16 } else { 8 };
        let (su, sv) = orient_src((e[4] & 0x0E) >> 1, s - 1, u, v);
        let sheet = if base { self.rgb.as_ref()? } else { self.rgba.as_ref()? };
        let (x, y) = (e[0] as usize * s + su, e[1] as usize * s + sv);
        (x < sheet.size[0] && y < sheet.size[1]).then(|| sheet.pixels[y * sheet.size[0] + x])
    }

    fn compose(&mut self, x0: usize, y0: usize, x1: usize, y1: usize) {
        let w = self.width;
        self.anim_cells = None;
        for y in y0..y1 {
            for x in x0..x1 {
                self.image.pixels[y * w + x] = egui::Color32::BLACK;
                self.upper.pixels[y * w + x] = egui::Color32::TRANSPARENT;
            }
        }
        for li in 0..self.layers.len() {
            if self.hidden.get(li).copied().unwrap_or(false) {
                continue;
            }
            let layer = self.layers[li];
            let g = self.geom(li);
            if g.cols == 0 {
                continue;
            }
            for y in y0..y1 {
                let cy = y / g.cell;
                if cy < g.oy || cy - g.oy >= g.rows {
                    continue;
                }
                for x in x0..x1 {
                    let cx = x / g.cell;
                    if cx < g.ox || cx - g.ox >= g.cols {
                        continue;
                    }
                    let chip = self.ids[layer.start + (cy - g.oy) * g.cols + (cx - g.ox)];
                    if chip == EMPTY || (!layer.base && self.chip_anim(chip).is_some()) {
                        continue;
                    }
                    let Some(src) = self.chip_pixel(chip, layer.base, x % g.cell, y % g.cell) else { continue };
                    if self.chip_upper(chip) {
                        // over the characters: its own transparent image, premultiplied "over"
                        let dst = &mut self.upper.pixels[y * w + x];
                        if layer.base || src.a() == 255 {
                            *dst = egui::Color32::from_rgb(src.r(), src.g(), src.b());
                        } else if src.a() > 0 {
                            let k = 255 - src.a() as u32;
                            let mix = |s: u8, d: u8| (s as u32 + d as u32 * k / 255).min(255) as u8;
                            *dst = egui::Color32::from_rgba_premultiplied(mix(src.r(), dst.r()), mix(src.g(), dst.g()), mix(src.b(), dst.b()), mix(src.a(), dst.a()));
                        }
                        continue;
                    }
                    let dst = &mut self.image.pixels[y * w + x];
                    if layer.base || src.a() == 255 {
                        *dst = egui::Color32::from_rgb(src.r(), src.g(), src.b());
                    } else if src.a() > 0 {
                        // premultiplied source over an opaque destination
                        let k = 255 - src.a() as u32;
                        let mix = |s: u8, d: u8| (s as u32 + d as u32 * k / 255).min(255) as u8;
                        *dst = egui::Color32::from_rgb(mix(src.r(), dst.r()), mix(src.g(), dst.g()), mix(src.b(), dst.b()));
                    }
                }
            }
        }
    }

    /// Sheet texture and the four UV corners (top-left, top-right, bottom-right, bottom-left of the drawn tile).
    pub fn chip_uv(&self, chip: u16, base: bool) -> Option<(egui::TextureId, [egui::Pos2; 4])> {
        let e = self.chips.get(chip as usize)?;
        self.tile_uv(e[0], e[1], e[4], base)
    }

    /// Tiles of a sheet: (columns, rows).
    pub fn sheet_tiles(&self, base: bool) -> (usize, usize) {
        let s = if base { 16 } else { 8 };
        match if base { self.rgb.as_ref() } else { self.rgba.as_ref() } {
            Some(img) => ((img.size[0] / s).min(256), (img.size[1] / s).min(256)),
            None => (0, 0),
        }
    }

    /// The chip that shows sheet tile (col, row) in an orientation (0..7): an existing one, else a new chip.
    pub fn chip_for(&mut self, col: u8, row: u8, orientation: u8, base: bool) -> Option<u16> {
        let flags = ((orientation & 7) << 1) | if base { 0 } else { 0x10 };
        if let Some(i) = self.chips.iter().position(|e| e[0] == col && e[1] == row && e[4] & 0x1E == flags) {
            return Some(i as u16);
        }
        if self.chips.len() >= 0xFFFE {
            return None;
        }
        self.chips.push([col, row, 0, 0, flags]);
        Some((self.chips.len() - 1) as u16)
    }

    /// Chips created in the editor that the map uses, and the chip id each one gets in the saved file (new chips
    /// nobody uses are not written).
    pub fn new_chips(&self) -> (Vec<[u8; 5]>, std::collections::HashMap<u16, u16>) {
        let mut used: Vec<u16> = self.ids.iter().copied().filter(|c| *c != EMPTY && (*c as usize) >= self.retail_chips && (*c as usize) < self.chips.len()).collect();
        used.sort();
        used.dedup();
        let remap = used.iter().enumerate().map(|(i, c)| (*c, (self.retail_chips + i) as u16)).collect();
        (used.iter().map(|c| self.chips[*c as usize]).collect(), remap)
    }

    /// Sheet tile (col, row) with chip flags `flags`: texture and UV corners.
    pub fn tile_uv(&self, col: u8, row: u8, flags: u8, base: bool) -> Option<(egui::TextureId, [egui::Pos2; 4])> {
        let e = [col, row, 0, 0, flags];
        let tex = if base { self.rgb_tex.as_ref()? } else { self.rgba_tex.as_ref()? };
        let s = if base { 16.0 } else { 8.0 };
        let [tw, th] = tex.size();
        let (x0, y0) = (e[0] as f32 * s / tw as f32, e[1] as f32 * s / th as f32);
        let (x1, y1) = (x0 + s / tw as f32, y0 + s / th as f32);
        let (tl, tr, br, bl) = (egui::pos2(x0, y0), egui::pos2(x1, y0), egui::pos2(x1, y1), egui::pos2(x0, y1));
        // which source corner ends up at each drawn corner
        let uv = match e[4] & 0x0E {
            2 => [tr, br, bl, tl],
            4 => [br, bl, tl, tr],
            6 => [bl, tl, tr, br],
            8 => [tr, tl, bl, br],
            10 => [bl, br, tr, tl],
            12 => [tl, bl, br, tr],
            14 => [br, tr, tl, bl],
            _ => [tl, tr, br, bl],
        };
        Some((tex.id(), uv))
    }

    /// Sheet tile, orientation (0..7) of a chip.
    pub fn chip_parts(&self, chip: u16) -> Option<(u8, u8, u8)> {
        self.chips.get(chip as usize).map(|e| (e[0], e[1], (e[4] & 0x0E) >> 1))
    }

    pub fn sheet_image(&self, base: bool) -> Option<&egui::ColorImage> {
        if base { self.rgb.as_ref() } else { self.rgba.as_ref() }
    }

    /// Pixels of sheet tile (col, row).
    pub fn slot_pixels(&self, base: bool, col: usize, row: usize) -> Vec<egui::Color32> {
        match self.sheet_image(base) {
            Some(img) => tile_pixels(img, if base { 16 } else { 8 }, col, row),
            None => Vec::new(),
        }
    }

    /// Per sheet slot (row by row): free room for a new tile. A slot is taken when a chip of the game file shows it,
    /// a chip made in the editor that the map uses shows it, a tile was added there, or anything is drawn in it.
    pub fn free_mask(&self, base: bool) -> Vec<bool> {
        let (cols, rows) = self.sheet_tiles(base);
        let mut taken = vec![false; cols * rows];
        let kind = |e: &[u8; 5]| (e[4] & 0x10 == 0) == base;
        let mut mark = |e: &[u8; 5]| {
            if kind(e) && (e[0] as usize) < cols && (e[1] as usize) < rows {
                taken[e[1] as usize * cols + e[0] as usize] = true;
            }
        };
        for e in &self.chips[..self.retail_chips.min(self.chips.len())] {
            mark(e);
        }
        let mut used_new = vec![false; self.chips.len().saturating_sub(self.retail_chips)];
        for c in &self.ids {
            if let Some(u) = (*c as usize).checked_sub(self.retail_chips).and_then(|i| used_new.get_mut(i)) {
                *u = true;
            }
        }
        for (i, u) in used_new.iter().enumerate() {
            if *u {
                mark(&self.chips[self.retail_chips + i]);
            }
        }
        for t in self.custom.iter().filter(|t| t.base == base) {
            if (t.col as usize) < cols && (t.row as usize) < rows {
                taken[t.row as usize * cols + t.col as usize] = true;
            }
        }
        (0..rows * cols).map(|i| !taken[i] && tile_blank(&self.slot_pixels(base, i % cols, i / cols))).collect()
    }

    /// A slot that already holds exactly these pixels (tiles shared between maps are not copied twice).
    pub fn find_identical(&self, base: bool, px: &[egui::Color32]) -> Option<(u8, u8)> {
        let (cols, rows) = self.sheet_tiles(base);
        let q: Vec<egui::Color32> = px.iter().map(|c| quantise(*c, base)).collect();
        (0..rows).flat_map(|r| (0..cols).map(move |c| (c, r))).find_map(|(c, r)| {
            let here = self.slot_pixels(base, c, r);
            (!tile_blank(&here) && (here == px || here == q)).then_some((c as u8, r as u8))
        })
    }

    /// Free slots for a block of w x h tiles: a free rectangle when there is one (the picture stays together in
    /// the sheet), else the first free slots in sheet order. None when the sheet has too few free slots.
    pub fn free_block(&self, base: bool, w: usize, h: usize) -> Option<Vec<(u8, u8)>> {
        let (cols, rows) = self.sheet_tiles(base);
        let free = self.free_mask(base);
        let at = |c: usize, r: usize| free[r * cols + c];
        if w >= 1 && h >= 1 && w <= cols && h <= rows {
            for r in 0..=rows - h {
                for c in 0..=cols - w {
                    if (0..h).all(|dy| (0..w).all(|dx| at(c + dx, r + dy))) {
                        return Some((0..h).flat_map(|dy| (0..w).map(move |dx| ((c + dx) as u8, (r + dy) as u8))).collect());
                    }
                }
            }
        }
        let list: Vec<(u8, u8)> = (0..rows * cols).filter(|i| free[*i]).map(|i| ((i % cols) as u8, (i / cols) as u8)).take(w * h).collect();
        (list.len() == w * h).then_some(list)
    }

    /// Number of free slots of a sheet.
    pub fn free_count(&self, base: bool) -> usize {
        self.free_mask(base).iter().filter(|f| **f).count()
    }

    /// The chip that shows a chip's tile after a picture operation (OP_ constants), keeping its attribute and
    /// animation bytes; made when the map has none.
    pub fn chip_turned(&mut self, chip: u16, op: u8) -> Option<u16> {
        let e = *self.chips.get(chip as usize)?;
        let o = orient_then((e[4] & 0x0E) >> 1, op);
        let flags = (e[4] & !0x0E) | (o << 1);
        if let Some(i) = self.chips.iter().position(|x| x[0] == e[0] && x[1] == e[1] && x[2] == e[2] && x[3] == e[3] && x[4] == flags) {
            return Some(i as u16);
        }
        if self.chips.len() >= 0xFFFE {
            return None;
        }
        self.chips.push([e[0], e[1], e[2], e[3], flags]);
        Some((self.chips.len() - 1) as u16)
    }

    /// Shows only `layer`, or every layer again when it already is the only one shown.
    pub fn solo(&mut self, layer: usize) {
        let only = self.hidden.iter().enumerate().all(|(i, h)| *h == (i != layer));
        for (i, h) in self.hidden.iter_mut().enumerate() {
            *h = !only && i != layer;
        }
    }

    fn write_slot(&mut self, t: &SheetTile) {
        let s = if t.base { 16 } else { 8 };
        let Some(img) = (if t.base { self.rgb.as_mut() } else { self.rgba.as_mut() }) else { return };
        for v in 0..s {
            for u in 0..s {
                let (x, y) = (t.col as usize * s + u, t.row as usize * s + v);
                if x < img.size[0] && y < img.size[1] {
                    let c = t.pixels.get(v * s + u).copied().unwrap_or(egui::Color32::TRANSPARENT);
                    // the sheet pictures are kept premultiplied like the decoded PNGs (transparent = all zero)
                    img.pixels[y * img.size[0] + x] = if c.a() == 0 { egui::Color32::TRANSPARENT } else { c };
                }
            }
        }
    }

    /// Draws a tile into a sheet slot (quantised to the sheet's format) and redraws the map.
    pub fn put_slot(&mut self, ctx: &egui::Context, base: bool, col: u8, row: u8, pixels: &[egui::Color32]) {
        let t = SheetTile { base, col, row, pixels: pixels.iter().map(|c| quantise(*c, base)).collect() };
        self.write_slot(&t);
        self.custom.retain(|o| !(o.base == base && o.col == col && o.row == row));
        self.custom.push(t);
        self.upload_sheets(ctx);
    }

    /// Clears a slot drawn in the editor (refused while a chip of the map shows it).
    pub fn remove_slot(&mut self, ctx: &egui::Context, base: bool, col: u8, row: u8) -> bool {
        if !self.custom.iter().any(|t| t.base == base && t.col == col && t.row == row) || self.slot_in_map(base, col, row) {
            return false;
        }
        self.custom.retain(|o| !(o.base == base && o.col == col && o.row == row));
        let blank = SheetTile { base, col, row, pixels: vec![if base { egui::Color32::BLACK } else { egui::Color32::TRANSPARENT }; if base { 256 } else { 64 }] };
        self.write_slot(&blank);
        // chips made for it and used nowhere are dropped on save anyway
        self.upload_sheets(ctx);
        true
    }

    /// Whether a cell of the map shows sheet tile (col, row) in any orientation.
    pub fn slot_in_map(&self, base: bool, col: u8, row: u8) -> bool {
        self.ids.iter().any(|c| *c != EMPTY && self.chips.get(*c as usize).is_some_and(|e| e[0] == col && e[1] == row && (e[4] & 0x10 == 0) == base))
    }

    fn upload_sheets(&mut self, ctx: &egui::Context) {
        self.rgb_tex = self.rgb.clone().map(|i| ctx.load_texture(format!("map2d/{}/rgb", self.bg), i, egui::TextureOptions::NEAREST));
        self.rgba_tex = self.rgba.clone().map(|i| ctx.load_texture(format!("map2d/{}/rgba", self.bg), i, egui::TextureOptions::NEAREST));
        self.redraw(ctx);
    }

    /// Small picture of one layer (size px on the long side), drawn alone: the Layers panel's thumbnail.
    pub fn layer_thumb(&self, layer: usize, long: usize) -> egui::ColorImage {
        let (w, h) = if self.width >= self.height {
            (long, (long * self.height / self.width.max(1)).max(1))
        } else {
            ((long * self.width / self.height.max(1)).max(1), long)
        };
        let mut img = egui::ColorImage::filled([w, h], egui::Color32::TRANSPARENT);
        let Some(l) = self.layers.get(layer).copied() else { return img };
        let g = self.geom(layer);
        for ty in 0..h {
            for tx in 0..w {
                let (x, y) = (tx * self.width / w + self.width / w / 2, ty * self.height / h + self.height / h / 2);
                let (cx, cy) = (x / g.cell, y / g.cell);
                if cx < g.ox || cy < g.oy || cx - g.ox >= g.cols || cy - g.oy >= g.rows {
                    continue;
                }
                let chip = self.ids[l.start + (cy - g.oy) * g.cols + (cx - g.ox)];
                if chip == EMPTY {
                    continue;
                }
                if let Some(p) = self.chip_pixel(chip, l.base, x % g.cell, y % g.cell) {
                    img.pixels[ty * w + tx] = p;
                }
            }
        }
        img
    }

    /// Cells of a layer that hold a tile.
    pub fn layer_cells(&self, layer: usize) -> usize {
        let Some(l) = self.layers.get(layer) else { return 0 };
        let g = self.geom(layer);
        let blank = self.blank(layer);
        self.ids[l.start..l.start + g.cols * g.rows].iter().filter(|c| **c != EMPTY && **c != blank).count()
    }

    /// Edited cells of a layer.
    pub fn layer_changes(&self, layer: usize) -> usize {
        let Some(l) = self.layers.get(layer) else { return 0 };
        let g = self.geom(layer);
        let r = l.start..l.start + g.cols * g.rows;
        self.ids[r.clone()].iter().zip(&self.original[r]).filter(|(a, b)| a != b).count()
    }
}

/// Draws one chip into a screen rect.
pub fn paint_chip(painter: &egui::Painter, map: &TileMap, chip: u16, base: bool, rect: egui::Rect, tint: egui::Color32) {
    paint_uv(painter, map.chip_uv(chip, base), rect, tint);
}

/// Draws a sheet tile in an orientation (0..7) into a screen rect.
pub fn paint_tile(painter: &egui::Painter, map: &TileMap, col: u8, row: u8, orientation: u8, base: bool, rect: egui::Rect, tint: egui::Color32) {
    paint_uv(painter, map.tile_uv(col, row, (orientation & 7) << 1, base), rect, tint);
}

fn paint_uv(painter: &egui::Painter, quad: Option<(egui::TextureId, [egui::Pos2; 4])>, rect: egui::Rect, tint: egui::Color32) {
    let Some((tex, uv)) = quad else { return };
    let mut mesh = egui::Mesh::with_texture(tex);
    let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()];
    for (pos, uv) in corners.into_iter().zip(uv) {
        mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: tint });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(egui::Shape::mesh(mesh));
}

// ------------------------------------------------------------------------------------------------- collision
pub const BLOCKED: u8 = 1;
pub const FLAG_ENTER_UP: u8 = 0x20;
pub const FLAG_ENTER_DOWN: u8 = 0x40;
pub const FLAG_LEDGE_DROP: u8 = 0x80;

pub struct CollGrid {
    pub index: usize,
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    /// file offset of the first cell in leveldmap.bxon (2 bytes per cell: flags, zone); 0 for newly added grids
    pub offset: usize,
    pub flags: Vec<u8>,
    pub original: Vec<u8>,
    pub zones: Vec<u8>,
    pub tex: Option<egui::TextureHandle>,
    /// leveldmap.bxon 60-byte grid header metadata
    pub gid: u16,
    /// elevation class (0 = ground, 3/6/10/11 = rooftops/plateaus, 100+ = stairs/ladder/ledge transition)
    pub depth: u16,
    /// 0 = Floor/Rooftop/Rope, 1 = Side stairs, 2 = Vertical stairs, 3 = Ladder, 4 = Climb/Vine, 5 = Drop/Ledge, 6 = Special
    pub grid_type: u16,
    /// 0x4000 = normal, 0x4002 = ladder climb-up, 0x4001 = ladder climb-down
    pub sub: u16,
    /// connected depths from the +0x18 link struct (for stairs / ladders / climbs)
    pub from_depth: Option<u16>,
    pub to_depth: Option<u16>,
    /// newly created in the editor (saved in `new_grids` and appended to leveldmap.bxon on Save to mod)
    pub is_new: bool,
    /// retail header values for change detection & revert: (x, y, depth, grid_type, sub, from_depth, to_depth)
    pub orig_meta: (usize, usize, u16, u16, u16, Option<u16>, Option<u16>),
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).filter_map(|i| u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()).collect()
}

pub fn hex_bytes(bs: &[u8]) -> String {
    let mut s = String::with_capacity(bs.len() * 2);
    for b in bs {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

pub fn flag_color(f: u8) -> egui::Color32 {
    if f == 0 {
        egui::Color32::TRANSPARENT
    } else if f == BLOCKED {
        egui::Color32::from_rgba_unmultiplied(235, 60, 60, 120)
    } else if f == FLAG_ENTER_UP {
        egui::Color32::from_rgba_unmultiplied(60, 235, 110, 165)
    } else if f == FLAG_ENTER_DOWN {
        egui::Color32::from_rgba_unmultiplied(60, 210, 255, 165)
    } else if f == FLAG_LEDGE_DROP {
        egui::Color32::from_rgba_unmultiplied(235, 80, 220, 165)
    } else if f & BLOCKED != 0 {
        egui::Color32::from_rgba_unmultiplied(235, 60, 200, 130)
    } else {
        // directional edge bits (0x02, 0x04, 0x08, 0x10) and combinations
        egui::Color32::from_rgba_unmultiplied(255, 195, 50, 150)
    }
}

impl CollGrid {
    pub fn parse(list: &serde_json::Value) -> Vec<CollGrid> {
        let n = |v: &serde_json::Value| v.as_u64().unwrap_or(0) as usize;
        list.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|g| {
                        let flags = unhex(g["flags"].as_str()?);
                        let (w, h) = (n(&g["w"]), n(&g["h"]));
                        let (x, y) = (n(&g["x"]), n(&g["y"]));
                        let index = n(&g["index"]);
                        let mut zones = unhex(g["zones"].as_str().unwrap_or(""));
                        if zones.len() != w * h {
                            zones = vec![0xFF; w * h];
                        }
                        (flags.len() == w * h && w > 0).then(|| CollGrid {
                            index,
                            x,
                            y,
                            w,
                            h,
                            offset: n(&g["offset"]),
                            original: flags.clone(),
                            flags,
                            zones,
                            tex: None,
                            gid: g["gid"].as_u64().unwrap_or(index as u64) as u16,
                            depth: g["depth"].as_u64().unwrap_or(0) as u16,
                            grid_type: g["grid_type"].as_u64().unwrap_or(0) as u16,
                            sub: g["sub"].as_u64().unwrap_or(0x4000) as u16,
                            from_depth: g["from_depth"].as_u64().map(|v| v as u16),
                            to_depth: g["to_depth"].as_u64().map(|v| v as u16),
                            is_new: false,
                            orig_meta: (x, y, 0, 0, 0x4000, None, None),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Reads the 60-byte grid headers (and optional +0x18 depth-link structs) directly from
    /// `game_data/packs/level2d/<level>/leveldmap.bxon` so ladders, stairs, ledges, and elevation
    /// depths are known even on already-exported maps.
    pub fn enrich_from_dmap(grids: &mut [CollGrid], root: &Path, level: &str) {
        let Ok(d) = std::fs::read(root.join("game_data/packs/level2d").join(level).join("leveldmap.bxon")) else {
            return;
        };
        if d.len() < 0x4C {
            return;
        }
        let r16 = |o: usize| d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
        let r32 = |o: usize| d.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let (Some(count), Some(rel)) = (r32(0x3C), r32(0x40)) else { return };
        let base = 0x40 + rel as usize;
        for g in grids.iter_mut() {
            if g.is_new || g.index >= count as usize {
                continue;
            }
            let at = base + 60 * g.index;
            if at + 60 > d.len() {
                continue;
            }
            if let (Some(gid), Some(depth), Some(ty), Some(sub)) = (r16(at + 0x2C), r16(at + 0x2E), r16(at + 0x38), r16(at + 0x3A)) {
                g.gid = gid;
                g.depth = depth;
                g.grid_type = ty;
                g.sub = sub;
            }
            if let (Some(cnt), Some(lrel)) = (r32(at + 0x18), r32(at + 0x1C))
                && cnt > 0
            {
                let lp = at + 0x1C + lrel as usize;
                if let (Some(fd), Some(td)) = (r16(lp), r16(lp + 2)) {
                    g.from_depth = Some(fd);
                    g.to_depth = Some(td);
                }
            }
            g.orig_meta = (g.x, g.y, g.depth, g.grid_type, g.sub, g.from_depth, g.to_depth);
        }
    }

    pub fn is_hidden_twin(&self) -> bool {
        self.grid_type == 3 && self.sub == 0x4001
    }

    pub fn kind_name(&self) -> String {
        let base = match self.grid_type {
            0 => return if self.depth == 0 { "Ground (L0)".into() } else { format!("Level {}", self.depth) },
            1 => "Side stairs",
            2 => "Stairs",
            3 => "Ladder",
            4 => "Climb",
            5 => "Drop ledge",
            6 => "Special floor",
            _ => "Grid",
        };
        match (self.from_depth, self.to_depth) {
            (Some(a), Some(b)) => format!("{base} (L{a}\u{2192}L{b})"),
            _ => base.to_string(),
        }
    }

    pub fn outline_color(&self) -> egui::Color32 {
        match self.grid_type {
            3 => egui::Color32::from_rgb(70, 220, 255),  // Ladder: cyan
            1 | 2 => egui::Color32::from_rgb(255, 180, 60), // Stairs: amber
            4 => egui::Color32::from_rgb(90, 235, 130),  // Climb/Vine: green
            5 => egui::Color32::from_rgb(235, 95, 225),  // Drop/Ledge: magenta
            _ => egui::Color32::from_white_alpha(110),   // Floor/Rooftop/Rope
        }
    }

    pub fn new_ladder_pair(next_index: usize, next_gid: u16, x: usize, y: usize, h: usize, from_depth: u16, to_depth: u16) -> (CollGrid, CollGrid) {
        let h_up = h.max(4);
        let h_dn = (h_up - 1).max(3);
        let build = |index: usize, gid: u16, gh: usize, sub: u16| -> CollGrid {
            let w = 4;
            let mut flags = vec![0u8; w * gh];
            let mut zones = vec![0xFFu8; w * gh];
            for row in 0..gh {
                flags[row * w] = BLOCKED;
                flags[row * w + 3] = BLOCKED;
                if row == 0 {
                    flags[row * w + 1] = FLAG_ENTER_UP;
                    flags[row * w + 2] = FLAG_ENTER_UP;
                } else if row + 1 == gh {
                    flags[row * w + 1] = FLAG_ENTER_DOWN;
                    flags[row * w + 2] = FLAG_ENTER_DOWN;
                    if sub == 0x4001 {
                        zones[row * w + 1] = 0x11;
                        zones[row * w + 2] = 0x11;
                    }
                } else {
                    if row == 1 && sub == 0x4002 {
                        zones[row * w + 1] = 0x11;
                        zones[row * w + 2] = 0x11;
                    } else if !(row == 1 && sub == 0x4001) {
                        zones[row * w + 1] = 0x00;
                        zones[row * w + 2] = 0x00;
                    }
                }
            }
            CollGrid {
                index,
                x,
                y,
                w,
                h: gh,
                offset: 0,
                original: flags.clone(),
                flags,
                zones,
                tex: None,
                gid,
                depth: 100,
                grid_type: 3,
                sub,
                from_depth: Some(from_depth),
                to_depth: Some(to_depth),
                is_new: true,
                orig_meta: (x, y, 100, 3, sub, Some(from_depth), Some(to_depth)),
            }
        };
        (build(next_index, next_gid, h_up, 0x4002), build(next_index + 1, next_gid + 1, h_dn, 0x4001))
    }

    pub fn new_stairs(index: usize, gid: u16, x: usize, y: usize, w: usize, h: usize, from_depth: u16, to_depth: u16) -> CollGrid {
        let (w, h) = (w.max(4), h.max(4));
        let mut flags = vec![0u8; w * h];
        for row in 0..h {
            flags[row * w] = BLOCKED;
            flags[row * w + w - 1] = BLOCKED;
            if row == 0 {
                for col in 1..w - 1 {
                    flags[col] = FLAG_ENTER_UP;
                }
            } else if row + 1 == h {
                for col in 1..w - 1 {
                    flags[row * w + col] = FLAG_ENTER_DOWN;
                }
            }
        }
        CollGrid {
            index,
            x,
            y,
            w,
            h,
            offset: 0,
            original: flags.clone(),
            flags,
            zones: vec![0xFF; w * h],
            tex: None,
            gid,
            depth: 100,
            grid_type: 2,
            sub: 0x4000,
            from_depth: Some(from_depth),
            to_depth: Some(to_depth),
            is_new: true,
            orig_meta: (x, y, 100, 2, 0x4000, Some(from_depth), Some(to_depth)),
        }
    }

    pub fn new_rope_bridge(index: usize, gid: u16, x: usize, y: usize, w: usize, h: usize, depth: u16) -> CollGrid {
        let (w, h) = (w.max(4), h.max(4));
        let mut flags = vec![0u8; w * h];
        if h >= w {
            // Vertical rope bridge: walls on left and right edges, walkable down the center
            for row in 0..h {
                flags[row * w] = BLOCKED;
                flags[row * w + w - 1] = BLOCKED;
            }
        } else {
            // Horizontal rope bridge: walls on top and bottom edges, walkable across the center
            for col in 0..w {
                flags[col] = BLOCKED;
                flags[(h - 1) * w + col] = BLOCKED;
            }
        }
        CollGrid {
            index,
            x,
            y,
            w,
            h,
            offset: 0,
            original: flags.clone(),
            flags,
            zones: vec![0xFF; w * h],
            tex: None,
            gid,
            depth,
            grid_type: 0,
            sub: 0x4000,
            from_depth: None,
            to_depth: None,
            is_new: true,
            orig_meta: (x, y, depth, 0, 0x4000, None, None),
        }
    }

    pub fn new_drop_ledge(index: usize, gid: u16, x: usize, y: usize, w: usize, h: usize) -> CollGrid {
        let (w, h) = (w.max(2), h.max(2));
        let flags = vec![0u8; w * h];
        CollGrid {
            index,
            x,
            y,
            w,
            h,
            offset: 0,
            original: flags.clone(),
            flags,
            zones: vec![0xFF; w * h],
            tex: None,
            gid,
            depth: 100,
            grid_type: 5,
            sub: 0x4000,
            from_depth: None,
            to_depth: None,
            is_new: true,
            orig_meta: (x, y, 100, 5, 0x4000, None, None),
        }
    }

    pub fn resize_new(&mut self, new_w: usize, new_h: usize) {
        if !self.is_new {
            return;
        }
        let (nw, nh) = (new_w.clamp(2, 128), new_h.clamp(2, 128));
        if nw == self.w && nh == self.h {
            return;
        }
        self.w = nw;
        self.h = nh;
        if self.grid_type == 3 {
            // Regenerate ladder flags & zones cleanly for the new height
            let mut flags = vec![0u8; nw * nh];
            let mut zones = vec![0xFFu8; nw * nh];
            for row in 0..nh {
                flags[row * nw] = BLOCKED;
                flags[row * nw + nw - 1] = BLOCKED;
                if row == 0 {
                    for col in 1..nw - 1 { flags[col] = FLAG_ENTER_UP; }
                } else if row + 1 == nh {
                    for col in 1..nw - 1 {
                        flags[row * nw + col] = FLAG_ENTER_DOWN;
                        if self.sub == 0x4001 { zones[row * nw + col] = 0x11; }
                    }
                } else {
                    for col in 1..nw - 1 {
                        if row == 1 && self.sub == 0x4002 {
                            zones[row * nw + col] = 0x11;
                        } else if !(row == 1 && self.sub == 0x4001) {
                            zones[row * nw + col] = 0x00;
                        }
                    }
                }
            }
            self.flags = flags.clone();
            self.original = flags;
            self.zones = zones;
        } else if self.grid_type == 2 {
            // Regenerate stairs flags cleanly
            let mut flags = vec![0u8; nw * nh];
            for row in 0..nh {
                flags[row * nw] = BLOCKED;
                flags[row * nw + nw - 1] = BLOCKED;
                if row == 0 {
                    for col in 1..nw - 1 { flags[col] = FLAG_ENTER_UP; }
                } else if row + 1 == nh {
                    for col in 1..nw - 1 { flags[row * nw + col] = FLAG_ENTER_DOWN; }
                }
            }
            self.flags = flags.clone();
            self.original = flags;
            self.zones = vec![0xFF; nw * nh];
        } else {
            let mut nf = vec![0u8; nw * nh];
            let nz = vec![0xFFu8; nw * nh];
            for row in 0..nh.min(self.flags.len() / self.w.max(1)) {
                for col in 0..nw {
                    if let Some(&f) = self.flags.get(row * nw + col) {
                        nf[row * nw + col] = f;
                    }
                }
            }
            self.flags = nf.clone();
            self.original = nf;
            self.zones = nz;
        }
        self.tex = None;
    }

    pub fn meta_changed(&self) -> bool {
        !self.is_new && (self.x, self.y, self.depth, self.grid_type, self.sub, self.from_depth, self.to_depth) != self.orig_meta
    }

    fn image(&self) -> egui::ColorImage {
        let mut img = egui::ColorImage::filled([self.w, self.h], egui::Color32::TRANSPARENT);
        for (p, f) in img.pixels.iter_mut().zip(&self.flags) {
            *p = flag_color(*f);
        }
        img
    }

    /// One texel per cell, drawn stretched over the grid.
    pub fn texture(&mut self, ctx: &egui::Context, level: &str) -> egui::TextureId {
        if self.tex.is_none() {
            self.tex = Some(ctx.load_texture(format!("coll2d/{level}/{}", self.index), self.image(), egui::TextureOptions::NEAREST));
        }
        self.tex.as_ref().map(|t| t.id()).unwrap_or_default()
    }

    pub fn cell_at(&self, cx: i64, cy: i64) -> Option<usize> {
        let (x, y) = (cx - self.x as i64, cy - self.y as i64);
        (x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h).then(|| y as usize * self.w + x as usize)
    }

    /// Sets a cell's flag byte; returns (cell, old, new) when it changed.
    pub fn set(&mut self, cell: usize, value: u8) -> Option<(usize, u8, u8)> {
        let old = *self.flags.get(cell)?;
        if old == value {
            return None;
        }
        self.flags[cell] = value;
        if let Some(tex) = &mut self.tex {
            let one = egui::ColorImage::filled([1, 1], flag_color(value));
            tex.set_partial([cell % self.w, cell / self.w], one, egui::TextureOptions::NEAREST);
        }
        Some((cell, old, value))
    }

    pub fn change_count(&self) -> usize {
        if self.is_new {
            1
        } else {
            self.flags.iter().zip(&self.original).filter(|(a, b)| a != b).count() + usize::from(self.meta_changed())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Turning what is drawn: the new orientation must show at p what the old one showed at op(p).
    #[test]
    fn orient_then_matches_the_pixel_lookup() {
        let m = 15;
        for a in 0..8u8 {
            for op in 0..8u8 {
                let b = orient_then(a, op);
                for v in 0..16 {
                    for u in 0..16 {
                        let (pu, pv) = orient_src(op, m, u, v);
                        assert_eq!(orient_src(b, m, u, v), orient_src(a, m, pu, pv), "a {a} op {op} at ({u}, {v})");
                    }
                }
            }
        }
    }

    #[test]
    fn four_quarter_turns_and_two_mirrors_are_nothing() {
        for a in 0..8u8 {
            let mut o = a;
            for _ in 0..4 {
                o = orient_then(o, OP_ROTATE_RIGHT);
            }
            assert_eq!(o, a);
            assert_eq!(orient_then(orient_then(a, OP_MIRROR), OP_MIRROR), a);
            assert_eq!(orient_then(orient_then(a, OP_ROTATE_LEFT), OP_ROTATE_RIGHT), a);
        }
        assert_eq!(orient_then(0, OP_ROTATE_RIGHT), 3);
        assert_eq!(orient_then(0, OP_FLIP), 5);
    }

    /// A block brush turns like a picture: a 3 x 2 block rotated right is 2 x 3, its old bottom-left cell on top-left.
    #[test]
    fn block_cells_follow_the_turn() {
        assert!(op_swaps_axes(OP_ROTATE_RIGHT) && !op_swaps_axes(OP_MIRROR));
        assert_eq!(op_source_cell(OP_ROTATE_RIGHT, 3, 2, 0, 0), (0, 1));
        assert_eq!(op_source_cell(OP_ROTATE_RIGHT, 3, 2, 1, 0), (0, 0));
        assert_eq!(op_source_cell(OP_ROTATE_RIGHT, 3, 2, 0, 2), (2, 1));
        assert_eq!(op_source_cell(OP_MIRROR, 3, 2, 0, 0), (2, 0));
        assert_eq!(op_source_cell(OP_FLIP, 3, 2, 0, 0), (0, 1));
        // every source cell is used once
        for op in 0..8u8 {
            let (w, h) = (4, 3);
            let (nw, nh) = if op_swaps_axes(op) { (h, w) } else { (w, h) };
            let mut seen = std::collections::HashSet::new();
            for oy in 0..nh {
                for ox in 0..nw {
                    assert!(seen.insert(op_source_cell(op, w, h, ox, oy)));
                }
            }
        }
    }

    #[test]
    fn quantise_matches_the_texture_encoder() {
        // tools/texture_tool.py: RGB565 rounds to 5 / 6 bits and decodes v * 255 // max
        let q = quantise(egui::Color32::from_rgb(30, 200, 60), true);
        assert_eq!((q.r(), q.g(), q.b()), (32, 198, 57));
        assert_eq!(quantise(egui::Color32::from_rgba_unmultiplied(255, 0, 0, 100), false), egui::Color32::TRANSPARENT);
    }
}
