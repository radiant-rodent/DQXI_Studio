//! NPC walk paths in the Level Editor preview (3D and 2D): where a character with a walk path (actor `+0x10`,
//! `dqxi_formats::npc_path`) stands at a given preview time, and the view settings both views share.
//!
//! The preview walks the points in order at a steady speed, pauses at each point for its wait value (read as
//! seconds), and goes from the last point back to the first (a two-point path walks back and forth). The game's own
//! walking speed and end-of-path rule are not traced yet: the speeds are settings.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use dqxi_formats::npc_path::NpcPath;

static SHOW_PATHS: AtomicBool = AtomicBool::new(true);
static WALK: AtomicBool = AtomicBool::new(true);
/// world units per second (f32 bits)
static SPEED_3D: AtomicU32 = AtomicU32::new(0x3FCC_CCCD); // 1.6
/// pixels per second (f32 bits)
static SPEED_2D: AtomicU32 = AtomicU32::new(0x4200_0000); // 32.0

pub fn show_paths() -> bool {
    SHOW_PATHS.load(Ordering::Relaxed)
}
pub fn walking() -> bool {
    WALK.load(Ordering::Relaxed)
}
pub fn speed_3d() -> f32 {
    f32::from_bits(SPEED_3D.load(Ordering::Relaxed))
}
pub fn speed_2d() -> f32 {
    f32::from_bits(SPEED_2D.load(Ordering::Relaxed))
}

/// The View menu block (same settings in 3D and 2D).
pub fn view_menu(ui: &mut eframe::egui::Ui, is_2d: bool) {
    let mut show = show_paths();
    if ui.checkbox(&mut show, "NPC walk paths").on_hover_text("Draw the walk path of every character that has one (actor +0x10). Select a character to edit its points").changed() {
        SHOW_PATHS.store(show, Ordering::Relaxed);
    }
    let mut walk = walking();
    if ui.checkbox(&mut walk, "NPCs walk their paths").on_hover_text("Characters with a walk path walk it in the preview, pausing at each point for its wait time. Pause stops them (P in 3D, Space in 2D)").changed() {
        WALK.store(walk, Ordering::Relaxed);
    }
    ui.add_enabled_ui(walk, |ui| {
        ui.horizontal(|ui| {
            ui.label("NPC walk speed");
            if is_2d {
                let mut s = speed_2d();
                if ui.add(eframe::egui::DragValue::new(&mut s).range(4.0..=200.0).speed(0.5).suffix(" px/s")).on_hover_text("Preview speed only: the game's NPC walking speed is not traced yet").changed() {
                    SPEED_2D.store(s.to_bits(), Ordering::Relaxed);
                }
            } else {
                let mut s = speed_3d();
                if ui.add(eframe::egui::DragValue::new(&mut s).range(0.2..=10.0).speed(0.02).suffix(" u/s")).on_hover_text("Preview speed only: the game's NPC walking speed is not traced yet").changed() {
                    SPEED_3D.store(s.to_bits(), Ordering::Relaxed);
                }
            }
        });
    });
}

/// Where a walking character is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WalkState {
    pub pos: [f32; 3],
    /// direction of travel (b - a) of the current leg, or the zero vector while it stands at a point
    pub dir: [f32; 3],
    /// the point it stands at (while pausing), or None while walking
    pub at_point: Option<usize>,
}

/// Points of a path in the units the walk uses: 3D world positions, or 2D pixel positions (x, y, 0): the
/// character's spot in pixels plus the point offsets, which are in cells (8 px).
pub fn positions(path: &NpcPath, origin: Option<[f32; 3]>) -> Vec<[f32; 3]> {
    path.points
        .iter()
        .map(|p| match origin {
            Some(o) => [o[0] + p.pos[0] * 8.0, o[1] + p.pos[1] * 8.0, 0.0],
            None => p.pos,
        })
        .collect()
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt()
}

/// The walk at preview time `t` (seconds): pause at point k, then walk to point k + 1 (the last leg returns to the
/// first point), `speed` units per second.
pub fn walk_at(points: &[[f32; 3]], waits: &[f32], speed: f32, t: f64) -> Option<WalkState> {
    let n = points.len();
    if n == 0 {
        return None;
    }
    let wait = |k: usize| waits.get(k).copied().filter(|w| w.is_finite() && *w > 0.0).unwrap_or(0.0) as f64;
    if n == 1 {
        return Some(WalkState { pos: points[0], dir: [0.0; 3], at_point: Some(0) });
    }
    let speed = speed.max(0.01) as f64;
    let legs: Vec<f64> = (0..n).map(|k| dist(points[k], points[(k + 1) % n]) as f64 / speed).collect();
    let cycle: f64 = (0..n).map(|k| wait(k) + legs[k]).sum();
    if cycle <= 1e-6 {
        return Some(WalkState { pos: points[0], dir: [0.0; 3], at_point: Some(0) });
    }
    let mut at = t.rem_euclid(cycle);
    for k in 0..n {
        let w = wait(k);
        if at < w {
            return Some(WalkState { pos: points[k], dir: [0.0; 3], at_point: Some(k) });
        }
        at -= w;
        if at < legs[k] || k == n - 1 {
            let (a, b) = (points[k], points[(k + 1) % n]);
            let f = if legs[k] > 0.0 { (at / legs[k]).clamp(0.0, 1.0) as f32 } else { 1.0 };
            let pos = [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f];
            return Some(WalkState { pos, dir: [b[0] - a[0], b[1] - a[1], b[2] - a[2]], at_point: None });
        }
        at -= legs[k];
    }
    None
}

/// 3D: the walk of a character's path at time `t`, as (position, facing about the vertical axis, walking?).
pub fn walk_3d(path: &NpcPath, facing: f32, t: f64) -> Option<([f32; 3], f32, bool)> {
    let pts = positions(path, None);
    let waits: Vec<f32> = path.points.iter().map(|p| p.wait).collect();
    let s = walk_at(&pts, &waits, speed_3d(), t)?;
    match s.at_point {
        // standing at a point: the point's own facing when it pauses there, else keep the last heading
        Some(k) => {
            let p = &path.points[k];
            let prev = &pts[(k + pts.len() - 1) % pts.len()];
            let heading = (pts[k][0] - prev[0]).atan2(pts[k][2] - prev[2]);
            let f = if p.wait > 0.0 && p.facing.abs() > 1e-4 { p.facing } else if pts.len() > 1 { heading } else { facing };
            Some((s.pos, f, false))
        }
        None => Some((s.pos, s.dir[0].atan2(s.dir[2]), true)),
    }
}

/// 2D: the walk at time `t` as (pixel position of the sprite's spot, facing word with the direction 0..7 clockwise
/// from up in the high byte, walking?). `spot` = the character's own spot in pixels; the offsets are cells.
pub fn walk_2d(path: &NpcPath, spot: [f32; 2], facing: i64, t: f64) -> Option<([f32; 2], i64, bool)> {
    let pts = positions(path, Some([spot[0], spot[1], 0.0]));
    let waits: Vec<f32> = path.points.iter().map(|p| p.wait).collect();
    let s = walk_at(&pts, &waits, speed_2d(), t)?;
    let dir_of = |dx: f32, dy: f32| -> i64 {
        // 0 up, 2 right, 4 down, 6 left (odd = diagonals)
        let a = dx.atan2(-dy).rem_euclid(std::f32::consts::TAU);
        ((a / (std::f32::consts::TAU / 8.0)).round() as i64) & 7
    };
    match s.at_point {
        Some(k) => {
            let d = path.points[k].dir;
            let n = pts.len();
            let prev = pts[(k + n - 1) % n];
            let f = if d < 8 {
                d as i64
            } else if n > 1 && (pts[k][0] != prev[0] || pts[k][1] != prev[1]) {
                dir_of(pts[k][0] - prev[0], pts[k][1] - prev[1])
            } else {
                (facing >> 8) & 7
            };
            Some(([s.pos[0], s.pos[1]], f << 8, false))
        }
        None => Some(([s.pos[0], s.pos[1]], dir_of(s.dir[0], s.dir[1]) << 8, true)),
    }
}

const DIRS: [&str; 8] = ["up", "up-right", "right", "down-right", "down", "down-left", "left", "up-left"];

/// The colour of walk paths in both views (and of the point badges in the Inspector).
pub const PATH_COLOR: eframe::egui::Color32 = eframe::egui::Color32::from_rgb(0xf0, 0x96, 0x3c);

fn sel_key(id: &str) -> eframe::egui::Id {
    eframe::egui::Id::NULL.with(("npc_path_point", id))
}

/// The walk path point picked in the view or the Inspector (0-based) for the character `id`.
pub fn selected_point(ctx: &eframe::egui::Context, id: &str) -> Option<usize> {
    ctx.data(|d| d.get_temp::<usize>(sel_key(id)))
}

pub fn select_point(ctx: &eframe::egui::Context, id: &str, k: Option<usize>) {
    if selected_point(ctx, id) == k {
        return;
    }
    // the Inspector may already be drawn this frame (the view picks after it)
    ctx.request_repaint();
    ctx.data_mut(|d| match k {
        Some(k) => {
            d.insert_temp(sel_key(id), k);
        }
        None => {
            d.remove::<usize>(sel_key(id));
        }
    });
}

/// A round numbered badge (the same look as the points in the view); click picks the point.
fn point_badge(ui: &mut eframe::egui::Ui, k: usize, picked: bool) -> eframe::egui::Response {
    use eframe::egui;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
    let fill = if picked { crate::theme::ACCENT } else if resp.hovered() { PATH_COLOR.gamma_multiply(1.15) } else { PATH_COLOR };
    ui.painter().circle_filled(rect.center(), 9.0, fill);
    if picked {
        ui.painter().circle_stroke(rect.center(), 9.5, egui::Stroke::new(1.5, egui::Color32::WHITE));
    }
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, format!("{}", k + 1), egui::FontId::proportional(11.0), crate::theme::ON_LIGHT);
    resp.on_hover_text(format!("Point {}: click to edit its facing and motion", k + 1)).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The Inspector's "Walk path" section of a character (3D: world positions; 2D: cell offsets from its cell).
/// `here` = the character's position (3D world, 2D spot in pixels) for new points. Returns true when it changed.
pub fn path_editor(
    ui: &mut eframe::egui::Ui,
    id: &str,
    path: &mut Option<NpcPath>,
    original: Option<&NpcPath>,
    dim: dqxi_formats::npc_path::Dim,
    here: [f32; 3],
) -> bool {
    use crate::theme;
    use crate::ui::icons::{small_icon_button, Icon};
    use dqxi_formats::npc_path::{Dim, PathPoint};
    use eframe::egui;
    let mut changed = false;
    let title = match path {
        Some(p) => format!("Walk path  \u{b7}  {} points", p.points.len()),
        None => "Walk path".to_string(),
    };
    let ctx = ui.ctx().clone();
    crate::ui::widgets::section_card(ui, ("npc_path", id), &title, true, |ui| {
        let Some(p) = path.as_mut() else {
            ui.label(theme::faint_label("Stands still. A path makes it walk from point to point."));
            if crate::ui::widgets::btn(ui, "+ Add walk path").on_hover_text("Two points to start; add more here or Alt+click in the view").clicked() {
                let (a, b) = match dim {
                    Dim::D3 => (here, [here[0] + 2.0, here[1], here[2]]),
                    Dim::D2 => ([0.0; 3], [4.0, 0.0, 0.0]),
                };
                *path = Some(NpcPath { points: vec![PathPoint::new(dim, a), PathPoint::new(dim, b)], header_tail: vec![] });
                select_point(&ctx, id, Some(0));
                changed = true;
            }
            return;
        };
        let n = p.points.len();
        let mut pick = selected_point(&ctx, id).filter(|k| *k < n).unwrap_or(0);
        ui.label(theme::faint_label(match dim {
            Dim::D3 => "Walks the points in order, then back to 1. Drag them in the view (Shift: height); Alt+click adds one.",
            Dim::D2 => "Walks the points in order, then back to 1. Drag them in the view; Alt+click adds one.",
        }));
        ui.add_space(2.0);

        // -- the point table: one aligned row per point
        let axes: &[(usize, &str, &str)] = match dim {
            Dim::D3 => &[(0, "X", "World X"), (1, "Y", "World Y (height)"), (2, "Z", "World Z")],
            Dim::D2 => &[(0, "Right", "Cells to the right of the character's cell (8 px each)"), (1, "Down", "Cells below the character's cell (8 px each)")],
        };
        let field_w = match dim {
            Dim::D3 => 58.0,
            Dim::D2 => 64.0,
        };
        let mut remove: Option<usize> = None;
        let mut swap: Option<(usize, usize)> = None;
        let mut insert: Option<usize> = None;
        let row_h = 20.0;
        egui::Grid::new(("npc_path_grid", id))
            .num_columns(axes.len() + 3)
            .spacing([6.0, 3.0])
            .min_row_height(row_h)
            .with_row_color(move |row, _| (row == pick + 1).then_some(theme::BG_SELECT))
            .show(ui, |ui| {
                ui.label("");
                for (_, name, tip) in axes {
                    ui.vertical_centered(|ui| ui.label(theme::faint_label(*name))).inner.on_hover_text(*tip);
                }
                ui.vertical_centered(|ui| ui.label(theme::faint_label("Wait")))
                    .inner
                    .on_hover_text("Seconds it pauses at the point (read as seconds, not emulator-tested)");
                ui.label("");
                ui.end_row();
                for (k, pt) in p.points.iter_mut().enumerate() {
                    if point_badge(ui, k, k == pick).clicked() {
                        pick = k;
                    }
                    let mut touched = false;
                    for &(a, _, _) in axes {
                        let mut v = pt.pos[a];
                        let dv = match dim {
                            Dim::D3 => egui::DragValue::new(&mut v).speed(0.05).fixed_decimals(2),
                            Dim::D2 => egui::DragValue::new(&mut v).speed(0.2).fixed_decimals(0).range(-32768.0..=32767.0),
                        };
                        let r = ui.add_sized([field_w, row_h], dv);
                        touched |= r.gained_focus() || r.drag_started() || r.clicked();
                        if r.changed() && v.is_finite() {
                            pt.pos[a] = v;
                            changed = true;
                        }
                    }
                    let mut w = pt.wait;
                    let r = ui.add_sized([52.0, row_h], egui::DragValue::new(&mut w).speed(0.05).range(0.0..=600.0).max_decimals(2).suffix(" s"));
                    touched |= r.gained_focus() || r.drag_started() || r.clicked();
                    if r.changed() {
                        pt.wait = w;
                        changed = true;
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if small_icon_button(ui, Icon::ArrowUp, k > 0, "Move up (walked earlier)").clicked() {
                            swap = Some((k, k - 1));
                        }
                        if small_icon_button(ui, Icon::ArrowDown, k + 1 < n, "Move down (walked later)").clicked() {
                            swap = Some((k, k + 1));
                        }
                        if small_icon_button(ui, Icon::Plus, true, "Insert a point halfway to the next one").clicked() {
                            insert = Some(k);
                        }
                        if small_icon_button(ui, Icon::Delete, n > 1, if n > 1 { "Delete this point" } else { "A path needs one point; use Remove path" }).clicked() {
                            remove = Some(k);
                        }
                    });
                    if touched {
                        pick = k;
                    }
                    ui.end_row();
                }
            });

        // -- the picked point's other settings
        if let Some(pt) = p.points.get_mut(pick) {
            ui.add_space(4.0);
            egui::Frame::new().stroke(egui::Stroke::new(1.0, theme::BORDER)).corner_radius(4.0).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!("Point {}", pick + 1)).strong());
                    if let Some((c, _)) = pt.action {
                        ui.label(theme::faint_label(format!("\u{b7} {c} retail action{} kept", if c == 1 { "" } else { "s" })))
                            .on_hover_text("This point has an action list in the retail file; it is written back as it is");
                    }
                });
                ui.add_space(2.0);
                egui::Grid::new(("npc_path_point", id)).num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                    match dim {
                        Dim::D3 => {
                            ui.label(theme::dim_label("Facing"));
                            let mut deg = pt.facing.to_degrees();
                            if ui
                                .add(egui::DragValue::new(&mut deg).speed(1.0).max_decimals(0).suffix("\u{b0}"))
                                .on_hover_text("Direction it faces while it waits here (0\u{b0} = +Z). Only used when Wait is above 0")
                                .changed()
                            {
                                pt.facing = deg.to_radians();
                                changed = true;
                            }
                        }
                        Dim::D2 => {
                            ui.label(theme::dim_label("Facing"));
                            let cur = if pt.dir < 8 { DIRS[pt.dir as usize] } else { "walking direction" };
                            egui::ComboBox::from_id_salt(("npc_dir", id, pick)).width(130.0).selected_text(cur).show_ui(ui, |ui| {
                                if ui.selectable_label(pt.dir >= 8, "walking direction").clicked() && pt.dir != 0xFF {
                                    pt.dir = 0xFF;
                                    changed = true;
                                }
                                for (d, name) in DIRS.iter().enumerate() {
                                    if ui.selectable_label(pt.dir as usize == d, *name).clicked() && pt.dir as usize != d {
                                        pt.dir = d as u8;
                                        changed = true;
                                    }
                                }
                            })
                            .response
                            .on_hover_text("Direction it faces at this point (byte +0x16)");
                        }
                    }
                    ui.end_row();
                    ui.label(theme::dim_label("Motion"));
                    let mut m = pt.motion as i64;
                    if ui
                        .add(egui::DragValue::new(&mut m).range(0..=65535).custom_formatter(|v, _| if v as i64 == 0xFFFF { "none".into() } else { format!("{v}") }))
                        .on_hover_text("Motion played at the point (65535 = none; the values are not decoded yet)")
                        .changed()
                    {
                        pt.motion = m as u16;
                        changed = true;
                    }
                    ui.end_row();
                });
            });
        }
        if let Some((a, b)) = swap {
            p.points.swap(a, b);
            pick = b;
            changed = true;
        }
        if let Some(k) = insert {
            pick = k;
            let a = p.points[pick].pos;
            let b = p.points[(pick + 1) % n].pos;
            let mid = if n > 1 { [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0, (a[2] + b[2]) / 2.0] } else { a };
            let mid = if dim == Dim::D2 { [mid[0].round(), mid[1].round(), 0.0] } else { mid };
            p.points.insert(pick + 1, PathPoint::new(dim, mid));
            pick += 1;
            changed = true;
        }
        if let Some(k) = remove {
            p.points.remove(k);
            if pick >= k && pick > 0 {
                pick -= 1;
            }
            changed = true;
        }

        // -- whole-path actions
        ui.add_space(4.0);
        let mut clear = false;
        let mut reset = false;
        ui.horizontal(|ui| {
            if crate::ui::widgets::btn(ui, "+ Add point").on_hover_text("A new last point next to the current last one").clicked() {
                let last = p.points.last().map(|q| q.pos).unwrap_or(here);
                let off = match dim {
                    Dim::D3 => [1.0, 0.0, 0.0],
                    Dim::D2 => [2.0, 0.0, 0.0],
                };
                p.points.push(PathPoint::new(dim, [last[0] + off[0], last[1] + off[1], last[2] + off[2]]));
                pick = p.points.len() - 1;
                changed = true;
            }
            if dim == Dim::D3 && crate::ui::widgets::btn(ui, "Start at character").on_hover_text("Move point 1 to where the character stands").clicked() {
                if let Some(q) = p.points.first_mut() {
                    q.pos = here;
                    changed = true;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(egui::RichText::new("Remove path").color(theme::ERR)).on_hover_text("The character stands still (its path list is emptied on save)").clicked() {
                    clear = true;
                }
                if original.is_some_and(|o| o != &*p) && crate::ui::widgets::btn(ui, "Reset").on_hover_text("Back to the path in the retail file").clicked() {
                    reset = true;
                }
            });
        });
        select_point(&ctx, id, Some(pick));
        if reset {
            *path = original.cloned();
            changed = true;
        } else if clear {
            *path = None;
            changed = true;
        }
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_waits_and_loops() {
        let pts = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0]];
        // pause 1 s at the first point, 1 s walk out, 1 s walk back: cycle 3 s
        let s = walk_at(&pts, &[1.0, 0.0], 2.0, 0.5).unwrap();
        assert_eq!(s.at_point, Some(0));
        let s = walk_at(&pts, &[1.0, 0.0], 2.0, 1.5).unwrap();
        assert!((s.pos[0] - 1.0).abs() < 1e-4 && s.at_point.is_none() && s.dir[0] > 0.0);
        let s = walk_at(&pts, &[1.0, 0.0], 2.0, 2.5).unwrap();
        assert!((s.pos[0] - 1.0).abs() < 1e-4 && s.dir[0] < 0.0, "walks back");
        let s = walk_at(&pts, &[1.0, 0.0], 2.0, 3.25).unwrap();
        assert_eq!(s.at_point, Some(0), "next cycle");
    }

    #[test]
    fn facing_2d() {
        use dqxi_formats::npc_path::{Dim, PathPoint};
        let path = NpcPath { points: vec![PathPoint::new(Dim::D2, [0.0, 0.0, 0.0]), PathPoint::new(Dim::D2, [8.0, 0.0, 0.0])], header_tail: vec![] };
        let (_, f, walking) = walk_2d(&path, [0.0, 0.0], 0x400, 0.5).unwrap();
        assert!(walking);
        assert_eq!(f >> 8, 2, "walking right");
    }
}
