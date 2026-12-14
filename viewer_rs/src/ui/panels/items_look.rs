//! The Items editor's "Look in 3D" pieces: a small live viewport for an item's weapon / armour model
//! (or the OBJ being imported, with its scale / rotation / offset applied), and the click-to-set grip
//! picker for pixel-sprite weapons.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};

use eframe::egui;

use crate::math::Vec3;
use crate::render::camera::Camera;
use crate::render::gpu::{GlRenderer, RenderOptions};
use crate::render::mesh::{Bounds, Mesh, STRIDE};
use crate::theme;

/// The OBJ import transform, applied the way tools.weapon_model applies it: rotate X, Y, Z (degrees),
/// then scale, then offset.
#[derive(Clone, Copy, PartialEq)]
pub struct Xform {
    pub scale: f32,
    pub offset: [f32; 3],
    pub rot: [f32; 3],
}

fn rotate_xyz(v: [f32; 3], deg: [f32; 3]) -> [f32; 3] {
    let [mut x, mut y, mut z] = v;
    let (rx, ry, rz) = (deg[0].to_radians(), deg[1].to_radians(), deg[2].to_radians());
    if rx.abs() > 1e-9 {
        let (s, c) = rx.sin_cos();
        (y, z) = (y * c - z * s, y * s + z * c);
    }
    if ry.abs() > 1e-9 {
        let (s, c) = ry.sin_cos();
        (x, z) = (x * c + z * s, -x * s + z * c);
    }
    if rz.abs() > 1e-9 {
        let (s, c) = rz.sin_cos();
        (x, y) = (x * c - y * s, x * s + y * c);
    }
    [x, y, z]
}

fn apply_xform(mesh: &mut Mesh, t: Xform) {
    let n = mesh.vertices.len() / STRIDE;
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for i in 0..n {
        let v = &mut mesh.vertices[i * STRIDE..(i + 1) * STRIDE];
        let p = rotate_xyz([v[0], v[1], v[2]], t.rot);
        let p = [p[0] * t.scale + t.offset[0], p[1] * t.scale + t.offset[1], p[2] * t.scale + t.offset[2]];
        let nn = rotate_xyz([v[3], v[4], v[5]], t.rot);
        v[..3].copy_from_slice(&p);
        v[3..6].copy_from_slice(&nn);
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }
    if n > 0 {
        let b = || Bounds { min: Vec3::new(min[0], min[1], min[2]), max: Vec3::new(max[0], max[1], max[2]) };
        mesh.bounds = b();
        mesh.raw_bounds = b();
    }
}

/// Longest side of a mesh, in game units.
pub fn length_of(mesh: &Mesh) -> f32 {
    let s = mesh.bounds.size();
    s.x.max(s.y).max(s.z)
}

pub struct LookPreview {
    key: String,
    source: String,
    mesh: Option<Arc<Mesh>>,
    mesh_id: u64,
    rx: Option<Receiver<(String, Result<Mesh, String>)>>,
    loading: bool,
    error: Option<String>,
    camera: Camera,
    frame_pending: bool,
    /// longest side of the shown model (game units)
    pub length: Option<f32>,
    /// the camera was last framed on a character
    /// what the camera was last framed for: 0 the plain model, 1 a character, 2 a posed item on its own
    hero_framed: u8,
}

impl Default for LookPreview {
    fn default() -> Self {
        Self {
            key: String::new(),
            source: String::new(),
            mesh: None,
            mesh_id: 1,
            rx: None,
            loading: false,
            error: None,
            camera: Camera::default(),
            frame_pending: true,
            length: None,
            hero_framed: 0,
        }
    }
}

impl LookPreview {
    /// Show `obj` under `key` (the key changes whenever the picture should change). `xform` is applied
    /// to the loaded mesh; the camera only re-frames when the file itself changes, so a scale change
    /// is visible as a size change.
    pub fn request(&mut self, key: &str, obj: Option<PathBuf>, xform: Option<Xform>, missing: &str) {
        if self.key == key {
            return;
        }
        self.key = key.to_string();
        let source = obj.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        if source != self.source {
            self.source = source;
            self.frame_pending = true;
            self.mesh = None;
            self.length = None;
        }
        self.error = None;
        let Some(obj) = obj else {
            self.loading = false;
            self.rx = None;
            self.mesh = None;
            self.length = None;
            self.error = Some(missing.to_string());
            return;
        };
        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.loading = true;
        let key = key.to_string();
        std::thread::spawn(move || {
            let mut res = crate::render::mesh::load_obj(&obj);
            if let (Ok(mesh), Some(t)) = (&mut res, xform) {
                apply_xform(mesh, t);
            }
            let _ = tx.send((key, res));
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if self.loading {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
        let Some((key, res)) = self.rx.as_ref().and_then(|rx| rx.try_recv().ok()) else { return };
        if key != self.key {
            return;
        }
        self.rx = None;
        self.loading = false;
        match res {
            Ok(mesh) => {
                self.length = Some(length_of(&mesh));
                self.mesh = Some(Arc::new(mesh));
                self.mesh_id = crate::render::gpu::next_mesh_id();
            }
            Err(e) => {
                self.mesh = None;
                self.length = None;
                self.error = Some(e);
            }
        }
    }

    /// The viewport: drag to orbit, right-drag to pan, scroll to zoom, double-click to re-frame. With
    /// `hero`, the posed character is the main mesh and the item rides on its attach matrix.
    pub fn show(&mut self, ui: &mut egui::Ui, renderer: Arc<Mutex<GlRenderer>>, size: egui::Vec2, hero: Option<super::items_hero::HeroFrame>) {
        self.poll(ui.ctx());
        let hero_mode = hero.is_some();
        let frame_mode: u8 = match &hero {
            None => 0,
            Some(h) if h.solo => 2,
            Some(_) => 1,
        };
        if frame_mode != self.hero_framed {
            self.frame_pending = true;
        }
        egui::Frame::new()
            .fill(theme::BG)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(6.0)
            .show(ui, |ui| {
                ui.allocate_ui(size, |ui| {
                    ui.set_min_size(size);
                    let (main, pose, instances, bounds) = if let Some(h) = hero {
                        let mut inst = crate::app::Instances::default();
                        if h.solo {
                            // the main mesh is the posed item itself
                        } else if let Some((m, serial, verts, vis)) = &h.item {
                            // the item posed by its own clip (whips coil instead of the straight bind shape);
                            // the clip also hides the straight rope parts
                            let key = format!("items_look_item_{}_posed", self.mesh_id);
                            inst.uploads.push((key.clone(), m.clone()));
                            inst.poses.push((key.clone(), *serial, verts.clone()));
                            inst.model_vis.insert(key.clone(), vis.clone());
                            inst.draws.push((key, h.attach));
                        } else if let Some(m) = &self.mesh {
                            let key = format!("items_look_item_{}", self.mesh_id);
                            inst.uploads.push((key.clone(), m.clone()));
                            inst.draws.push((key, h.attach));
                        }
                        // a posed item on its own: frame the posed shape (a coiled whip, not its 2.8-unit bind shape)
                        let b = if h.solo { posed_bounds(&h.pose.vertices).unwrap_or(h.mesh.bounds) } else { h.mesh.bounds };
                        (Some((h.mesh_id, h.mesh)), Some(h.pose), Some(inst), b)
                    } else {
                        let Some(mesh) = self.mesh.clone() else {
                            ui.centered_and_justified(|ui| {
                                if self.loading {
                                    ui.label(theme::dim_label("Loading the model\u{2026}"));
                                } else if let Some(err) = &self.error {
                                    ui.label(theme::faint_label(err.as_str()));
                                } else {
                                    ui.label(theme::faint_label("No 3D model"));
                                }
                            });
                            return;
                        };
                        let b = mesh.bounds;
                        (Some((self.mesh_id, mesh)), None, None, b)
                    };
                    if self.frame_pending {
                        self.camera = Camera::default();
                        self.camera.frame_for_aspect(&bounds, size.x / size.y.max(1.0));
                        self.frame_pending = false;
                        self.hero_framed = frame_mode;
                    }
                    let opts = RenderOptions { show_grid: true, show_axes: false, ..Default::default() };
                    let resp = crate::app::paint_mesh_viewport_scene(ui, renderer, &self.camera, opts, main, pose, instances, true)
                        .on_hover_text("Drag to turn \u{b7} right-drag to move \u{b7} scroll to zoom \u{b7} double-click to reset");
                    if hero_mode {
                        ui.ctx().request_repaint();
                    }
                    if resp.dragged_by(egui::PointerButton::Primary) {
                        let d = resp.drag_delta();
                        self.camera.orbit(d.x, d.y);
                    }
                    if resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Middle) {
                        let d = resp.drag_delta();
                        self.camera.pan(d.x, d.y, resp.rect.height());
                    }
                    if resp.hovered() {
                        // take the wheel so the editor page around the viewport does not scroll as well
                        let scroll = ui.input_mut(|i| {
                            let y = i.smooth_scroll_delta.y;
                            i.smooth_scroll_delta = egui::Vec2::ZERO;
                            y
                        });
                        if scroll != 0.0 {
                            self.camera.zoom(scroll);
                        }
                    }
                    if resp.double_clicked() {
                        self.frame_pending = true;
                    }
                    if self.loading {
                        ui.painter().text(
                            resp.rect.right_top() + egui::vec2(-8.0, 8.0),
                            egui::Align2::RIGHT_TOP,
                            "updating\u{2026}",
                            egui::FontId::proportional(11.0),
                            theme::TEXT_FAINT,
                        );
                    }
                });
            });
    }
}

/// A loaded sprite for the grip picker: (path, texture or None when it could not be read, [w, h]).
pub type SpriteTex = Option<(String, Option<egui::TextureHandle>, [usize; 2])>;

/// Shows the sprite big, with a pixel grid, and lets a click set the grip (the point the hand holds,
/// counted in pixels from the bottom-left corner, as tools.weapon_model reads it). Returns the sprite
/// size in pixels when it loaded.
pub fn sprite_grip(ui: &mut egui::Ui, cache: &mut SpriteTex, path: &str, grip: &mut [f32; 2], box_px: f32) -> Option<[usize; 2]> {
    let path = path.trim();
    if cache.as_ref().map(|c| c.0.as_str()) != Some(path) {
        *cache = Some(match crate::utils::decode_image(std::path::Path::new(path), None) {
            Ok(img) => {
                let size = img.size;
                (path.to_string(), Some(ui.ctx().load_texture(format!("item_sprite/{path}"), img, egui::TextureOptions::NEAREST)), size)
            }
            Err(_) => (path.to_string(), None, [0, 0]),
        });
    }
    let Some((_, Some(tex), [w, h])) = cache.as_ref() else {
        ui.label(egui::RichText::new("Could not read that PNG.").color(theme::ERR).size(12.0));
        return None;
    };
    let (w, h) = (*w, *h);
    let cell = (box_px / w.max(h) as f32).floor().max(1.0);
    let size = egui::vec2(cell * w as f32, cell * h as f32);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    // checkerboard so transparent pixels read as empty
    let check = (cell * 2.0).max(8.0);
    let mut y = rect.top();
    let mut row = 0;
    while y < rect.bottom() {
        let mut x = rect.left();
        let mut col = row;
        while x < rect.right() {
            let r = egui::Rect::from_min_max(egui::pos2(x, y), egui::pos2((x + check).min(rect.right()), (y + check).min(rect.bottom())));
            painter.rect_filled(r, 0.0, if col % 2 == 0 { theme::BG_INPUT } else { theme::BG_RAISED });
            x += check;
            col += 1;
        }
        y += check;
        row += 1;
    }
    painter.image(tex.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
    if cell >= 6.0 {
        let grid = egui::Stroke::new(1.0, egui::Color32::from_white_alpha(14));
        for i in 0..=w {
            let x = rect.left() + i as f32 * cell;
            painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], grid);
        }
        for j in 0..=h {
            let y = rect.top() + j as f32 * cell;
            painter.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], grid);
        }
    }
    painter.rect_stroke(rect, 0.0, egui::Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Outside);
    if let Some(p) = resp.interact_pointer_pos()
        && (resp.clicked() || resp.dragged())
    {
        let px = ((p.x - rect.left()) / cell).floor().clamp(0.0, w as f32 - 1.0);
        let py = ((rect.bottom() - p.y) / cell).floor().clamp(0.0, h as f32 - 1.0);
        *grip = [px + 0.5, py + 0.5];
    }
    // the hand marker
    let at = egui::pos2(rect.left() + grip[0] * cell, rect.bottom() - grip[1] * cell);
    painter.circle_stroke(at, (cell * 0.7).max(6.0), egui::Stroke::new(2.0, theme::ACCENT));
    painter.circle_filled(at, 2.5, theme::ACCENT);
    resp.on_hover_text("Click the pixel the hand should hold");
    Some([w, h])
}

/// Bounds of a posed vertex array (`STRIDE` floats per vertex).
fn posed_bounds(v: &[f32]) -> Option<crate::render::mesh::Bounds> {
    use crate::render::mesh::STRIDE;
    let mut it = v.chunks_exact(STRIDE);
    let first = it.next()?;
    let (mut lo, mut hi) = ([first[0], first[1], first[2]], [first[0], first[1], first[2]]);
    for c in it {
        for k in 0..3 {
            lo[k] = lo[k].min(c[k]);
            hi[k] = hi[k].max(c[k]);
        }
    }
    Some(crate::render::mesh::Bounds { min: crate::math::Vec3::new(lo[0], lo[1], lo[2]), max: crate::math::Vec3::new(hi[0], hi[1], hi[2]) })
}
