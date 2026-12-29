//! Hardware-accurate BFLYT canvas renderer, texture/color-ramp cache, and 2D editing gizmos.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

use crate::app::ViewerApp;
use crate::data::game_font::GameFont;
use crate::data::layout_edit;
use crate::data::layout_scene::{self, BlendMode, Quad, Scene};
use crate::theme;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum LayoutTool {
    Select,
    #[default]
    Move,
    Rotate,
    Resize,
}

impl LayoutTool {
    pub fn label(self) -> &'static str {
        match self {
            LayoutTool::Select => "Select",
            LayoutTool::Move => "Move",
            LayoutTool::Rotate => "Rotate",
            LayoutTool::Resize => "Resize",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            LayoutTool::Select => "Q",
            LayoutTool::Move => "W",
            LayoutTool::Rotate => "E",
            LayoutTool::Resize => "R",
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            LayoutTool::Select => "Click a pane to select it (Alt+Click cycles overlapping panes)",
            LayoutTool::Move => "Drag a pane or X/Y arrow handles to move it",
            LayoutTool::Rotate => "Drag the rotation ring around the pane pivot",
            LayoutTool::Resize => "Drag any corner or edge handle to resize (Shift keeps aspect)",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CanvasBg {
    #[default]
    Black,
    Slate,
    Checker,
}

impl CanvasBg {
    pub fn label(self) -> &'static str {
        match self {
            CanvasBg::Black => "Black (3DS)",
            CanvasBg::Slate => "Dark Slate",
            CanvasBg::Checker => "Checkerboard",
        }
    }
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct TexKey {
    path: PathBuf,
    black: [u8; 4],
    white: [u8; 4],
    wrap: (u8, u8),
    linear: bool,
    tex2: Option<PathBuf>,
}

/// Decoded RGBA + GPU texture cache supporting BFLYT wrap modes, nearest/linear filtering,
/// `black`/`white` color interpolation, secondary alpha masks, and additive premultiply.
#[derive(Default)]
pub struct LayoutTexBank {
    raw: HashMap<PathBuf, image::RgbaImage>,
    raw_order: VecDeque<PathBuf>,
    handles: HashMap<TexKey, egui::TextureHandle>,
    handle_order: VecDeque<TexKey>,
}

impl LayoutTexBank {
    fn load_raw(&mut self, path: &Path) -> Option<&image::RgbaImage> {
        if !self.raw.contains_key(path) {
            let img = image::open(path).ok()?.to_rgba8();
            while self.raw.len() >= 128 {
                if let Some(old) = self.raw_order.pop_front() {
                    self.raw.remove(&old);
                } else {
                    break;
                }
            }
            self.raw.insert(path.to_path_buf(), img);
            self.raw_order.push_back(path.to_path_buf());
        }
        self.raw.get(path)
    }

    fn wrap_mode(wrap: (u8, u8)) -> egui::TextureWrapMode {
        let map = |w: u8| match w {
            1 => egui::TextureWrapMode::Repeat,
            2 => egui::TextureWrapMode::MirroredRepeat,
            _ => egui::TextureWrapMode::ClampToEdge,
        };
        if wrap.0 == wrap.1 {
            map(wrap.0)
        } else if wrap.0 != 0 {
            map(wrap.0)
        } else {
            map(wrap.1)
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn get(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        black: Color32,
        white: Color32,
        wrap: (u8, u8),
        linear: bool,
        tex2: Option<&Path>,
    ) -> Option<egui::TextureId> {
        let black_arr = black.to_srgba_unmultiplied();
        let needs_ramp = black_arr != [0, 0, 0, 0] || tex2.is_some();
        let white_arr = if needs_ramp {
            white.to_srgba_unmultiplied()
        } else {
            [255, 255, 255, 255]
        };
        let key = TexKey {
            path: path.to_path_buf(),
            black: black_arr,
            white: white_arr,
            wrap,
            linear,
            tex2: tex2.map(|p| p.to_path_buf()),
        };
        if let Some(h) = self.handles.get(&key) {
            return Some(h.id());
        }

        let img1 = self.load_raw(path)?.clone();
        let (w, h) = img1.dimensions();
        let img2 = tex2.and_then(|p| self.load_raw(p).cloned());
        let mut rgba = img1.into_raw();

        if needs_ramp {
            let lerp = |bl: u8, wh: u8, v: u8| -> u8 {
                ((bl as u32 * (255 - v as u32) + wh as u32 * v as u32) / 255) as u8
            };
            let (w2, h2, raw2) = match &img2 {
                Some(im) => (im.width(), im.height(), Some(im.as_raw())),
                None => (0, 0, None),
            };
            for (idx, px) in rgba.chunks_exact_mut(4).enumerate() {
                if black_arr != [0, 0, 0, 0] {
                    px[0] = lerp(black_arr[0], white_arr[0], px[0]);
                    px[1] = lerp(black_arr[1], white_arr[1], px[1]);
                    px[2] = lerp(black_arr[2], white_arr[2], px[2]);
                    px[3] = lerp(black_arr[3], white_arr[3], px[3]);
                } else if img2.is_some() && white_arr != [255, 255, 255, 255] {
                    for c in 0..4 {
                        px[c] = ((px[c] as u32 * white_arr[c] as u32) / 255) as u8;
                    }
                }
                if let Some(r2) = raw2
                    && w > 0 && h > 0 && w2 > 0 && h2 > 0 {
                        let x = (idx as u32) % w;
                        let y = (idx as u32) / w;
                        let x2 = (x * w2 / w).min(w2 - 1);
                        let y2 = (y * h2 / h).min(h2 - 1);
                        let a2 = r2[((y2 * w2 + x2) * 4 + 3) as usize];
                        px[3] = ((px[3] as u32 * a2 as u32) / 255) as u8;
                    }
            }
        }

        let _ = linear;
        let opts = egui::TextureOptions {
            wrap_mode: Self::wrap_mode(wrap),
            ..egui::TextureOptions::NEAREST
        };
        let color_img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
        let tex_name = format!("lyt_tex_{}_{}", self.handles.len(), path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default());
        let handle = ctx.load_texture(tex_name, color_img, opts);
        let id = handle.id();

        while self.handles.len() >= 256 {
            if let Some(old) = self.handle_order.pop_front() {
                self.handles.remove(&old);
            } else {
                break;
            }
        }
        self.handles.insert(key.clone(), handle);
        self.handle_order.push_back(key);
        Some(id)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DragKind {
    Pan,
    MoveFree,
    MoveX,
    MoveY,
    Rotate,
    Resize(i8, i8), // dx (-1 left, 0, +1 right), dy (-1 bottom, 0, +1 top) in local coords
}

#[derive(Clone)]
pub struct DragState {
    pub pane: usize,
    pub kind: DragKind,
    pub start_ptr: Pos2,
    pub start_translate: [f32; 3],
    pub start_rotate: [f32; 3],
    pub start_size: [f32; 2],
    pub base_pos: u8,
    pub pivot_screen: Pos2,
    pub start_angle: f32,
}

pub struct CanvasViewCfg<'a> {
    pub tool: LayoutTool,
    pub snap: bool,
    pub snap_step: f32,
    pub show_textures: bool,
    pub show_labels: bool,
    pub show_hidden: bool,
    pub show_screen_frame: bool,
    pub show_grid: bool,
    pub show_gizmos: bool,
    pub engine: crate::data::game_font::TextEngine,
    pub clip: bool,
    pub dim_outside: bool,
    pub bg: CanvasBg,
    pub zoom: &'a mut f32,
    pub offset: &'a mut Vec2,
    pub fit: &'a mut bool,
    pub fit_content_pending: &'a mut bool,
    pub selected_pane: &'a mut Option<usize>,
    pub drag: &'a mut Option<DragState>,
    pub fonts: &'a mut HashMap<String, Option<std::sync::Arc<GameFont>>>,
    pub tex_bank: &'a mut LayoutTexBank,
}

fn game_font(
    root: &Path,
    fonts: &mut HashMap<String, Option<std::sync::Arc<GameFont>>>,
    name: &str,
) -> Option<std::sync::Arc<GameFont>> {
    fonts
        .entry(name.to_string())
        .or_insert_with(|| GameFont::load(root, name).map(std::sync::Arc::new))
        .clone()
}

/// Cross-product 2D point-in-triangle check (independent of winding order).
fn point_in_tri(p: Pos2, a: Pos2, b: Pos2, c: Pos2) -> bool {
    let cross = |o: Pos2, u: Pos2, v: Pos2| (u.x - o.x) * (v.y - o.y) - (u.y - o.y) * (v.x - o.x);
    let d1 = cross(a, b, p);
    let d2 = cross(b, c, p);
    let d3 = cross(c, a, p);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

fn point_in_quad(p: Pos2, pts: &[Pos2; 4]) -> bool {
    // Corners are TL(0), TR(1), BL(2), BR(3)
    point_in_tri(p, pts[0], pts[1], pts[3]) || point_in_tri(p, pts[0], pts[3], pts[2])
}

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_sq();
    if len2 <= 1e-4 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

fn round_snap(v: f32, step: f32) -> f32 {
    if step <= 0.0 {
        return (v * 100.0).round() / 100.0;
    }
    (v / step).round() * step
}

fn draw_canvas_bg(painter: &egui::Painter, rect: Rect, bg: CanvasBg) {
    match bg {
        CanvasBg::Black => {
            painter.rect_filled(rect, 0.0, Color32::from_rgb(8, 9, 12));
        }
        CanvasBg::Slate => {
            painter.rect_filled(rect, 0.0, Color32::from_rgb(28, 34, 46));
        }
        CanvasBg::Checker => {
            painter.rect_filled(rect, 0.0, Color32::from_rgb(26, 29, 36));
            let cell = 14.0;
            let c2 = Color32::from_rgb(35, 39, 48);
            let cols = ((rect.width() / cell).ceil() as i32).min(180);
            let rows = ((rect.height() / cell).ceil() as i32).min(120);
            for r in 0..rows {
                for c in 0..cols {
                    if (r + c) % 2 == 1 {
                        let cr = Rect::from_min_size(
                            Pos2::new(rect.left() + c as f32 * cell, rect.top() + r as f32 * cell),
                            Vec2::splat(cell),
                        );
                        painter.rect_filled(cr, 0.0, c2);
                    }
                }
            }
        }
    }
}

fn draw_grid(painter: &egui::Painter, rect: Rect, centre: Pos2, scale: f32) {
    let mut step = 16.0f32;
    while step * scale < 18.0 {
        step *= 2.0;
    }
    let px_step = step * scale;
    let col = Color32::from_rgba_unmultiplied(255, 255, 255, 16);
    let axis_col = Color32::from_rgba_unmultiplied(255, 255, 255, 42);

    let first_x = ((rect.left() - centre.x) / px_step).floor() as i32;
    let last_x = ((rect.right() - centre.x) / px_step).ceil() as i32;
    for ix in first_x..=last_x {
        let x = centre.x + ix as f32 * px_step;
        let stroke = Stroke::new(1.0, if ix == 0 { axis_col } else { col });
        painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], stroke);
    }

    let first_y = ((rect.top() - centre.y) / px_step).floor() as i32;
    let last_y = ((rect.bottom() - centre.y) / px_step).ceil() as i32;
    for iy in first_y..=last_y {
        let y = centre.y + iy as f32 * px_step;
        let stroke = Stroke::new(1.0, if iy == 0 { axis_col } else { col });
        painter.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], stroke);
    }
}

fn compute_content_bounds(scene: &Scene, show_hidden: bool) -> Option<(Pos2, Pos2)> {
    let mut lo = Pos2::new(f32::MAX, f32::MAX);
    let mut hi = Pos2::new(f32::MIN, f32::MIN);
    let mut any = false;
    for q in &scene.quads {
        if (!q.visible && !show_hidden) || q.frame_only {
            continue;
        }
        for c in q.corners {
            if c.x.is_finite() && c.y.is_finite() {
                lo = lo.min(c);
                hi = hi.max(c);
                any = true;
            }
        }
    }
    any.then_some((lo, hi))
}

fn draw_text(painter: &egui::Painter, pts: &[Pos2; 4], text: &layout_scene::TextDraw, scale: f32, fade: f32) {
    if text.text.is_empty() {
        return;
    }
    let bb = Rect::from_points(pts);
    let (x, hx) = match text.h_align {
        1 => (bb.left(), egui::Align::Min),
        2 => (bb.right(), egui::Align::Max),
        _ => (bb.center().x, egui::Align::Center),
    };
    let (y, vy) = match text.v_align {
        1 => (bb.top(), egui::Align::Min),
        2 => (bb.bottom(), egui::Align::Max),
        _ => (bb.center().y, egui::Align::Center),
    };
    let size = (text.size * scale).clamp(4.0, 200.0);
    painter.text(
        Pos2::new(x, y),
        egui::Align2([hx, vy]),
        &text.text,
        egui::FontId::proportional(size),
        text.top.gamma_multiply(fade),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_game_text(
    painter: &egui::Painter,
    pts: &[Pos2; 4],
    text: &layout_scene::TextDraw,
    font: &GameFont,
    sheets: &[egui::TextureId],
    scale: f32,
    fade: f32,
    engine: crate::data::game_font::TextEngine,
) {
    if text.text.is_empty() || font.height <= 0.0 || font.width <= 0.0 {
        return;
    }
    // Transform from local screen-oriented pane coordinates (0..pane_w, 0..pane_h) using actual pane corners
    let right_vec = pts[1] - pts[0];
    let down_vec = pts[2] - pts[0];
    let pw = right_vec.length();
    let ph = down_vec.length();
    let use_basis = pw > 1.0 && ph > 1.0;

    let bb = Rect::from_points(pts);
    let pane_w = if use_basis { pw } else { bb.width() };
    let pane_h = if use_basis { ph } else { bb.height() };

    let fitted = font.fit_layout_text(
        &text.text,
        text.autofit,
        text.pane_w,
        text.pane_h,
        text.size_x,
        text.size,
        text.char_space,
        text.line_space,
        engine,
    );
    let sx = fitted.sx * scale;
    let sy = fitted.sy * scale;
    let line_h = fitted.line_h * scale;
    let block_w = fitted.block_w * scale;
    let block_h = fitted.block_h * scale;
    let lines = &fitted.lines;

    let x0 = match text.h_align {
        1 => 0.0,
        2 => pane_w - block_w,
        _ => (pane_w - block_w) * 0.5,
    };
    let y0 = match text.v_align {
        1 => 0.0,
        2 => pane_h - block_h,
        _ => (pane_h - block_h) * 0.5,
    };
    let line_align = match text.line_align {
        1 => 1,
        2 => 0,
        3 => 2,
        _ => text.h_align,
    };

    let map_pt = |lx: f32, ly: f32| -> Pos2 {
        if use_basis {
            pts[0] + right_vec * (lx / pw) + down_vec * (ly / ph)
        } else {
            Pos2::new(bb.left() + lx, bb.top() + ly)
        }
    };

    let mut meshes: Vec<egui::Mesh> = sheets.iter().map(|id| egui::Mesh::with_texture(*id)).collect();
    let half_u = 0.5 / font.sheet_w.max(1.0);
    let half_v = 0.5 / font.sheet_h.max(1.0);
    let (top_col, bot_col) = (text.top.gamma_multiply(fade), text.bottom.gamma_multiply(fade));

    for (i, (glyphs, width)) in lines.iter().enumerate() {
        let w = width * sx;
        let lx = match line_align {
            1 => x0,
            2 => x0 + block_w - w,
            _ => x0 + (block_w - w) * 0.5,
        };
        let ly = y0 + i as f32 * line_h;
        for g in glyphs {
            let Some(mesh) = meshes.get_mut(g.sheet) else { continue };
            let x_a = lx + g.rect.min.x * sx;
            let x_b = lx + g.rect.max.x * sx;
            let y_a = ly + g.rect.min.y * sy;
            let y_b = ly + g.rect.max.y * sy;
            let uv = Rect::from_min_max(g.uv.min, g.uv.max - Vec2::new(half_u, half_v));
            let base = mesh.vertices.len() as u32;
            for (pos, uv_p, color) in [
                (map_pt(x_a, y_a), uv.left_top(), top_col),
                (map_pt(x_b, y_a), uv.right_top(), top_col),
                (map_pt(x_a, y_b), uv.left_bottom(), bot_col),
                (map_pt(x_b, y_b), uv.right_bottom(), bot_col),
            ] {
                mesh.vertices.push(egui::epaint::Vertex { pos, uv: uv_p, color });
            }
            mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base + 2, base + 1, base + 3]);
        }
    }
    for mesh in meshes {
        if !mesh.vertices.is_empty() {
            painter.add(egui::Shape::mesh(mesh));
        }
    }
}

fn additive_color(c: Color32) -> Color32 {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    let premul = |x: u8| ((x as u32 * a as u32) / 255) as u8;
    Color32::from_rgba_premultiplied(premul(r), premul(g), premul(b), 0)
}

fn resize_anchor_factors(base_pos: u8, dx_side: i8, dy_side: i8) -> (f32, f32) {
    let h = base_pos & 3;
    let v = (base_pos >> 2) & 3;
    let fx = match dx_side {
        1 => match h {
            1 => 0.0,
            2 => 1.0,
            _ => 0.5,
        },
        -1 => match h {
            1 => -1.0,
            2 => 0.0,
            _ => -0.5,
        },
        _ => 0.0,
    };
    let fy = match dy_side {
        1 => match v {
            2 => 0.0,
            1 => 1.0,
            _ => 0.5,
        },
        -1 => match v {
            2 => -1.0,
            1 => 0.0,
            _ => -0.5,
        },
        _ => 0.0,
    };
    (fx, fy)
}

fn resize_handles(corners: &[Pos2; 4]) -> [(i8, i8, Pos2); 8] {
    let [tl, tr, bl, br] = *corners;
    let mid = |a: Pos2, b: Pos2| Pos2::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
    [
        (-1, 1, tl),
        (0, 1, mid(tl, tr)),
        (1, 1, tr),
        (1, 0, mid(tr, br)),
        (1, -1, br),
        (0, -1, mid(bl, br)),
        (-1, -1, bl),
        (-1, 0, mid(tl, bl)),
    ]
}

/// The picture or colour of one piece of a layout, at these corners of the screen.
#[allow(clippy::too_many_arguments)]
pub fn paint_picture(ctx: &egui::Context, painter: &egui::Painter, bank: &mut LayoutTexBank, quad: &Quad, pts: &[Pos2; 4], fade: f32, tex: Option<&Path>, tex2: Option<&Path>) {
    let tex_id = tex.and_then(|p| bank.get(ctx, p, quad.black, quad.white, quad.wrap, quad.linear, tex2));
    let mut mesh = match tex_id {
        Some(id) => egui::Mesh::with_texture(id),
        None => egui::Mesh::default(),
    };
    for i in 0..4 {
        let uv = if tex_id.is_some() { quad.uv[i] } else { Pos2::ZERO };
        let mut color = quad.colors[i].gamma_multiply(fade);
        if tex_id.is_none() && quad.texture.is_some() {
            color = theme::COL_STRING.gamma_multiply(0.25 * fade);
        } else if quad.blend == BlendMode::Additive {
            color = additive_color(color);
        } else if quad.blend == BlendMode::Subtract {
            color = color.gamma_multiply(0.45);
        }
        mesh.vertices.push(egui::epaint::Vertex { pos: pts[i], uv, color });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 2, 1, 3]);
    painter.add(egui::Shape::mesh(mesh));
}

pub type Fonts = HashMap<String, Option<std::sync::Arc<GameFont>>>;

/// The text of one piece of a layout, in the game's own font.
#[allow(clippy::too_many_arguments)]
pub fn paint_text(app: &mut ViewerApp, ctx: &egui::Context, painter: &egui::Painter, bank: &mut LayoutTexBank, fonts: &mut Fonts, engine: crate::data::game_font::TextEngine, quad: &Quad, pts: &[Pos2; 4], scale: f32, fade: f32) {
    let Some(text) = &quad.text else { return };
    let root = app.dirs.root.clone();
    let font = text.font.as_ref().and_then(|name| game_font(&root, fonts, name));
    let sheets: Vec<Option<egui::TextureId>> = match &font {
        Some(f) => f
            .sheets
            .iter()
            .filter_map(|p| {
                let id = if text.black != Color32::from_rgba_premultiplied(0, 0, 0, 0) {
                    bank.get(ctx, p, text.black, text.white, (0, 0), true, None)?
                } else {
                    app.font_tex.get(ctx, &app.pool, p)?.id()
                };
                Some(Some(id))
            })
            .collect(),
        None => Vec::new(),
    };
    match &font {
        Some(f) if sheets.len() == f.sheets.len() => {
            let sheets: Vec<egui::TextureId> = sheets.into_iter().flatten().collect();
            draw_game_text(painter, pts, text, f, &sheets, scale, fade, engine);
        }
        _ => draw_text(painter, pts, text, scale, fade),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fit {
    Good,
    /// the game version shrinks the letters a lot
    Tiny,
    TooLong,
}

/// How the text of a pane, drawn like the game does, gets along with the size of the pane.
pub fn text_fit(root: &std::path::Path, fonts: &mut Fonts, engine: crate::data::game_font::TextEngine, quad: &Quad) -> Fit {
    let Some(t) = &quad.text else { return Fit::Good };
    let Some(font) = t.font.as_ref().and_then(|name| game_font(root, fonts, name)) else { return Fit::Good };
    let f = font.fit_layout_text(&t.text, t.autofit, t.pane_w, t.pane_h, t.size_x, t.size, t.char_space, t.line_space, engine);
    // the space under the last line may stick out
    if f.block_h > t.pane_h + f.line_h * 0.3 || f.block_w > t.pane_w * 1.02 {
        Fit::TooLong
    } else if f.scale_x < 0.72 {
        Fit::Tiny
    } else {
        Fit::Good
    }
}

/// Draws the layout scene, processes canvas pan/zoom/selection/gizmo drags,
/// and returns `(doc_edited, pending_snapshot_needed)` flags via closures.
#[allow(clippy::too_many_arguments)]
pub fn show_canvas(
    app: &mut ViewerApp,
    ui: &mut egui::Ui,
    scene: &Scene,
    doc: &mut Option<serde_json::Value>,
    cfg: &mut CanvasViewCfg<'_>,
    mut on_snapshot: impl FnMut(&mut Option<serde_json::Value>),
) -> bool {
    let mut edited = false;
    let size = ui.available_size();
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);

    let (sw, sh) = (scene.width.max(1.0), scene.height.max(1.0));
    if *cfg.fit_content_pending {
        *cfg.fit_content_pending = false;
        if let Some((lo, hi)) = compute_content_bounds(scene, cfg.show_hidden) {
            let cw = (hi.x - lo.x).max(sw).max(1.0);
            let ch = (hi.y - lo.y).max(sh).max(1.0);
            let scale = ((rect.width() - 32.0) / cw).min((rect.height() - 32.0) / ch).clamp(0.05, 8.0);
            *cfg.zoom = scale;
            let mid_x = (lo.x + hi.x) * 0.5;
            let mid_y = (lo.y + hi.y) * 0.5;
            *cfg.offset = Vec2::new(-mid_x * scale, mid_y * scale);
            *cfg.fit = false;
        }
    } else if *cfg.fit {
        let scale = ((rect.width() - 32.0) / sw).min((rect.height() - 32.0) / sh).clamp(0.05, 8.0);
        *cfg.zoom = scale;
        *cfg.offset = Vec2::ZERO;
    }

    let scale = (*cfg.zoom).max(0.01);
    let centre = rect.center() + *cfg.offset;
    let to_screen = |p: Pos2| Pos2::new(centre.x + p.x * scale, centre.y - p.y * scale);
    let screen_rect = Rect::from_center_size(centre, Vec2::new(sw * scale, sh * scale));

    // Background & Grid
    draw_canvas_bg(&painter, rect, cfg.bg);
    if cfg.bg == CanvasBg::Black {
        painter.rect_filled(screen_rect, 0.0, Color32::BLACK);
    }
    if cfg.show_grid {
        draw_grid(&painter, rect, centre, scale);
    }

    // Input handling: Wheel zoom
    if response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            let pointer = ui.input(|i| i.pointer.hover_pos());
            crate::ui::wheel_zoom(cfg.zoom, cfg.offset, scroll, rect.center(), pointer);
            *cfg.fit = false;
        }
    }
    if response.double_clicked() {
        *cfg.fit = true;
        *cfg.offset = Vec2::ZERO;
    }

    // Draw quads
    let scene_painter = if cfg.clip {
        painter.with_clip_rect(screen_rect.intersect(rect))
    } else {
        painter.clone()
    };
    let ctx = ui.ctx().clone();
    let pointer = response.hover_pos();
    let mut hovered_quad: Option<&Quad> = None;

    for quad in &scene.quads {
        if !quad.visible && !cfg.show_hidden {
            continue;
        }
        let pts = quad.corners.map(to_screen);
        let fade = if quad.visible { 1.0 } else { 0.35 };
        if !quad.frame_only {
            let tex1_path = if cfg.show_textures {
                quad.texture.as_ref().and_then(|name| {
                    app.data
                        .as_deref()?
                        .textures
                        .resolve_in_arc(&quad.tex_arc, name)
                        .map(|t| t.path.clone())
                })
            } else {
                None
            };
            let tex2_path = if cfg.show_textures {
                quad.texture2.as_ref().and_then(|name| {
                    app.data
                        .as_deref()?
                        .textures
                        .resolve_in_arc(&quad.tex_arc, name)
                        .map(|t| t.path.clone())
                })
            } else {
                None
            };
            paint_picture(&ctx, &scene_painter, cfg.tex_bank, quad, &pts, fade, tex1_path.as_deref(), tex2_path.as_deref());
        }
        paint_text(app, &ctx, &scene_painter, cfg.tex_bank, cfg.fonts, cfg.engine, quad, &pts, scale, fade);

        if cfg.show_labels && quad.frame_only && quad.depth == 0 {
            let outline = vec![pts[0], pts[1], pts[3], pts[2], pts[0]];
            scene_painter.add(egui::Shape::line(outline, Stroke::new(1.0, theme::INFO.gamma_multiply(0.35))));
        }

        if let Some(p) = pointer
            && quad.depth == 0 && point_in_quad(p, &pts) {
                hovered_quad = Some(quad);
            }
    }

    // Dim outside 3DS screen bounds
    if !cfg.clip && cfg.dim_outside {
        let veil = Color32::from_rgba_unmultiplied(6, 7, 10, 125);
        let inter = screen_rect.intersect(rect);
        if inter.is_positive() {
            if inter.top() > rect.top() {
                painter.rect_filled(Rect::from_min_max(rect.left_top(), Pos2::new(rect.right(), inter.top())), 0.0, veil);
            }
            if inter.bottom() < rect.bottom() {
                painter.rect_filled(Rect::from_min_max(Pos2::new(rect.left(), inter.bottom()), rect.right_bottom()), 0.0, veil);
            }
            if inter.left() > rect.left() {
                painter.rect_filled(Rect::from_min_max(Pos2::new(rect.left(), inter.top()), Pos2::new(inter.left(), inter.bottom())), 0.0, veil);
            }
            if inter.right() < rect.right() {
                painter.rect_filled(Rect::from_min_max(Pos2::new(inter.right(), inter.top()), Pos2::new(rect.right(), inter.bottom())), 0.0, veil);
            }
        } else {
            painter.rect_filled(rect, 0.0, veil);
        }
    }

    if cfg.show_screen_frame {
        painter.rect_stroke(screen_rect, 0.0, Stroke::new(1.2, theme::BORDER_LIGHT), egui::StrokeKind::Outside);
    }

    // Selected pane overlay & gizmos
    let sel_node = (*cfg.selected_pane).and_then(|idx| scene.panes.get(idx)).cloned();
    if let Some(node) = &sel_node {
        let pts = node.corners.map(to_screen);
        let outline = vec![pts[0], pts[1], pts[3], pts[2], pts[0]];
        painter.add(egui::Shape::line(outline, Stroke::new(2.0, theme::ACCENT)));
        let pivot = to_screen(node.pivot);

        if cfg.show_gizmos {
            match cfg.tool {
                LayoutTool::Select => {
                    painter.circle_filled(pivot, 3.5, theme::ACCENT);
                }
                LayoutTool::Move => {
                    let x_tip = pivot + Vec2::new(40.0, 0.0);
                    let y_tip = pivot + Vec2::new(0.0, -40.0);
                    painter.line_segment([pivot, x_tip], Stroke::new(2.2, theme::ERR));
                    painter.add(egui::Shape::convex_polygon(
                        vec![x_tip + Vec2::new(7.0, 0.0), x_tip + Vec2::new(-3.0, -4.5), x_tip + Vec2::new(-3.0, 4.5)],
                        theme::ERR,
                        Stroke::NONE,
                    ));
                    painter.line_segment([pivot, y_tip], Stroke::new(2.2, theme::OK));
                    painter.add(egui::Shape::convex_polygon(
                        vec![y_tip + Vec2::new(0.0, -7.0), y_tip + Vec2::new(-4.5, 3.0), y_tip + Vec2::new(4.5, 3.0)],
                        theme::OK,
                        Stroke::NONE,
                    ));
                    painter.rect_filled(Rect::from_center_size(pivot, Vec2::splat(7.0)), 1.0, theme::ACCENT);
                }
                LayoutTool::Resize => {
                    for (_, _, pos) in resize_handles(&pts) {
                        let hr = Rect::from_center_size(pos, Vec2::splat(8.0));
                        painter.rect_filled(hr, 1.5, theme::ON_LIGHT);
                        painter.rect_stroke(hr, 1.5, Stroke::new(1.5, theme::ACCENT), egui::StrokeKind::Outside);
                    }
                    painter.circle_filled(pivot, 3.5, theme::ACCENT);
                }
                LayoutTool::Rotate => {
                    let radius = 44.0;
                    painter.circle_stroke(pivot, radius, Stroke::new(1.8, theme::INFO));
                    let rot_deg = doc
                        .as_ref()
                        .and_then(|d| layout_edit::read_pane_props(d, node.index))
                        .map(|s| s.rotate[2])
                        .unwrap_or(0.0);
                    let rad = rot_deg.to_radians();
                    let arm = pivot + Vec2::new(rad.cos() * radius, -rad.sin() * radius);
                    painter.line_segment([pivot, arm], Stroke::new(1.6, theme::ACCENT));
                    painter.circle_filled(arm, 5.0, theme::ACCENT);
                    painter.circle_filled(pivot, 3.5, theme::INFO);
                }
            }
        }
    }

    // Hover outline
    if let Some(quad) = hovered_quad {
        if Some(quad.pane.as_str()) != sel_node.as_ref().map(|n| n.name.as_str()) {
            let pts = quad.corners.map(to_screen);
            let outline = vec![pts[0], pts[1], pts[3], pts[2], pts[0]];
            painter.add(egui::Shape::line(outline, Stroke::new(1.2, theme::ACCENT.gamma_multiply(0.6))));
        }
        let texture = quad.texture.as_deref().unwrap_or("-");
        let note = if quad.visible { "" } else { "\nhidden until an animation shows it" };
        response.clone().on_hover_text(format!("{}  ({})\ntexture: {}{}", quad.pane, quad.kind, texture, note));
    }

    // Drag start detection (gizmos first, then selected pane body, else pan)
    if response.drag_started() {
        let middle = ui.input(|i| i.pointer.middle_down());
        let at = response.interact_pointer_pos();
        let mut chosen: Option<(usize, DragKind, Pos2)> = None;

        if !middle
            && let (Some(node), Some(p), Some(d)) = (&sel_node, at, doc.as_ref()) {
                let pts = node.corners.map(to_screen);
                let pivot = to_screen(node.pivot);
                if cfg.show_gizmos {
                    match cfg.tool {
                        LayoutTool::Move => {
                            if dist_to_segment(p, pivot, pivot + Vec2::new(44.0, 0.0)) <= 8.0 {
                                chosen = Some((node.index, DragKind::MoveX, pivot));
                            } else if dist_to_segment(p, pivot, pivot + Vec2::new(0.0, -44.0)) <= 8.0 {
                                chosen = Some((node.index, DragKind::MoveY, pivot));
                            }
                        }
                        LayoutTool::Resize => {
                            for (dx_s, dy_s, hp) in resize_handles(&pts) {
                                if p.distance(hp) <= 8.0 {
                                    chosen = Some((node.index, DragKind::Resize(dx_s, dy_s), pivot));
                                    break;
                                }
                            }
                        }
                        LayoutTool::Rotate => {
                            if (p.distance(pivot) - 44.0).abs() <= 10.0 || point_in_quad(p, &pts) {
                                chosen = Some((node.index, DragKind::Rotate, pivot));
                            }
                        }
                        LayoutTool::Select => {}
                    }
                }
                if chosen.is_none() && (point_in_quad(p, &pts) || scene.quads.iter().any(|q| q.pane_index == Some(node.index) && point_in_quad(p, &q.corners.map(to_screen)))) {
                    chosen = Some((node.index, DragKind::MoveFree, pivot));
                }
                if let Some((pidx, kind, piv)) = chosen
                    && let Some(st) = layout_edit::read_pane_props(d, pidx) {
                        on_snapshot(doc);
                        let start_angle = (p.y - piv.y).atan2(p.x - piv.x);
                        *cfg.drag = Some(DragState {
                            pane: pidx,
                            kind,
                            start_ptr: p,
                            start_translate: st.translate,
                            start_rotate: st.rotate,
                            start_size: st.size,
                            base_pos: st.base_pos,
                            pivot_screen: piv,
                            start_angle,
                        });
                    }
            }

        if cfg.drag.is_none() {
            *cfg.drag = Some(DragState {
                pane: 0,
                kind: DragKind::Pan,
                start_ptr: at.unwrap_or(Pos2::ZERO),
                start_translate: [0.0; 3],
                start_rotate: [0.0; 3],
                start_size: [0.0; 2],
                base_pos: 0,
                pivot_screen: Pos2::ZERO,
                start_angle: 0.0,
            });
        }
    }

    if response.dragged()
        && let Some(drag) = cfg.drag.clone() {
            if drag.kind == DragKind::Pan {
                *cfg.offset += response.drag_delta();
                *cfg.fit = false;
            } else if let (Some(cur_ptr), Some(d), Some(node)) = (response.interact_pointer_pos(), doc.as_mut(), scene.panes.get(drag.pane)) {
                let dscreen = cur_ptr - drag.start_ptr;
                let dworld = Vec2::new(dscreen.x / scale, -dscreen.y / scale);
                let step = if cfg.snap { cfg.snap_step.max(0.25) } else { 0.0 };
                match drag.kind {
                    DragKind::MoveFree => {
                        let (lx, ly) = node.parent_xf.inv_delta_2d(dworld.x, dworld.y);
                        let nx = round_snap(drag.start_translate[0] + lx, step);
                        let ny = round_snap(drag.start_translate[1] + ly, step);
                        edited |= layout_edit::set_translate(d, drag.pane, [nx, ny, drag.start_translate[2]]);
                    }
                    DragKind::MoveX => {
                        let (lx, ly) = node.parent_xf.inv_delta_2d(dworld.x, 0.0);
                        let nx = round_snap(drag.start_translate[0] + lx, step);
                        let ny = round_snap(drag.start_translate[1] + ly, step);
                        edited |= layout_edit::set_translate(d, drag.pane, [nx, ny, drag.start_translate[2]]);
                    }
                    DragKind::MoveY => {
                        let (lx, ly) = node.parent_xf.inv_delta_2d(0.0, dworld.y);
                        let nx = round_snap(drag.start_translate[0] + lx, step);
                        let ny = round_snap(drag.start_translate[1] + ly, step);
                        edited |= layout_edit::set_translate(d, drag.pane, [nx, ny, drag.start_translate[2]]);
                    }
                    DragKind::Rotate => {
                        let cur_ang = (cur_ptr.y - drag.pivot_screen.y).atan2(cur_ptr.x - drag.pivot_screen.x);
                        // screen Y is down while layout Y is up, so negate delta angle
                        let delta_deg = -(cur_ang - drag.start_angle).to_degrees();
                        let mut nz = drag.start_rotate[2] + delta_deg;
                        if cfg.snap {
                            nz = (nz / 15.0).round() * 15.0;
                        } else {
                            nz = (nz * 100.0).round() / 100.0;
                        }
                        edited |= layout_edit::set_rotate(d, drag.pane, [drag.start_rotate[0], drag.start_rotate[1], nz]);
                    }
                    DragKind::Resize(dx_s, dy_s) => {
                        let (lx, ly) = node.world_xf.inv_delta_2d(dworld.x, dworld.y);
                        let mut dw = if dx_s != 0 { lx * dx_s as f32 } else { 0.0 };
                        let mut dh = if dy_s != 0 { ly * dy_s as f32 } else { 0.0 };
                        let keep_aspect = ui.input(|i| i.modifiers.shift) && dx_s != 0 && dy_s != 0 && drag.start_size[1] > 0.0;
                        if keep_aspect {
                            let ratio = drag.start_size[0] / drag.start_size[1];
                            if dw.abs() >= dh.abs() {
                                dh = dw / ratio;
                            } else {
                                dw = dh * ratio;
                            }
                        }
                        let new_w = round_snap((drag.start_size[0] + dw).max(1.0), step);
                        let new_h = round_snap((drag.start_size[1] + dh).max(1.0), step);
                        let actual_dw = new_w - drag.start_size[0];
                        let actual_dh = new_h - drag.start_size[1];
                        let (fx, fy) = resize_anchor_factors(drag.base_pos, dx_s, dy_s);
                        let tx = ((drag.start_translate[0] + actual_dw * fx) * 100.0).round() / 100.0;
                        let ty = ((drag.start_translate[1] + actual_dh * fy) * 100.0).round() / 100.0;
                        edited |= layout_edit::set_size(d, drag.pane, [new_w, new_h]);
                        edited |= layout_edit::set_translate(d, drag.pane, [tx, ty, drag.start_translate[2]]);
                    }
                    DragKind::Pan => {}
                }
            }
        }
    if response.drag_stopped() {
        *cfg.drag = None;
    }

    // Click to select topmost pane under pointer (Alt cycles overlapping panes)
    if response.clicked()
        && let Some(p) = response.interact_pointer_pos() {
            let mut hits: Vec<usize> = scene
                .quads
                .iter()
                .filter(|q| q.depth == 0 && (q.visible || cfg.show_hidden))
                .filter(|q| point_in_quad(p, &q.corners.map(to_screen)))
                .filter_map(|q| q.pane_index)
                .collect();
            // Deduplicate preserving top-to-bottom order
            let mut top_down: Vec<usize> = Vec::new();
            for idx in hits.drain(..).rev() {
                if !top_down.contains(&idx) {
                    top_down.push(idx);
                }
            }
            if top_down.is_empty() {
                *cfg.selected_pane = None;
            } else if ui.input(|i| i.modifiers.alt) {
                let next = cfg
                    .selected_pane
                    .and_then(|cur| top_down.iter().position(|&x| x == cur))
                    .map(|pos| top_down[(pos + 1) % top_down.len()])
                    .unwrap_or(top_down[0]);
                *cfg.selected_pane = Some(next);
            } else {
                *cfg.selected_pane = Some(top_down[0]);
            }
        }

    // Bottom-left viewport HUD
    let hud_text = if let Some(p) = pointer.filter(|p| rect.contains(*p)) {
        let lx = (p.x - centre.x) / scale;
        let ly = -(p.y - centre.y) / scale;
        format!(
            "{:.0}, {:.0}  \u{b7}  {:.0}%  \u{b7}  {}x{}  \u{b7}  {}{}",
            lx,
            ly,
            scale * 100.0,
            sw as i32,
            sh as i32,
            cfg.tool.label(),
            if cfg.snap { format!(" (snap {}px)", cfg.snap_step) } else { String::new() }
        )
    } else {
        format!(
            "{:.0}%  \u{b7}  {}x{}  \u{b7}  {}  \u{b7}  {} panes",
            scale * 100.0,
            sw as i32,
            sh as i32,
            cfg.tool.label(),
            scene.panes.len()
        )
    };
    let hud_pos = rect.left_bottom() + Vec2::new(10.0, -10.0);
    let galley = painter.layout_no_wrap(hud_text, egui::FontId::proportional(11.0), theme::TEXT_DIM);
    let hud_rect = Rect::from_min_size(hud_pos - Vec2::new(4.0, galley.size().y + 4.0), galley.size() + Vec2::new(10.0, 6.0));
    painter.rect_filled(hud_rect, 4.0, Color32::from_rgba_unmultiplied(12, 14, 18, 200));
    painter.galley(hud_rect.left_top() + Vec2::new(5.0, 3.0), galley, theme::TEXT_DIM);

    edited
}
