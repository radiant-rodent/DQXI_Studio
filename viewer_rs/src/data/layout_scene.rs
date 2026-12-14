//! BFLYT scene: the pane tree with its real transforms, materials, windows and parts,
//! flattened into quads the layout panel paints in game order.
//!
//! Everything is read from the layout JSON's `raw_sections` (the exact section bytes),
//! so the preview follows the binary the console reads, not a re-interpretation:
//!
//! * children are placed relative to their parent's origin (`pas1`/`pae1` nesting),
//!   plus the parent-anchor bits in `base_pos >> 4` (verified in `Ui_LayoutElement_UpdateTransformFlags`);
//! * the pane's base-position low nibble picks which corner/edge sits on that origin
//!   (bits 0-1 horizontal: 0 centre, 1 left, 2 right; bits 2-3 vertical: 0 centre,
//!   1 top, 2 bottom). Layout space is y-up with (0,0) at the screen centre;
//! * full 3x4 local transform `T(tx,ty,tz) * Rz(rz) * Ry(ry) * Rx(rx) * S(sx,sy,1)`;
//! * flags bit 0 = visible, bit 1 = alpha is passed on to the children;
//! * materials decode `black`/`white` color interpolation, `texSRT`, wrap/filter modes,
//!   blend modes (`Normal`/`Additive`/`Subtract`), and secondary mask textures;
//! * pictures use their material's texture map(s), `texSRT`, and vertex colours;
//! * windows honor `wflags` (`(wflags >> 2) & 3` Around / Horizontal / HorizontalNoContent,
//!   `wflags & 0x10` skip content, `wflags & 0x02` apply content vertex color to frame);
//! * parts (`prt1`) embed another layout (same archive first, then shared fallback),
//!   loaded through a callback returning `(json, arc_rel)`.

use eframe::egui::{Color32, Pos2};
use serde_json::Value;

use crate::data::layout_anim::AnimOverrides;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum BlendMode {
    #[default]
    Normal,
    Additive,
    Subtract,
}

/// Row-major 3x4 affine matrix matching NW4C `nw::math::MTX34`.
#[derive(Clone, Copy, Debug)]
pub struct Mat34 {
    pub m: [f32; 12],
}

impl Mat34 {
    pub const IDENTITY: Mat34 = Mat34 {
        m: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
    };

    /// Local transform: `T(t) * Rz(rot[2]) * Ry(rot[1]) * Rx(rot[0]) * S(s[0], s[1], 1)`.
    pub fn local(t: [f32; 3], rot_deg: [f32; 3], s: [f32; 2]) -> Mat34 {
        let (sx_r, cx_r) = rot_deg[0].to_radians().sin_cos();
        let (sy_r, cy_r) = rot_deg[1].to_radians().sin_cos();
        let (sz_r, cz_r) = rot_deg[2].to_radians().sin_cos();

        let sx = s[0];
        let sy = s[1];

        let m00 = sx * (cy_r * cz_r);
        let m01 = sy * (sx_r * sy_r * cz_r - cx_r * sz_r);
        let m02 = cx_r * sy_r * cz_r + sx_r * sz_r;

        let m10 = sx * (cy_r * sz_r);
        let m11 = sy * (cx_r * cz_r + sx_r * sy_r * sz_r);
        let m12 = cx_r * sy_r * sz_r - sx_r * cz_r;

        let m20 = -sx * sy_r;
        let m21 = sy * (sx_r * cy_r);
        let m22 = cx_r * cy_r;

        Mat34 {
            m: [m00, m01, m02, t[0], m10, m11, m12, t[1], m20, m21, m22, t[2]],
        }
    }

    pub fn then(self, c: Mat34) -> Mat34 {
        let a = &self.m;
        let b = &c.m;
        Mat34 {
            m: [
                a[0] * b[0] + a[1] * b[4] + a[2] * b[8],
                a[0] * b[1] + a[1] * b[5] + a[2] * b[9],
                a[0] * b[2] + a[1] * b[6] + a[2] * b[10],
                a[0] * b[3] + a[1] * b[7] + a[2] * b[11] + a[3],
                a[4] * b[0] + a[5] * b[4] + a[6] * b[8],
                a[4] * b[1] + a[5] * b[5] + a[6] * b[9],
                a[4] * b[2] + a[5] * b[6] + a[6] * b[10],
                a[4] * b[3] + a[5] * b[7] + a[6] * b[11] + a[7],
                a[8] * b[0] + a[9] * b[4] + a[10] * b[8],
                a[8] * b[1] + a[9] * b[5] + a[10] * b[9],
                a[8] * b[2] + a[9] * b[6] + a[10] * b[10],
                a[8] * b[3] + a[9] * b[7] + a[10] * b[11] + a[11],
            ],
        }
    }

    pub fn apply(&self, x: f32, y: f32) -> Pos2 {
        Pos2::new(self.m[0] * x + self.m[1] * y + self.m[3], self.m[4] * x + self.m[5] * y + self.m[7])
    }

    pub fn scale_x(&self) -> f32 {
        self.m[0].hypot(self.m[4])
    }

    pub fn scale_y(&self) -> f32 {
        self.m[1].hypot(self.m[5])
    }

    /// Maps a delta `(dx, dy)` in layout world space back into local XY coordinates.
    pub fn inv_delta_2d(&self, dx: f32, dy: f32) -> (f32, f32) {
        let det = self.m[0] * self.m[5] - self.m[1] * self.m[4];
        if det.abs() < 1e-6 {
            return (dx, dy);
        }
        ((self.m[5] * dx - self.m[1] * dy) / det, (-self.m[4] * dx + self.m[0] * dy) / det)
    }
}

/// One textured or coloured quad. Corners are TL, TR, BL, BR in layout space (y-up).
#[derive(Clone, Debug)]
pub struct Quad {
    pub pane: String,
    pub kind: String,
    pub pane_index: Option<usize>,
    pub corners: [Pos2; 4],
    pub uv: [Pos2; 4],
    pub colors: [Color32; 4],
    pub texture: Option<String>,
    pub tex_arc: String,
    pub black: Color32,
    pub white: Color32,
    pub wrap: (u8, u8),
    pub linear: bool,
    pub blend: BlendMode,
    pub texture2: Option<String>,
    pub text: Option<TextDraw>,
    /// False when the pane (or an ancestor) has its visible flag cleared.
    pub visible: bool,
    /// Part nesting depth (0 = this layout).
    pub depth: usize,
    /// Outline only (null panes, bounding panes, parts).
    pub frame_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AutofitMode {
    #[default]
    None,
    SingleLine,
    MultiLine,
    FixedLevel(u8),
}

impl AutofitMode {
    pub fn parse(user_data: &[u8]) -> Self {
        if user_data.len() >= 3 && user_data[0] == b'f' && (user_data[1] == b'i' || user_data[1] == b'l') {
            match user_data[2] {
                b't' => AutofitMode::SingleLine,
                b'm' => AutofitMode::MultiLine,
                b'0'..=b'4' => AutofitMode::FixedLevel(user_data[2] - b'0'),
                _ => AutofitMode::None,
            }
        } else {
            AutofitMode::None
        }
    }
}

#[derive(Clone, Debug)]
pub struct TextDraw {
    pub text: String,
    /// Glyph height in layout units (already scaled by the pane transform).
    pub size: f32,
    pub top: Color32,
    pub bottom: Color32,
    pub black: Color32,
    pub white: Color32,
    /// Glyph width in layout units (font size x, scaled).
    pub size_x: f32,
    /// Extra spacing between characters / lines, in layout units.
    pub char_space: f32,
    pub line_space: f32,
    /// Font file from the layout's `fnl1` list, e.g. `2D9.bffnt`.
    pub font: Option<String>,
    /// 0 centre, 1 left/top, 2 right/bottom: where the text block sits in the pane.
    pub h_align: u8,
    pub v_align: u8,
    /// Line alignment inside the block: 0 follow `h_align`, 1 left, 2 centre, 3 right.
    pub line_align: u8,
    pub autofit: AutofitMode,
    pub pane_w: f32,
    pub pane_h: f32,
}

/// Metadata for one pane at `depth == 0`, used by the scene tree, hit testing, and 2D gizmos.
#[derive(Clone, Debug)]
pub struct PaneNode {
    pub index: usize,
    pub name: String,
    pub kind: String,
    pub tree_depth: usize,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub visible: bool,
    pub effective_visible: bool,
    pub flags: u8,
    pub alpha: u8,
    pub size: [f32; 2],
    pub corners: [Pos2; 4],
    pub pivot: Pos2,
    pub parent_xf: Mat34,
    pub world_xf: Mat34,
    pub text_preview: String,
    pub part_name: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub width: f32,
    pub height: f32,
    pub quads: Vec<Quad>,
    pub panes: Vec<PaneNode>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug)]
struct Material {
    name: String,
    texture: Option<usize>,
    texture2: Option<usize>,
    black: Color32,
    white: Color32,
    wrap_s: u8,
    wrap_t: u8,
    linear: bool,
    srt: Option<[f32; 5]>,
    blend: BlendMode,
}

struct Ctx<'a> {
    arc_rel: String,
    textures: Vec<String>,
    materials: Vec<Material>,
    texts: Vec<String>,
    fonts: Vec<String>,
    anim: Option<&'a AnimOverrides>,
    load_part: &'a mut dyn FnMut(&str) -> Option<(Value, String)>,
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).unwrap_or(0)
}
fn i16_at(b: &[u8], o: usize) -> i16 {
    u16_at(b, o) as i16
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).unwrap_or(0)
}
fn f32_at(b: &[u8], o: usize) -> f32 {
    f32::from_bits(u32_at(b, o))
}
fn rgba_at(b: &[u8], o: usize) -> Color32 {
    match b.get(o..o + 4) {
        Some(s) => Color32::from_rgba_unmultiplied(s[0], s[1], s[2], s[3]),
        None => Color32::WHITE,
    }
}
fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}
fn mul_alpha(c: Color32, alpha: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), ((c.a() as f32) * alpha).round().clamp(0.0, 255.0) as u8)
}
fn mul_rgba(a: Color32, b: Color32) -> Color32 {
    let m = |x: u8, y: u8| ((x as u32 * y as u32) / 255) as u8;
    Color32::from_rgba_unmultiplied(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()), m(a.a(), b.a()))
}

const TRANSPARENT_BLACK: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 0);

const PANES: [&str; 6] = ["pan1", "pic1", "txt1", "wnd1", "bnd1", "prt1"];

/// Section list (magic, payload without the 8-byte section header).
fn sections(json: &Value) -> Vec<(String, Vec<u8>)> {
    json.get("raw_sections")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .map(|s| {
                    let magic = s.get("magic").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let hex = s.get("payload_hex").and_then(|v| v.as_str()).unwrap_or("");
                    let bytes = (0..hex.len() / 2)
                        .filter_map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok())
                        .collect();
                    (magic, bytes)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn materials(secs: &[(String, Vec<u8>)], anim: Option<&AnimOverrides>) -> Vec<Material> {
    let Some((_, p)) = secs.iter().find(|(m, _)| m == "mat1") else { return Vec::new() };
    let count = u16_at(p, 0) as usize;
    (0..count)
        .map(|i| {
            // offsets are relative to the section start; the payload starts 8 bytes in
            let at = (u32_at(p, 4 + 4 * i) as usize).saturating_sub(8);
            if at + 40 > p.len() {
                return Material {
                    name: String::new(),
                    texture: None,
                    texture2: None,
                    black: TRANSPARENT_BLACK,
                    white: Color32::WHITE,
                    wrap_s: 0,
                    wrap_t: 0,
                    linear: true,
                    srt: None,
                    blend: BlendMode::Normal,
                };
            }
            let name = cstr(&p[at..at + 28]);
            let mut black = rgba_at(p, at + 28);
            let mut white = rgba_at(p, at + 32);
            let flags = u32_at(p, at + 36);
            let ntex = (flags & 3) as usize;
            let nsrt = ((flags >> 2) & 3) as usize;
            let ncg = ((flags >> 4) & 3) as usize;
            let ntev = ((flags >> 6) & 7) as usize;

            let mut cur = at + 40;
            let mut texture = None;
            let mut texture2 = None;
            let mut wrap_s = 0u8;
            let mut wrap_t = 0u8;
            let mut linear = true;
            for ti in 0..ntex {
                if cur + 4 <= p.len() {
                    let tex_idx = u16_at(p, cur) as usize;
                    if ti == 0 {
                        texture = Some(tex_idx);
                        let b2 = p[cur + 2];
                        let b3 = p[cur + 3];
                        wrap_s = b2 & 3;
                        wrap_t = b3 & 3;
                        linear = ((b2 >> 2) & 3) != 0 || ((b3 >> 2) & 3) != 0;
                    } else if ti == 1 {
                        texture2 = Some(tex_idx);
                    }
                }
                cur += 4;
            }

            let mut srt = None;
            for si in 0..nsrt {
                if cur + 20 <= p.len() {
                    let s = [
                        f32_at(p, cur),
                        f32_at(p, cur + 4),
                        f32_at(p, cur + 8),
                        f32_at(p, cur + 12),
                        f32_at(p, cur + 16),
                    ];
                    if si == 0 {
                        srt = Some(s);
                    }
                }
                cur += 20;
            }
            cur += ncg * 8;
            cur += ntev * 4;
            if (flags & 0x200) != 0 {
                cur += 8;
            }
            let mut blend = BlendMode::Normal;
            if (flags & 0x400) != 0 && cur + 4 <= p.len() {
                let op = p[cur];
                let src = p[cur + 1];
                let dst = p[cur + 2];
                if op == 1 && src == 4 && dst == 1 {
                    blend = BlendMode::Additive;
                } else if op == 3 && src == 4 && dst == 1 {
                    blend = BlendMode::Subtract;
                }
            }

            if let Some(ov) = anim.and_then(|a| a.materials.get(&name)) {
                let b_arr = [ov.black[0].unwrap_or(black.r()), ov.black[1].unwrap_or(black.g()), ov.black[2].unwrap_or(black.b()), ov.black[3].unwrap_or(black.a())];
                let w_arr = [ov.white[0].unwrap_or(white.r()), ov.white[1].unwrap_or(white.g()), ov.white[2].unwrap_or(white.b()), ov.white[3].unwrap_or(white.a())];
                black = Color32::from_rgba_unmultiplied(b_arr[0], b_arr[1], b_arr[2], b_arr[3]);
                white = Color32::from_rgba_unmultiplied(w_arr[0], w_arr[1], w_arr[2], w_arr[3]);
                if ov.srt.iter().any(|x| x.is_some()) {
                    let base = srt.unwrap_or([0.0, 0.0, 0.0, 1.0, 1.0]);
                    srt = Some([
                        ov.srt[0].unwrap_or(base[0]),
                        ov.srt[1].unwrap_or(base[1]),
                        ov.srt[2].unwrap_or(base[2]),
                        ov.srt[3].unwrap_or(base[3]),
                        ov.srt[4].unwrap_or(base[4]),
                    ]);
                }
            }

            Material { name, texture, texture2, black, white, wrap_s, wrap_t, linear, srt, blend }
        })
        .collect()
}

/// Applies NW4C texture SRT (`tx, ty, rot_deg, sx, sy`) around `(0.5, 0.5)` to UVs.
pub fn apply_tex_srt(uv: [Pos2; 4], srt: [f32; 5]) -> [Pos2; 4] {
    let [tx, ty, rot_deg, sx, sy] = srt;
    if tx == 0.0 && ty == 0.0 && rot_deg == 0.0 && (sx - 1.0).abs() < 1e-6 && (sy - 1.0).abs() < 1e-6 {
        return uv;
    }
    let (sin, cos) = rot_deg.to_radians().sin_cos();
    uv.map(|p| {
        let du = (p.x - 0.5) * sx;
        let dv = (p.y - 0.5) * sy;
        Pos2::new(du * cos - dv * sin + 0.5 + tx, du * sin + dv * cos + 0.5 + ty)
    })
}

/// Builds the scene for a layout, resolving textures in `arc_rel` first and supporting
/// optional animation overrides and cross-archive part lookup `(json, part_arc_rel)`.
pub fn build_in_arc(
    json: &Value,
    arc_rel: &str,
    anim: Option<&AnimOverrides>,
    load_part: &mut dyn FnMut(&str) -> Option<(Value, String)>,
) -> Scene {
    let mut scene = Scene { width: 320.0, height: 240.0, ..Scene::default() };
    if let Some(l) = json.get("layout") {
        scene.width = l.get("width").and_then(|v| v.as_f64()).unwrap_or(320.0) as f32;
        scene.height = l.get("height").and_then(|v| v.as_f64()).unwrap_or(240.0) as f32;
    }
    if json.get("raw_sections").is_none() {
        scene.warnings.push("this layout JSON has no raw_sections; re-extract it".into());
        return scene;
    }
    let mut out = Vec::new();
    let mut panes = Vec::new();
    emit_layout(
        json,
        arc_rel,
        Mat34::IDENTITY,
        1.0,
        true,
        [scene.width, scene.height],
        0,
        anim,
        load_part,
        &mut out,
        &mut panes,
        &mut scene.warnings,
    );
    scene.quads = out;
    scene.panes = panes;
    scene
}

/// Convenience wrapper for callers that resolve parts within a single archive directory.
#[cfg(test)]
pub fn build(json: &Value, load_part: &mut dyn FnMut(&str) -> Option<Value>) -> Scene {
    build_in_arc(json, "", None, &mut |name| load_part(name).map(|v| (v, String::new())))
}

#[allow(clippy::too_many_arguments)]
fn emit_layout(
    json: &Value,
    arc_rel: &str,
    base: Mat34,
    alpha: f32,
    visible: bool,
    root_size: [f32; 2],
    depth: usize,
    anim: Option<&AnimOverrides>,
    load_part: &mut dyn FnMut(&str) -> Option<(Value, String)>,
    out: &mut Vec<Quad>,
    pane_nodes: &mut Vec<PaneNode>,
    warnings: &mut Vec<String>,
) {
    let secs = sections(json);
    let list = |key: &str| -> Vec<String> {
        json.get(key)
            .and_then(|v| v.as_array())
            .map(|a| a.iter().map(|v| v.as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default()
    };
    let texts = json
        .get("panes")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().map(|p| p.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string()).collect())
        .unwrap_or_default();
    let mut ctx = Ctx {
        arc_rel: arc_rel.to_string(),
        textures: list("textures"),
        materials: materials(&secs, anim),
        texts,
        fonts: list("fonts"),
        anim,
        load_part,
    };

    // parent stack: (world_xf, inherited_alpha, inherited_visible, parent_size, parent_pane_idx)
    let mut stack: Vec<(Mat34, f32, bool, [f32; 2], Option<usize>)> = vec![(base, alpha, visible, root_size, None)];
    let mut last: (Mat34, f32, bool, [f32; 2], Option<usize>) = (base, alpha, visible, root_size, None);
    let mut pane_index = 0usize;

    for (magic, p) in &secs {
        match magic.as_str() {
            "pas1" => stack.push(last),
            "pae1" => {
                if stack.len() > 1 {
                    stack.pop();
                }
            }
            m if PANES.contains(&m) => {
                let (parent, parent_alpha, parent_visible, parent_size, parent_idx) = *stack.last().unwrap();
                let flags = p.first().copied().unwrap_or(1);
                let base_pos = p.get(1).copied().unwrap_or(0);
                let mut own_alpha_byte = p.get(2).copied().unwrap_or(255);
                let name = cstr(&p[4.min(p.len())..0x1C.min(p.len())]);
                let mut t = [f32_at(p, 0x24), f32_at(p, 0x28), f32_at(p, 0x2C)];
                let mut rot = [f32_at(p, 0x30), f32_at(p, 0x34), f32_at(p, 0x38)];
                let mut s = [f32_at(p, 0x3C), f32_at(p, 0x40)];
                let mut size = [f32_at(p, 0x44), f32_at(p, 0x48)];
                let mut own_visible = (flags & 1) != 0;

                let pane_ov = ctx.anim.and_then(|a| a.panes.get(&name));
                if let Some(ov) = pane_ov {
                    if let Some(v) = ov.tx { t[0] = v; }
                    if let Some(v) = ov.ty { t[1] = v; }
                    if let Some(v) = ov.tz { t[2] = v; }
                    if let Some(v) = ov.rx { rot[0] = v; }
                    if let Some(v) = ov.ry { rot[1] = v; }
                    if let Some(v) = ov.rz { rot[2] = v; }
                    if let Some(v) = ov.sx { s[0] = v; }
                    if let Some(v) = ov.sy { s[1] = v; }
                    if let Some(v) = ov.w { size[0] = v; }
                    if let Some(v) = ov.h { size[1] = v; }
                    if let Some(v) = ov.visible { own_visible = v; }
                    if let Some(v) = ov.alpha { own_alpha_byte = v; }
                }

                // Parent origin anchor in `base_pos >> 4` (verified in Ui_LayoutElement_UpdateTransformFlags)
                let mut t_anchored = t;
                match (base_pos >> 4) & 3 {
                    1 => t_anchored[0] -= parent_size[0] * 0.5,
                    2 => t_anchored[0] += parent_size[0] * 0.5,
                    _ => {}
                }
                match (base_pos >> 6) & 3 {
                    1 => t_anchored[1] += parent_size[1] * 0.5,
                    2 => t_anchored[1] -= parent_size[1] * 0.5,
                    _ => {}
                }

                let xf = parent.then(Mat34::local(t_anchored, rot, s));
                let vis = parent_visible && own_visible;
                let a = parent_alpha * (own_alpha_byte as f32 / 255.0);
                let node_idx = if depth == 0 { Some(pane_index) } else { None };
                last = (xf, if flags & 2 != 0 { a } else { parent_alpha }, vis, size, node_idx);

                let (x0, x1) = match base_pos & 3 {
                    1 => (0.0, size[0]),
                    2 => (-size[0], 0.0),
                    _ => (-size[0] / 2.0, size[0] / 2.0),
                };
                let (y0, y1) = match (base_pos >> 2) & 3 {
                    1 => (-size[1], 0.0),
                    2 => (0.0, size[1]),
                    _ => (-size[1] / 2.0, size[1] / 2.0),
                };
                let rect = Rect4 { xf, x0, x1, y0, y1 };
                let text = ctx.texts.get(pane_index).cloned().unwrap_or_default();

                if depth == 0 {
                    let part_name = (m == "prt1").then(|| cstr(p.get(0x58..).unwrap_or(&[]))).filter(|s| !s.is_empty());
                    if let Some(pidx) = parent_idx
                        && let Some(parent_node) = pane_nodes.get_mut(pidx) {
                            parent_node.children.push(pane_index);
                        }
                    pane_nodes.push(PaneNode {
                        index: pane_index,
                        name: name.clone(),
                        kind: m.to_string(),
                        tree_depth: stack.len().saturating_sub(1),
                        parent: parent_idx,
                        children: Vec::new(),
                        visible: own_visible,
                        effective_visible: vis,
                        flags,
                        alpha: own_alpha_byte,
                        size,
                        corners: rect.all(),
                        pivot: xf.apply(0.0, 0.0),
                        parent_xf: parent,
                        world_xf: xf,
                        text_preview: text.clone(),
                        part_name,
                    });
                }

                let cur_pane_idx = node_idx;
                pane_index += 1;
                emit_pane(
                    m,
                    &name,
                    cur_pane_idx,
                    p,
                    &rect,
                    a,
                    vis,
                    depth,
                    &text,
                    pane_ov.map(|o| &o.vtx_colors),
                    &mut ctx,
                    out,
                    pane_nodes,
                    warnings,
                );
            }
            _ => {}
        }
    }
}

/// A pane's rectangle in its own space plus the transform to layout space.
struct Rect4 {
    xf: Mat34,
    x0: f32,
    x1: f32,
    y0: f32,
    y1: f32,
}

impl Rect4 {
    /// TL, TR, BL, BR of the sub-rectangle [x0,x1]x[y0,y1] (y-up: top = y1).
    fn corners(&self, x0: f32, x1: f32, y0: f32, y1: f32) -> [Pos2; 4] {
        [self.xf.apply(x0, y1), self.xf.apply(x1, y1), self.xf.apply(x0, y0), self.xf.apply(x1, y0)]
    }
    fn all(&self) -> [Pos2; 4] {
        self.corners(self.x0, self.x1, self.y0, self.y1)
    }
}

const FULL_UV: [Pos2; 4] = [Pos2::new(0.0, 0.0), Pos2::new(1.0, 0.0), Pos2::new(0.0, 1.0), Pos2::new(1.0, 1.0)];

struct MatResolved {
    texture: Option<String>,
    texture2: Option<String>,
    black: Color32,
    white: Color32,
    wrap: (u8, u8),
    linear: bool,
    srt: Option<[f32; 5]>,
    blend: BlendMode,
}

fn resolve_material(ctx: &Ctx, index: usize) -> MatResolved {
    let Some(m) = ctx.materials.get(index) else {
        return MatResolved {
            texture: None,
            texture2: None,
            black: TRANSPARENT_BLACK,
            white: Color32::WHITE,
            wrap: (0, 0),
            linear: true,
            srt: None,
            blend: BlendMode::Normal,
        };
    };
    let anim_tex = ctx.anim.and_then(|a| a.materials.get(&m.name)).and_then(|o| o.texture.clone());
    let tex1 = anim_tex.or_else(|| m.texture.and_then(|t| ctx.textures.get(t).cloned()));
    let tex2 = m.texture2.and_then(|t| ctx.textures.get(t).cloned());
    MatResolved {
        texture: tex1,
        texture2: tex2,
        black: m.black,
        white: m.white,
        wrap: (m.wrap_s, m.wrap_t),
        linear: m.linear,
        srt: m.srt,
        blend: m.blend,
    }
}

fn override_vtx(colors: [Color32; 4], ov: Option<&[[Option<u8>; 4]; 4]>) -> [Color32; 4] {
    let Some(ov) = ov else { return colors };
    std::array::from_fn(|i| {
        let c = colors[i];
        Color32::from_rgba_unmultiplied(
            ov[i][0].unwrap_or(c.r()),
            ov[i][1].unwrap_or(c.g()),
            ov[i][2].unwrap_or(c.b()),
            ov[i][3].unwrap_or(c.a()),
        )
    })
}

fn build_quad(
    name: &str,
    kind: &str,
    pane_index: Option<usize>,
    corners: [Pos2; 4],
    uv: [Pos2; 4],
    vtx_colors: [Color32; 4],
    alpha: f32,
    visible: bool,
    depth: usize,
    frame_only: bool,
    arc_rel: &str,
    mat: &MatResolved,
) -> Quad {
    let uv_xform = mat.srt.map(|s| apply_tex_srt(uv, s)).unwrap_or(uv);
    // When black != transparent black, pixel baking applies lerp(black, white, texel), so keep vertex tint neutral white * alpha;
    // otherwise modulate vertex color by white * alpha directly.
    let use_bake = mat.black != TRANSPARENT_BLACK || mat.texture2.is_some();
    let colors = vtx_colors.map(|c| {
        if use_bake {
            mul_alpha(c, alpha)
        } else {
            mul_alpha(mul_rgba(c, mat.white), alpha)
        }
    });
    Quad {
        pane: name.to_string(),
        kind: kind.to_string(),
        pane_index,
        corners,
        uv: uv_xform,
        colors,
        texture: mat.texture.clone(),
        tex_arc: arc_rel.to_string(),
        black: mat.black,
        white: mat.white,
        wrap: mat.wrap,
        linear: mat.linear,
        blend: mat.blend,
        texture2: mat.texture2.clone(),
        text: None,
        visible,
        depth,
        frame_only,
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_pane(
    kind: &str,
    name: &str,
    pane_index: Option<usize>,
    p: &[u8],
    rect: &Rect4,
    alpha: f32,
    visible: bool,
    depth: usize,
    text: &str,
    vtx_ov: Option<&[[Option<u8>; 4]; 4]>,
    ctx: &mut Ctx,
    out: &mut Vec<Quad>,
    pane_nodes: &mut Vec<PaneNode>,
    warnings: &mut Vec<String>,
) {
    let blank_mat = MatResolved {
        texture: None,
        texture2: None,
        black: TRANSPARENT_BLACK,
        white: Color32::WHITE,
        wrap: (0, 0),
        linear: true,
        srt: None,
        blend: BlendMode::Normal,
    };
    match kind {
        "pic1" => {
            let colors = override_vtx([0, 4, 8, 12].map(|o| rgba_at(p, 0x4C + o)), vtx_ov);
            let mat = resolve_material(ctx, u16_at(p, 0x5C) as usize);
            let uv = if p.get(0x5E).copied().unwrap_or(0) > 0 {
                [0, 8, 16, 24].map(|o| Pos2::new(f32_at(p, 0x60 + o), f32_at(p, 0x64 + o)))
            } else {
                FULL_UV
            };
            out.push(build_quad(name, kind, pane_index, rect.all(), uv, colors, alpha, visible, depth, false, &ctx.arc_rel, &mat));
        }
        "wnd1" => emit_window(name, pane_index, p, rect, alpha, visible, depth, vtx_ov, ctx, out),
        "txt1" => {
            let top = rgba_at(p, 0x60);
            let bottom = rgba_at(p, 0x64);
            let size = f32_at(p, 0x6C) * rect.xf.scale_y();
            let pos = p.get(0x54).copied().unwrap_or(0);
            let mat = resolve_material(ctx, u16_at(p, 0x50) as usize);
            let mut q = build_quad(name, kind, pane_index, rect.all(), FULL_UV, [Color32::TRANSPARENT; 4], alpha, visible, depth, true, &ctx.arc_rel, &mat);
            let use_bake = mat.black != TRANSPARENT_BLACK;
            q.text = Some(TextDraw {
                text: text.to_string(),
                size,
                size_x: f32_at(p, 0x68) * rect.xf.scale_x(),
                char_space: f32_at(p, 0x70) * rect.xf.scale_x(),
                line_space: f32_at(p, 0x74) * rect.xf.scale_y(),
                font: ctx.fonts.get(u16_at(p, 0x52) as usize).cloned(),
                top: if use_bake { mul_alpha(top, alpha) } else { mul_alpha(mul_rgba(top, mat.white), alpha) },
                bottom: if use_bake { mul_alpha(bottom, alpha) } else { mul_alpha(mul_rgba(bottom, mat.white), alpha) },
                black: mat.black,
                white: mat.white,
                h_align: pos & 3,
                v_align: (pos >> 2) & 3,
                line_align: p.get(0x55).copied().unwrap_or(0),
                autofit: AutofitMode::parse(p.get(0x1C..0x24).unwrap_or(&[])),
                pane_w: (rect.x1 - rect.x0).abs() * rect.xf.scale_x(),
                pane_h: (rect.y1 - rect.y0).abs() * rect.xf.scale_y(),
            });
            out.push(q);
        }
        "prt1" => {
            out.push(build_quad(name, kind, pane_index, rect.all(), FULL_UV, [Color32::TRANSPARENT; 4], alpha, visible, depth, true, &ctx.arc_rel, &blank_mat));
            let part = cstr(p.get(0x58..).unwrap_or(&[]));
            if depth >= 4 || part.is_empty() {
                return;
            }
            match (ctx.load_part)(&part) {
                Some((json, part_arc)) => {
                    let mag = [f32_at(p, 0x50), f32_at(p, 0x54)];
                    let mag = [if mag[0] == 0.0 { 1.0 } else { mag[0] }, if mag[1] == 0.0 { 1.0 } else { mag[1] }];
                    let base = rect.xf.then(Mat34::local([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], mag));
                    let part_w = json.get("layout").and_then(|l| l.get("width")).and_then(|v| v.as_f64()).unwrap_or(400.0) as f32;
                    let part_h = json.get("layout").and_then(|l| l.get("height")).and_then(|v| v.as_f64()).unwrap_or(240.0) as f32;
                    emit_layout(&json, &part_arc, base, alpha, visible, [part_w, part_h], depth + 1, None, ctx.load_part, out, pane_nodes, warnings);
                }
                None => warnings.push(format!("part {name}: layout {part} not found")),
            }
        }
        _ => out.push(build_quad(name, kind, pane_index, rect.all(), FULL_UV, [Color32::TRANSPARENT; 4], alpha, visible, depth, true, &ctx.arc_rel, &blank_mat)),
    }
}

/// Window pane: content quad (unless disabled) plus frame pieces (1, 2, 4 or 8 frames).
#[allow(clippy::too_many_arguments)]
fn emit_window(
    name: &str,
    pane_index: Option<usize>,
    p: &[u8],
    rect: &Rect4,
    alpha: f32,
    visible: bool,
    depth: usize,
    vtx_ov: Option<&[[Option<u8>; 4]; 4]>,
    ctx: &Ctx,
    out: &mut Vec<Quad>,
) {
    let inf = [0, 2, 4, 6].map(|o| i16_at(p, 0x4C + o) as f32); // l r t b
    let fs = [0, 2, 4, 6].map(|o| u16_at(p, 0x54 + o) as f32); // l r t b
    let frames = p.get(0x5C).copied().unwrap_or(0) as usize;
    let wflags = p.get(0x5D).copied().unwrap_or(0);
    let window_kind = (wflags >> 2) & 3; // 0 = Around, 1 = Horizontal, 2 = HorizontalNoContent
    let use_vtx_for_frames = (wflags & 0x02) != 0;
    let not_draw_content = (wflags & 0x10) != 0 || window_kind == 2;
    let content = (u32_at(p, 0x60) as usize).saturating_sub(8);
    let table = (u32_at(p, 0x64) as usize).saturating_sub(8);
    let (x0, x1, y0, y1) = (rect.x0, rect.x1, rect.y0, rect.y1);

    let colors = override_vtx([0, 4, 8, 12].map(|o| rgba_at(p, content + o)), vtx_ov);
    let content_mat = resolve_material(ctx, u16_at(p, content + 16) as usize);
    let uv = if p.get(content + 18).copied().unwrap_or(0) > 0 {
        [0, 8, 16, 24].map(|o| Pos2::new(f32_at(p, content + 20 + o), f32_at(p, content + 24 + o)))
    } else {
        FULL_UV
    };

    if !not_draw_content {
        let c = if window_kind == 1 {
            rect.corners(x0 + fs[0] - inf[0], x1 - fs[1] + inf[1], y0 - inf[3], y1 + inf[2])
        } else {
            rect.corners(x0 + fs[0] - inf[0], x1 - fs[1] + inf[1], y0 + fs[3] - inf[3], y1 - fs[2] + inf[2])
        };
        out.push(build_quad(name, "wnd1", pane_index, c, uv, colors, alpha, visible, depth, false, &ctx.arc_rel, &content_mat));
    }

    if frames == 0 {
        return;
    }

    let frame = |i: usize| -> (MatResolved, u8) {
        let at = (u32_at(p, table + 4 * i) as usize).saturating_sub(8);
        let mat = resolve_material(ctx, u16_at(p, at) as usize);
        (mat, p.get(at + 2).copied().unwrap_or(0))
    };
    let frame_vtx = if use_vtx_for_frames { colors } else { [Color32::WHITE; 4] };
    let uvr = |u0: f32, u1: f32, v0: f32, v1: f32| {
        [Pos2::new(u0, v0), Pos2::new(u1, v0), Pos2::new(u0, v1), Pos2::new(u1, v1)]
    };

    if window_kind == 1 || window_kind == 2 {
        let pw = (x1 - x0).max(0.0);
        let fl = fs[0].min(pw * 0.5);
        let fr = fs[1].min(pw * 0.5);
        let (m0, flip0) = frame(0);
        let uv0 = flip_uv(uvr(0.0, 1.0, 0.0, 1.0), flip0);
        if fl > 0.0 {
            out.push(build_quad(name, "wnd1", pane_index, rect.corners(x0, x0 + fl, y0, y1), uv0, frame_vtx, alpha, visible, depth, false, &ctx.arc_rel, &m0));
        }
        if window_kind == 2 && x1 - fr > x0 + fl {
            // HorizontalNoContent stretches frame(0)'s inner column across the middle
            let [_, tr, _, br] = uv0;
            out.push(build_quad(name, "wnd1", pane_index, rect.corners(x0 + fl, x1 - fr, y0, y1), [tr, tr, br, br], frame_vtx, alpha, visible, depth, false, &ctx.arc_rel, &m0));
        }
        if fr > 0.0 {
            let (m1, uv1) = if frames >= 2 {
                let (m, flip1) = frame(1);
                (m, flip_uv(uvr(0.0, 1.0, 0.0, 1.0), flip1))
            } else {
                (m0, flip_uv(uv0, 1))
            };
            out.push(build_quad(name, "wnd1", pane_index, rect.corners(x1 - fr, x1, y0, y1), uv1, frame_vtx, alpha, visible, depth, false, &ctx.arc_rel, &m1));
        }
        return;
    }

    // Around (9-slice): clamp border sizes if pane is smaller than corner sum
    let pw = (x1 - x0).max(0.0);
    let ph = (y1 - y0).max(0.0);
    let fl = fs[0].min(pw * 0.5);
    let fr = fs[1].min(pw * 0.5);
    let ft = fs[2].min(ph * 0.5);
    let fb = fs[3].min(ph * 0.5);

    let corner_rects = [
        (x0, x0 + fl, y1 - ft, y1),
        (x1 - fr, x1, y1 - ft, y1),
        (x0, x0 + fl, y0, y0 + fb),
        (x1 - fr, x1, y0, y0 + fb),
    ];
    let mirrored = [uvr(0.0, 1.0, 0.0, 1.0), uvr(1.0, 0.0, 0.0, 1.0), uvr(0.0, 1.0, 1.0, 0.0), uvr(1.0, 0.0, 1.0, 0.0)];
    for (i, r) in corner_rects.iter().enumerate() {
        let (mat, flip) = if frames >= 4 { frame(i) } else { frame(0) };
        let uv = if frames >= 4 { flip_uv(uvr(0.0, 1.0, 0.0, 1.0), flip) } else { mirrored[i] };
        out.push(build_quad(name, "wnd1", pane_index, rect.corners(r.0, r.1, r.2, r.3), uv, frame_vtx, alpha, visible, depth, false, &ctx.arc_rel, &mat));
    }

    let edges = [
        (x0 + fl, x1 - fr, y1 - ft, y1, 0usize, uvr(1.0, 1.0, 0.0, 1.0), 6usize),
        (x0 + fl, x1 - fr, y0, y0 + fb, 2, uvr(1.0, 1.0, 1.0, 0.0), 7),
        (x0, x0 + fl, y0 + fb, y1 - ft, 0, uvr(0.0, 1.0, 1.0, 1.0), 4),
        (x1 - fr, x1, y0 + fb, y1 - ft, 1, uvr(1.0, 0.0, 1.0, 1.0), 5),
    ];
    for (k, (ex0, ex1, ey0, ey1, corner, fallback_uv, own)) in edges.into_iter().enumerate() {
        if ex1 <= ex0 || ey1 <= ey0 {
            continue;
        }
        let (mat, uv) = if frames >= 8 {
            let (m, flip) = frame(own);
            (m, flip_uv(uvr(0.0, 1.0, 0.0, 1.0), flip))
        } else if frames >= 4 {
            let (m, flip) = frame(corner);
            let [_, tr, bl, br] = flip_uv(uvr(0.0, 1.0, 0.0, 1.0), flip);
            (m, if k < 2 { [tr, tr, br, br] } else { [bl, br, bl, br] })
        } else {
            let (m, _) = frame(0);
            (m, fallback_uv)
        };
        out.push(build_quad(name, "wnd1", pane_index, rect.corners(ex0, ex1, ey0, ey1), uv, frame_vtx, alpha, visible, depth, false, &ctx.arc_rel, &mat));
    }
}

/// NW4C texture flip: 0 none, 1 horizontal, 2 vertical, 3 rot90, 4 rot180, 5 rot270.
fn flip_uv(uv: [Pos2; 4], flip: u8) -> [Pos2; 4] {
    let [tl, tr, bl, br] = uv;
    match flip {
        1 => [tr, tl, br, bl],
        2 => [bl, br, tl, tr],
        3 => [bl, tl, br, tr],
        4 => [br, bl, tr, tl],
        5 => [tr, br, tl, bl],
        _ => uv,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(rel: &str) -> Option<Value> {
        let root = crate::utils::Dirs::detect().root;
        let path = root.join("game_assets/layouts").join(rel);
        serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
    }

    /// battle_2d_lw: the two background pictures tile the 320x240 bottom screen exactly
    /// (left-top anchored at (-160,120), centred at (80,0)), and part panes pull in
    /// their window layouts.
    #[test]
    fn battle_layout_places_backgrounds_on_the_screen() {
        let arc = "arcs/ui/battle_2d/battle_2d";
        let Some(json) = load(&format!("{arc}/blyt/battle_2d_lw.bflyt.json")) else { return };
        let mut parts = 0;
        let scene = build_in_arc(&json, arc, None, &mut |name| {
            parts += 1;
            Some((load(&format!("{arc}/blyt/{name}.bflyt.json"))?, arc.to_string()))
        });
        let left = scene.quads.iter().find(|q| q.pane == "background_battle_left").expect("left");
        assert_eq!(left.corners[0], Pos2::new(-160.0, 120.0));
        assert_eq!(left.corners[3], Pos2::new(0.0, -120.0));
        assert_eq!(left.texture.as_deref(), Some("background_battle_left_3d.bflim"));
        assert_eq!(left.tex_arc, arc);
        let right = scene.quads.iter().find(|q| q.pane == "background_battle_right").expect("right");
        assert_eq!(right.corners[0], Pos2::new(0.0, 120.0));
        assert_eq!(right.corners[3], Pos2::new(160.0, -120.0));
        assert!(parts > 0, "prt1 panes ask for their layouts");
        let text = scene.quads.iter().find(|q| q.pane == "txt_state").and_then(|q| q.text.clone()).expect("text");
        assert_eq!(text.size, 11.0);
        assert_eq!(text.font.as_deref(), Some("2D9.bffnt"));
    }

    #[test]
    fn wnd1_horizontal_single_frame_and_no_content_and_not_draw_content() {
        // Horizontal 1-frame (0x07): win_caption_2d::line -> content + 2 endcaps (right mirrored)
        if let Some(json) = load("arcs/ui/battle_2d/battle_2d/blyt/win_caption_2d.bflyt.json") {
            let scene = build(&json, &mut |_| None);
            let line_quads: Vec<&Quad> = scene.quads.iter().filter(|q| q.pane == "line").collect();
            assert_eq!(line_quads.len(), 3, "content + 2 horizontal endcaps");
            assert_ne!(line_quads[1].uv, line_quads[2].uv, "right endcap mirrors frame 0");
        }
        // HorizontalNoContent (0x0b): menu_map_2d::base2 -> 3 frame quads, 0 content quads
        if let Some(json) = load("arcs/ui/common_2d/common_2d/blyt/menu_map_2d.bflyt.json") {
            let scene = build(&json, &mut |_| None);
            let base2_quads: Vec<&Quad> = scene.quads.iter().filter(|q| q.pane == "base2").collect();
            assert_eq!(base2_quads.len(), 3, "HorizontalNoContent emits left + middle + right only");
        }
        // NotDrawContent (0x12) + frame vertex colors (0x02): win_active_lw_3d::eff1 -> 8 frames, no content.
        // Static alpha in binary is 0; overriding alpha to 255 reveals the golden frame vertex color.
        if let Some(json) = load("arcs/ui/compactcommon/compactcommon/blyt/win_active_lw_3d.bflyt.json") {
            let static_scene = build(&json, &mut |_| None);
            let static_eff1: Vec<&Quad> = static_scene.quads.iter().filter(|q| q.pane == "eff1").collect();
            assert_eq!(static_eff1.len(), 8);
            assert_eq!(static_eff1[0].colors[0], Color32::TRANSPARENT);

            let mut anim = AnimOverrides::default();
            anim.panes.insert(
                "eff1".into(),
                crate::data::layout_anim::PaneAnimOverride { alpha: Some(255), ..Default::default() },
            );
            let anim_scene = build_in_arc(&json, "arcs/ui/compactcommon/compactcommon", Some(&anim), &mut |_| None);
            let eff1_quads: Vec<&Quad> = anim_scene.quads.iter().filter(|q| q.pane == "eff1").collect();
            assert_eq!(eff1_quads.len(), 8);
            assert_eq!(eff1_quads[0].colors[0], Color32::from_rgba_unmultiplied(255, 184, 55, 255));
        }
        // Horizontal 2-frame + frame vertex colors (0x07): win_hpmp_3d::gau_hp_bar
        if let Some(json) = load("arcs/ui/common_3d/common_3d/blyt/win_hpmp_3d.bflyt.json") {
            let scene = build(&json, &mut |_| None);
            let hp: Vec<&Quad> = scene.quads.iter().filter(|q| q.pane == "gau_hp_bar").collect();
            assert_eq!(hp.len(), 3);
            assert_eq!(hp[1].colors[0], Color32::from_rgba_unmultiplied(18, 255, 112, 255));
        }
    }

    #[test]
    fn rot_y_180_mirrors_pane_and_parent_origin_shifts_child() {
        // Parent origin high nibble: win_load_icon_3d::icon_pen has bp=0x45:
        // bits 4..5 (parent H) = 0 (center), bits 6..7 (parent V) = 1 (top), low nibble 5 = own (left, top).
        if let Some(json) = load("arcs/ui/common_3d/common_3d/blyt/win_load_icon_3d.bflyt.json") {
            let scene = build(&json, &mut |_| None);
            let parent = scene.panes.iter().find(|p| p.name == "null_win_load_icon").expect("parent");
            let pen = scene.quads.iter().find(|q| q.pane == "icon_pen").expect("pen");
            // parent size = (10, 10) at (129, -79); parent top-center (0, +5) + own (-7, +14) = (122, -60)
            assert!((pen.corners[0].x - (parent.pivot.x - 7.0)).abs() < 0.01);
            assert!((pen.corners[0].y - (parent.pivot.y + 5.0 + 14.0)).abs() < 0.01);
        }
        // 3D rotation (ry=180) reverses local X corners
        let xf = Mat34::local([0.0, 0.0, 0.0], [0.0, 180.0, 0.0], [1.0, 1.0]);
        let r = Rect4 { xf, x0: -10.0, x1: 10.0, y0: -5.0, y1: 5.0 };
        let c = r.all();
        assert!((c[0].x - 10.0).abs() < 1e-4, "TL X mirrored to +10, got {}", c[0].x);
        assert!((c[1].x + 10.0).abs() < 1e-4, "TR X mirrored to -10, got {}", c[1].x);
    }

    #[test]
    fn mat1_parses_black_white_srt_and_additive_blend() {
        if let Some(json) = load("arcs/ui/casino_slot_3d/casino_slot_3d/blyt/common_3d_up_slot.bflyt.json") {
            let scene = build(&json, &mut |_| None);
            let belt = scene.quads.iter().find(|q| q.pane == "slot_belt_base1").expect("belt");
            assert_eq!(belt.wrap, (0, 1), "Clamp U, Repeat V wrap mode");
            assert!((belt.uv[2].y - belt.uv[0].y - 8.0).abs() < 1e-4, "texSRT sy=8 tiles UVs");
        }
        if let Some(json) = load("arcs/ui/battle_3d/battle_3d/blyt/result_lvup.bflyt.json") {
            let scene = build(&json, &mut |_| None);
            assert!(scene.quads.iter().any(|q| q.blend == BlendMode::Additive), "effect1 uses additive blend");
        }
    }

    /// Debug aid: `DQXI_SCENE=arcs/.../x.bflyt.json cargo test dump_scene -- --ignored`
    /// writes the flattened quads to `out/layout_scene.json` (for an offline render).
    #[test]
    #[ignore]
    fn dump_scene() {
        let Ok(rel) = std::env::var("DQXI_SCENE") else { return };
        let json = load(&rel).expect("layout json");
        let dir = std::path::Path::new(&rel).parent().unwrap().to_path_buf();
        let arc_rel = dir.parent().map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let scene = build_in_arc(&json, &arc_rel, None, &mut |name| {
            Some((load(&dir.join(format!("{name}.bflyt.json")).to_string_lossy())?, arc_rel.clone()))
        });
        let quads: Vec<Value> = scene
            .quads
            .iter()
            .map(|q| {
                serde_json::json!({
                    "pane": q.pane, "kind": q.kind, "visible": q.visible, "frame_only": q.frame_only,
                    "depth": q.depth, "texture": q.texture,
                    "corners": q.corners.iter().map(|p| [p.x, p.y]).collect::<Vec<_>>(),
                    "uv": q.uv.iter().map(|p| [p.x, p.y]).collect::<Vec<_>>(),
                    "colors": q.colors.iter().map(|c| c.to_srgba_unmultiplied()).collect::<Vec<_>>(),
                    "text": q.text.as_ref().map(|t| serde_json::json!({"text": t.text, "size": t.size,
                        "h": t.h_align, "v": t.v_align, "color": t.top.to_srgba_unmultiplied()})),
                })
            })
            .collect();
        let out = serde_json::json!({"width": scene.width, "height": scene.height, "warnings": scene.warnings, "quads": quads});
        let root = crate::utils::Dirs::detect().root;
        std::fs::write(root.join("out/layout_scene.json"), serde_json::to_string_pretty(&out).unwrap()).unwrap();
    }

    #[test]
    fn every_layout_builds_without_panicking() {
        let root = crate::utils::Dirs::detect().root.join("game_assets/layouts/arcs/ui");
        for pack in ["battle_2d", "battle_3d", "common_2d", "common_3d"] {
            let dir = root.join(pack).join(pack).join("blyt");
            let Ok(walk) = std::fs::read_dir(dir) else { continue };
            for entry in walk.flatten() {
                let json: Value = serde_json::from_str(&std::fs::read_to_string(entry.path()).unwrap()).unwrap();
                let scene = build(&json, &mut |_| None);
                assert!(scene.quads.iter().all(|q| q.corners.iter().all(|c| c.x.is_finite() && c.y.is_finite())));
            }
        }
    }
}
