//! The 2D view's side dock: a Layers list like a drawing program (eye toggles, thumbnails, active layer), the
//! brush with its transforms (rotate / mirror / flip, with a preview), recent brushes, and the tileset: the map's
//! tile sheet as it is laid out, where dragging over tiles makes a block brush and the free slots take new tiles
//! (a picture file, or tiles copied from another map's sheet).

use crate::ui::window::AppWindow;
use std::collections::{HashSet, VecDeque};
use std::path::Path;

use eframe::egui;

use super::{push_tile, TileTool, Tool2D, View2D};
use crate::theme;
use crate::ui::icons::{self, Icon};
use crate::ui::panels::editor2d_map::{
    load_sheet_image, op_source_cell, op_swaps_axes, orient_name, paint_chip, paint_tile, tile_blank, tile_pixels, TileMap, EMPTY, OP_FLIP,
    OP_MIRROR, OP_ROTATE_LEFT, OP_ROTATE_RIGHT,
};

const IMPORT_KEY: &str = "editor2d_tile_import";
const RECENT_MAX: usize = 14;

/// A brush: width in cells, chips row by row, ground (16 px) or overlay (8 px) chips.
#[derive(Clone, PartialEq)]
pub(super) struct Brush {
    pub w: usize,
    pub chips: Vec<u16>,
    pub base: bool,
}

/// Which sheet slots are free (nothing uses them, nothing drawn), cached per sheet state.
pub(super) struct SheetCache {
    key: (String, String, bool, usize, usize, usize),
    pub free: Vec<bool>,
    pub cols: usize,
}

/// "Tiles from another map" window.
#[derive(Default)]
pub(super) struct OtherMap {
    filter: String,
    list: Vec<(String, String)>,
    bg: Option<String>,
    sheet: Option<(String, bool, egui::TextureHandle, egui::ColorImage)>,
    sel: Option<[usize; 4]>,
    anchor: Option<(usize, usize)>,
}

/// Grey checkerboard behind see-through tiles.
pub(super) fn checker(painter: &egui::Painter, rect: egui::Rect, square: f32) {
    painter.rect_filled(rect, 0.0, egui::Color32::from_gray(58));
    let (nx, ny) = ((rect.width() / square).ceil() as usize, (rect.height() / square).ceil() as usize);
    if nx * ny > 4096 {
        return;
    }
    for y in 0..ny {
        for x in 0..nx {
            if (x + y) % 2 == 0 {
                let r = egui::Rect::from_min_size(rect.min + egui::vec2(x as f32 * square, y as f32 * square), egui::vec2(square, square)).intersect(rect);
                painter.rect_filled(r, 0.0, egui::Color32::from_gray(82));
            }
        }
    }
}

fn section_title(ui: &mut egui::Ui, text: &str, right: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(text).size(11.0).strong().color(theme::TEXT_DIM));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
}

struct RowOut {
    eye: bool,
    solo: bool,
    row: bool,
}

/// One row of the Layers list: eye, optional thumbnail, name, detail, modified dot.
#[allow(clippy::too_many_arguments)]
fn layer_row(
    ui: &mut egui::Ui,
    height: f32,
    shown: bool,
    active: bool,
    thumb: Option<(&egui::TextureHandle, bool)>,
    swatch: Option<egui::Color32>,
    name: &str,
    detail: &str,
    dot: bool,
    tip: &str,
) -> RowOut {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::click());
    let painter = ui.painter_at(rect);
    let fill = if active {
        theme::BG_SELECT
    } else if resp.hovered() {
        theme::BG_HOVER
    } else {
        egui::Color32::TRANSPARENT
    };
    painter.rect_filled(rect, 3.0, fill);
    if active {
        painter.rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())), 1.0, theme::ACCENT);
    }
    let eye = egui::Rect::from_min_size(rect.min + egui::vec2(3.0, 0.0), egui::vec2(24.0, height));
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let eye_hot = pointer.is_some_and(|p| eye.contains(p));
    let ink = if !shown {
        theme::TEXT_FAINT
    } else if eye_hot {
        theme::TEXT
    } else {
        theme::TEXT_DIM
    };
    let ir = egui::Rect::from_center_size(eye.center(), egui::vec2(15.0, 15.0));
    icons::paint(&painter, ir, Icon::Eye, if shown { ink } else { ink.gamma_multiply(0.6) });
    if !shown {
        // hidden: the eye struck through
        painter.line_segment([ir.left_bottom() + egui::vec2(1.0, -1.0), ir.right_top() + egui::vec2(-1.0, 1.0)], egui::Stroke::new(3.0, theme::BG_PANEL));
        painter.line_segment([ir.left_bottom() + egui::vec2(2.0, -2.0), ir.right_top() + egui::vec2(-2.0, 2.0)], egui::Stroke::new(1.2, ink));
    }
    painter.line_segment([egui::pos2(eye.right() + 1.0, rect.top() + 4.0), egui::pos2(eye.right() + 1.0, rect.bottom() - 4.0)], egui::Stroke::new(1.0, theme::BORDER));
    let mut x = eye.right() + 7.0;
    if let Some((tex, see_through)) = thumb {
        let side = height - 6.0;
        let [tw, th] = tex.size();
        let k = side / tw.max(th) as f32;
        let tr = egui::Rect::from_center_size(egui::pos2(x + side / 2.0, rect.center().y), egui::vec2(tw as f32 * k, th as f32 * k));
        if see_through {
            checker(&painter, tr, 4.0);
        }
        let tint = if shown { egui::Color32::WHITE } else { egui::Color32::from_white_alpha(90) };
        painter.image(tex.id(), tr, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), tint);
        painter.rect_stroke(tr, 0.0, egui::Stroke::new(1.0, if active { theme::ACCENT } else { theme::BORDER_LIGHT }), egui::StrokeKind::Outside);
        x += side + 8.0;
    } else if let Some(c) = swatch {
        painter.rect_filled(egui::Rect::from_center_size(egui::pos2(x + 5.0, rect.center().y), egui::vec2(9.0, 9.0)), 2.0, c);
        x += 16.0;
    }
    let name_col = if !shown {
        theme::TEXT_FAINT
    } else if active {
        theme::TEXT
    } else {
        theme::TEXT_DIM
    };
    let right = rect.right() - 6.0;
    let detail_galley = painter.layout_no_wrap(detail.to_string(), egui::FontId::proportional(10.5), theme::TEXT_FAINT);
    let detail_w = detail_galley.size().x;
    painter.galley(egui::pos2(right - detail_w, rect.center().y - detail_galley.size().y / 2.0), detail_galley, theme::TEXT_FAINT);
    let name_galley = painter.layout(name.to_string(), egui::FontId::proportional(12.5), name_col, (right - detail_w - 8.0 - x).max(20.0));
    painter.galley(egui::pos2(x, rect.center().y - name_galley.size().y / 2.0), name_galley, name_col);
    if dot {
        painter.circle_filled(egui::pos2(right - detail_w - 6.0, rect.center().y), 3.0, theme::ACCENT);
    }
    let clicked = resp.clicked();
    let on_eye = clicked && resp.interact_pointer_pos().is_some_and(|p| eye.contains(p));
    let alt = ui.input(|i| i.modifiers.alt);
    resp.on_hover_text(tip);
    RowOut { eye: on_eye && !alt, solo: on_eye && alt, row: clicked && !on_eye }
}

/// Draws a brush (block of chips) fitted into a rect.
fn paint_brush(painter: &egui::Painter, map: &TileMap, brush: &Brush, rect: egui::Rect) {
    let w = brush.w.max(1);
    let h = (brush.chips.len() / w).max(1);
    let cell = (rect.width() / w as f32).min(rect.height() / h as f32);
    let size = egui::vec2(w as f32, h as f32) * cell;
    let area = egui::Rect::from_center_size(rect.center(), size);
    if !brush.base {
        checker(painter, area, (cell / 2.0).max(3.0));
    }
    for (k, chip) in brush.chips.iter().enumerate() {
        if *chip == EMPTY {
            continue;
        }
        let r = egui::Rect::from_min_size(area.min + egui::vec2((k % w) as f32 * cell, (k / w) as f32 * cell), egui::vec2(cell, cell));
        paint_chip(painter, map, *chip, brush.base, r, egui::Color32::WHITE);
    }
}

impl View2D {
    pub(super) fn brush(&self) -> Brush {
        Brush { w: self.stamp.0.max(1), chips: self.stamp.1.clone(), base: self.stamp_base }
    }

    /// Makes a block of chips the brush and remembers it among the recent brushes.
    pub(super) fn set_brush(&mut self, w: usize, chips: Vec<u16>, base: bool) {
        if chips.is_empty() {
            return;
        }
        self.stamp = (w.max(1), chips);
        self.stamp_base = base;
        let b = self.brush();
        if !b.chips.iter().all(|c| *c == EMPTY) {
            self.recent.retain(|r| *r != b);
            self.recent.push_front(b);
            self.recent.truncate(RECENT_MAX);
        }
        if matches!(self.tile_tool, TileTool::Pick | TileTool::Select) || (self.tile_tool == TileTool::Erase) {
            self.tile_tool = TileTool::Paint;
        }
    }

    /// Rotates, mirrors or flips the brush (the block's layout and every tile in it).
    pub(super) fn transform_brush(&mut self, op: u8) {
        let Some(map) = self.tiles.as_mut() else { return };
        let w = self.stamp.0.max(1);
        let h = self.stamp.1.len() / w;
        if h == 0 {
            return;
        }
        let (nw, nh) = if op_swaps_axes(op) { (h, w) } else { (w, h) };
        let mut out = Vec::with_capacity(nw * nh);
        for oy in 0..nh {
            for ox in 0..nw {
                let (ix, iy) = op_source_cell(op, w, h, ox, oy);
                let c = self.stamp.1[iy * w + ix];
                out.push(if c == EMPTY { EMPTY } else { map.chip_turned(c, op).unwrap_or(c) });
            }
        }
        self.sheet_sel = None;
        let base = self.stamp_base;
        // a turned brush replaces the one it came from in the recent list
        let before = self.brush();
        self.recent.retain(|r| *r != before);
        self.set_brush(nw, out, base);
    }

    /// The layer being painted, and whether it uses 16 px ground tiles.
    pub(super) fn active_layer(&self) -> Option<(usize, bool)> {
        let map = self.tiles.as_ref()?;
        let layer = self.layer.min(map.layers.len().checked_sub(1)?);
        Some((layer, map.layers[layer].base))
    }

    fn sheet_free(&mut self, base: bool) -> &SheetCache {
        let map = self.tiles.as_ref().expect("tile map");
        let key = (map.bg.clone(), map.time.clone(), base, map.chips.len(), map.custom.len(), self.sheet_gen);
        if self.sheet_cache.as_ref().is_none_or(|c| c.key != key) {
            let (cols, _) = map.sheet_tiles(base);
            self.sheet_cache = Some(SheetCache { key, free: map.free_mask(base), cols });
        }
        self.sheet_cache.as_ref().expect("sheet cache")
    }

    /// Puts tiles (row by row, `tw` wide; None = leave that brush cell empty) into the active sheet: a tile that is
    /// already in the sheet is reused, the others go into free slots. The block becomes the brush.
    fn add_tile_block(&mut self, ctx: &egui::Context, base: bool, tw: usize, tiles: Vec<Option<Vec<egui::Color32>>>) -> Result<String, String> {
        let Some(map) = self.tiles.as_mut() else { return Err("No tile map".into()) };
        let mut slots: Vec<Option<(u8, u8)>> = Vec::with_capacity(tiles.len());
        let mut fresh: Vec<usize> = Vec::new();
        for (k, t) in tiles.iter().enumerate() {
            match t {
                None => slots.push(None),
                Some(px) => match map.find_identical(base, px) {
                    Some(slot) => slots.push(Some(slot)),
                    None => {
                        slots.push(None);
                        fresh.push(k);
                    }
                },
            }
        }
        let reused = slots.iter().filter(|s| s.is_some()).count();
        if !fresh.is_empty() {
            let th = tiles.len() / tw.max(1);
            let whole = fresh.len() == tiles.len();
            let free = if whole { map.free_block(base, tw, th) } else { map.free_block(base, fresh.len(), 1) }
                .or_else(|| map.free_block(base, fresh.len(), 1));
            let Some(free) = free else {
                return Err(format!(
                    "Needs {} free slot(s); this {} sheet has {}. Remove tiles you made (right-click them) or reuse existing ones.",
                    fresh.len(),
                    if base { "ground" } else { "overlay" },
                    map.free_count(base)
                ));
            };
            for (k, (col, row)) in fresh.iter().zip(free) {
                if let Some(px) = &tiles[*k] {
                    map.put_slot(ctx, base, col, row, px);
                }
                slots[*k] = Some((col, row));
            }
        }
        let chips: Vec<u16> = slots.iter().map(|s| s.and_then(|(c, r)| map.chip_for(c, r, 0, base)).unwrap_or(EMPTY)).collect();
        let added = fresh.len();
        self.set_brush(tw, chips, base);
        self.sheet_sel = None;
        self.thumbs_dirty = true;
        self.edited = true;
        Ok(match (added, reused) {
            (0, r) => format!("All {r} tile(s) were already in this map's sheet: painting with them now."),
            (a, 0) => format!("Added {a} new tile(s) to the sheet: painting with them now. Save to mod writes them into the map's tile pictures."),
            (a, r) => format!("Added {a} new tile(s), reused {r} that the sheet already had: painting with them now."),
        })
    }

    /// Imports a picture: cut into tiles of the active layer's size.
    fn import_picture(&mut self, ctx: &egui::Context, path: &Path) -> Result<String, String> {
        let (_, base) = self.active_layer().ok_or("No tile layer")?;
        let s = if base { 16 } else { 8 };
        let img = crate::utils::decode_image(path, None)?;
        let [w, h] = img.size;
        let img = if w % s == 0 && h % s == 0 {
            img
        } else if w == h {
            // one picture that is not tile-sized: one tile (nearest neighbour keeps pixel art crisp)
            let mut out = egui::ColorImage::filled([s, s], egui::Color32::TRANSPARENT);
            for y in 0..s {
                for x in 0..s {
                    out.pixels[y * s + x] = img.pixels[(y * h / s) * w + x * w / s];
                }
            }
            out
        } else {
            // pad to whole tiles
            let (pw, ph) = (w.div_ceil(s) * s, h.div_ceil(s) * s);
            let mut out = egui::ColorImage::filled([pw, ph], egui::Color32::TRANSPARENT);
            for y in 0..h {
                out.pixels[y * pw..y * pw + w].copy_from_slice(&img.pixels[y * w..y * w + w]);
            }
            out
        };
        let (tw, th) = (img.size[0] / s, img.size[1] / s);
        if tw * th > 1024 {
            return Err(format!("The picture is {tw} x {th} tiles; cut it smaller (a sheet has room for a few hundred tiles at most)."));
        }
        let tiles: Vec<Option<Vec<egui::Color32>>> = (0..th)
            .flat_map(|r| (0..tw).map(move |c| (c, r)))
            .map(|(c, r)| {
                let px = tile_pixels(&img, s, c, r);
                (!px.iter().all(|p| p.a() == 0)).then_some(px)
            })
            .collect();
        if tiles.iter().all(Option::is_none) {
            return Err("The picture is fully transparent.".into());
        }
        self.add_tile_block(ctx, base, tw, tiles)
    }

    // ------------------------------------------------------------------------------------------- the dock
    pub(super) fn side_dock(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, root: &Path) {
        if let Some(path) = crate::ui::file_pick::take(IMPORT_KEY) {
            self.note = Some(match self.import_picture(ctx, Path::new(&path)) {
                Ok(m) => (false, m),
                Err(e) => (true, e),
            });
        }
        egui::ScrollArea::vertical().id_salt("editor2d_dock_scroll").auto_shrink([false, false]).show(ui, |ui| {
            self.layers_section(ui, ctx);
            if self.tool == Tool2D::Tiles && self.tiles.is_some() {
                ui.add_space(10.0);
                self.brush_section(ui);
                ui.add_space(10.0);
                self.tileset_section(ui, ctx);
            } else if self.tool == Tool2D::Collision {
                ui.add_space(8.0);
                ui.label(theme::faint_label("Painting the walk grid: red cells block the player. Choose Blocked or Walkable in the toolbar (B / E)."));
            } else if self.tiles.is_some() {
                ui.add_space(8.0);
                ui.label(theme::faint_label("Click a map layer to paint tiles on it."));
            }
        });
        self.other_map_window(ctx, root);
        self.tileset_popup_window(ctx);
    }

    fn layers_section(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut hide = false;
        section_title(ui, "LAYERS", |ui| {
            hide = crate::ui::dock::collapse_button(ui, crate::ui::dock::Side::Left, "Layers  (P)");
            ui.label(theme::faint_label("Alt+click an eye: only that one")).on_hover_text(
                "Eye: show or hide (the game always draws every layer; hiding is only for editing).\nClick a row: work on that layer.",
            );
        });
        if hide {
            self.dock_open = false;
        }
        ui.spacing_mut().item_spacing.y = 1.0;
        let counts = |k: &str| self.doc.as_ref().map(|d| d.objects.iter().filter(|o| o.kind == k && !o.deleted).count()).unwrap_or(0);
        let objects = [
            ("Characters", counts("actor"), egui::Color32::from_rgb(255, 140, 70), "People and party members"),
            ("Interactables", counts("gimmick"), egui::Color32::from_rgb(120, 160, 255), "Chests, pots, drawers, doors, signs, bookshelves, sparkly spots"),
            ("Triggers", counts("trigger"), egui::Color32::from_rgb(80, 200, 255), "Areas that start events when the player steps in"),
            ("Monster zones", counts("monster_zone"), egui::Color32::from_rgb(255, 90, 80), "Where random battles happen"),
            ("Points", counts("point"), egui::Color32::from_rgb(255, 210, 80), "Arrival points and other markers"),
            ("Light & effects", counts("effect"), egui::Color32::from_rgb(255, 236, 160), "Light rays, window glows, lamp flames (animated as in the game)"),
        ];
        ui.label(theme::faint_label("Objects"));
        let objects_active = self.tool == Tool2D::Objects;
        let mut all_objects_off = None;
        for (k, (name, n, col, tip)) in objects.iter().enumerate() {
            let shown = match k {
                0 => self.show_actors,
                1 => self.show_gimmicks,
                2 => self.show_triggers,
                3 => self.show_monsters,
                4 => self.show_points,
                _ => self.show_effects,
            };
            let out = layer_row(ui, 24.0, shown, objects_active, None, Some(*col), name, &n.to_string(), false, tip);
            if out.eye || out.solo {
                let set = |v: &mut View2D, k: usize, on: bool| match k {
                    0 => v.show_actors = on,
                    1 => v.show_gimmicks = on,
                    2 => v.show_triggers = on,
                    3 => v.show_monsters = on,
                    4 => v.show_points = on,
                    _ => v.show_effects = on,
                };
                if out.solo {
                    for j in 0..6 {
                        set(self, j, j == k);
                    }
                } else {
                    set(self, k, !shown);
                }
            }
            if out.row {
                self.tool = Tool2D::Objects;
                if !shown {
                    all_objects_off = Some(k);
                }
            }
        }
        if let Some(k) = all_objects_off {
            match k {
                0 => self.show_actors = true,
                1 => self.show_gimmicks = true,
                2 => self.show_triggers = true,
                3 => self.show_monsters = true,
                4 => self.show_points = true,
                _ => self.show_effects = true,
            }
        }
        if !self.grids.is_empty() {
            let shown = self.show_collision || self.tool == Tool2D::Collision;
            let changed = self.grids.iter().any(|g| g.change_count() > 0);
            let out = layer_row(
                ui,
                24.0,
                shown,
                self.tool == Tool2D::Collision,
                None,
                Some(egui::Color32::from_rgb(235, 60, 60)),
                "Walk grid",
                "",
                changed,
                "Where the player can walk (red = blocked). Click to paint it.",
            );
            if out.eye || out.solo {
                self.show_collision = !self.show_collision;
            }
            if out.row {
                self.tool = Tool2D::Collision;
            }
        }
        let Some(map) = self.tiles.as_mut() else { return };
        ui.add_space(4.0);
        ui.label(theme::faint_label("Map tiles (top layer first)"));
        if self.thumbs_dirty || self.thumbs.len() != map.layers.len() {
            self.thumbs_dirty = false;
            self.thumbs = (0..map.layers.len())
                .map(|li| ctx.load_texture(format!("map2d/{}/thumb{li}", map.bg), map.layer_thumb(li, 56), egui::TextureOptions::LINEAR))
                .collect();
        }
        let tiles_active = self.tool == Tool2D::Tiles;
        let mut redraw = false;
        let mut pick_layer = None;
        for li in (0..map.layers.len()).rev() {
            let shown = !map.hidden.get(li).copied().unwrap_or(false);
            let base = map.layers[li].base;
            let cells = map.layer_cells(li);
            let changes = map.layer_changes(li);
            let name = map.layer_name(li);
            let name = name.split(" (").next().unwrap_or(&name).to_string();
            let tip = format!(
                "{name}: {} tiles{}\n{cells} cells hold a tile{}\nClick to paint on this layer.",
                if base { "16 px ground" } else { "8 px overlay (see-through)" },
                if base { ", drawn first" } else { ", drawn over the layers below" },
                if changes > 0 { format!(", {changes} changed") } else { String::new() }
            );
            let detail = if base { "16 px" } else { "8 px" };
            let out = layer_row(ui, 38.0, shown, tiles_active && self.layer == li, self.thumbs.get(li).map(|t| (t, !base)), None, &name, detail, changes > 0, &tip);
            if out.eye {
                if let Some(h) = map.hidden.get_mut(li) {
                    *h = !*h;
                }
                redraw = true;
            }
            if out.solo {
                map.solo(li);
                redraw = true;
            }
            if out.row {
                pick_layer = Some(li);
            }
        }
        if redraw {
            map.redraw(ctx);
        }
        if let Some(li) = pick_layer {
            self.layer = li;
            self.tool = Tool2D::Tiles;
            self.sel = None;
        }
    }

    fn brush_section(&mut self, ui: &mut egui::Ui) {
        let Some((layer, base)) = self.active_layer() else { return };
        let brush = self.brush();
        let Some(map) = self.tiles.as_ref() else { return };
        section_title(ui, "BRUSH", |_| {});
        let mut op = None;
        let mut use_recent = None;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(70.0, 70.0), egui::Sense::hover());
            ui.painter().rect_filled(r, 4.0, egui::Color32::from_gray(22));
            if brush.chips.iter().all(|c| *c == EMPTY) {
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "empty", egui::FontId::proportional(11.0), theme::TEXT_FAINT);
            } else {
                paint_brush(ui.painter(), map, &brush, r.shrink(5.0));
            }
            ui.painter().rect_stroke(r, 4.0, egui::Stroke::new(1.0, theme::BORDER_LIGHT), egui::StrokeKind::Inside);
            ui.vertical(|ui| {
                let h = brush.chips.len() / brush.w.max(1);
                let what = if brush.chips.len() == 1 {
                    match map.chip_parts(brush.chips[0]) {
                        Some((_, _, o)) if brush.chips[0] != EMPTY => format!("1 tile \u{b7} {}", orient_name(o)),
                        _ => "nothing (erases)".to_string(),
                    }
                } else {
                    format!("{} \u{d7} {h} tiles", brush.w)
                };
                ui.label(egui::RichText::new(what).size(12.0).color(theme::TEXT));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let ok = !brush.chips.iter().all(|c| *c == EMPTY);
                    let sz = egui::vec2(28.0, 26.0);
                    for (o, icon, tip) in [
                        (OP_ROTATE_LEFT, Icon::RotateLeft, "Rotate left  (Shift+R)"),
                        (OP_ROTATE_RIGHT, Icon::RotateRight, "Rotate right  (R)"),
                        (OP_MIRROR, Icon::FlipH, "Mirror left \u{2194} right  (X)"),
                        (OP_FLIP, Icon::FlipV, "Flip upside down  (Y)"),
                    ] {
                        if icons::icon_button_sized(ui, icon, sz, false, ok, None, tip).clicked() {
                            op = Some(o);
                        }
                    }
                });
                if brush.base != base {
                    ui.label(egui::RichText::new(if base { "These are overlay tiles: pick a ground tile for this layer." } else { "These are ground tiles: pick an overlay tile for this layer." }).size(11.0).color(theme::WARN));
                }
            });
        });
        let recent: Vec<Brush> = self.recent.iter().filter(|r| r.base == base && **r != brush).cloned().collect();
        if !recent.is_empty() {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
                ui.label(theme::faint_label("Recent"));
                for (k, b) in recent.iter().enumerate() {
                    let (r, resp) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::click());
                    ui.painter().rect_filled(r, 3.0, egui::Color32::from_gray(if resp.hovered() { 60 } else { 24 }));
                    paint_brush(ui.painter(), map, b, r.shrink(3.0));
                    let h = b.chips.len() / b.w.max(1);
                    let resp = resp.on_hover_text(if b.chips.len() == 1 { "Paint with this tile again".to_string() } else { format!("Paint with this {} \u{d7} {h} block again", b.w) });
                    if resp.clicked() {
                        use_recent = Some(k);
                    }
                }
            });
        }
        let _ = layer;
        if let Some(o) = op {
            self.transform_brush(o);
        }
        if let Some(k) = use_recent {
            let b = recent[k].clone();
            self.sheet_sel = None;
            self.set_brush(b.w, b.chips, b.base);
        }
    }

    fn tileset_section(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some((_, base)) = self.active_layer() else { return };
        let s = if base { 16 } else { 8 };
        let (cols, rows) = self.tiles.as_ref().map(|m| m.sheet_tiles(base)).unwrap_or((0, 0));
        let mut open_other = false;
        section_title(ui, if base { "GROUND TILES" } else { "OVERLAY TILES" }, |ui| {
            if crate::ui::icons::icon_button_sized(
                ui,
                crate::ui::icons::Icon::External,
                egui::vec2(22.0, 20.0),
                self.tileset_window,
                true,
                None,
                "Open full 2D tile sheet in a large resizable window (for multi-tile block selection)",
            )
            .clicked()
            {
                self.tileset_window = !self.tileset_window;
            }
            ui.menu_button(egui::RichText::new("+ Add").size(12.0), |ui| {
                if crate::ui::widgets::btn(ui, "From a picture file (PNG)\u{2026}")
                    .on_hover_text(format!("A picture is cut into {s} x {s} px tiles and put into free slots. Bigger pictures become a block brush."))
                    .clicked()
                {
                    crate::ui::file_pick::open(ctx, IMPORT_KEY, "Tiles for the 2D map", crate::ui::file_pick::Pick::File("Pictures (*.png;*.bmp;*.gif)|*.png;*.bmp;*.gif"));
                    ui.close();
                }
                if crate::ui::widgets::btn(ui, "From another map\u{2026}").on_hover_text("Copy tiles of any other 2D map into this map's sheet").clicked() {
                    open_other = true;
                    ui.close();
                }
            })
            .response
            .on_hover_text("Add your own tiles, or reuse tiles of another map");
        });
        if open_other {
            self.other = Some(OtherMap::default());
        }
        if cols == 0 {
            ui.label(theme::faint_label("This map has no tile sheet for this layer."));
            return;
        }
        let (free, sheet_cols) = {
            let c = self.sheet_free(base);
            (c.free.clone(), c.cols)
        };
        let n_free = free.iter().filter(|f| **f).count();
        let n_custom = self.tiles.as_ref().map(|m| m.custom.iter().filter(|t| t.base == base).count()).unwrap_or(0);
        // Wrapped vertical-only gallery of all used tiles at a comfortable size (no horizontal scroll!).
        // For multi-tile 2D block selection on the full sheet layout, use the "⤢ Sheet" button above.
        let used: Vec<(usize, usize)> = (0..rows)
            .flat_map(|r| (0..cols).map(move |c| (c, r)))
            .filter(|&(c, r)| !free.get(r * sheet_cols + c).copied().unwrap_or(false))
            .collect();
        ui.label(theme::faint_label("Click a tile to paint. Use \u{2922} Sheet to drag-select multi-tile blocks."));
        let avail = (ui.available_width() - 10.0).max(120.0);
        let target = if base { 32.0 } else { 28.0 };
        let vis_cols = (avail / target).floor().max(4.0) as usize;
        let cell = (avail / vis_cols as f32).floor().clamp(24.0, 48.0);
        let vis_rows = used.len().div_ceil(vis_cols).max(1);
        let grid_size = egui::vec2(vis_cols as f32 * cell, vis_rows as f32 * cell);
        let mut pick: Option<[usize; 4]> = None;
        let mut remove: Option<(u8, u8)> = None;
        egui::ScrollArea::vertical().id_salt(("tileset_wrap", base)).max_height(ui.available_height().max(300.0)).auto_shrink([false, true]).show(ui, |ui| {
            let (rect, resp) = ui.allocate_exact_size(grid_size, egui::Sense::click());
            let Some(map) = self.tiles.as_ref() else { return };
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, egui::Color32::from_gray(16));
            let idx_at = |p: egui::Pos2| -> Option<usize> {
                let v = (p - rect.min) / cell;
                if v.x < 0.0 || v.y < 0.0 {
                    return None;
                }
                let (vc, vr) = (v.x as usize, v.y as usize);
                if vc >= vis_cols {
                    return None;
                }
                let idx = vr * vis_cols + vc;
                (idx < used.len()).then_some(idx)
            };
            let clip = ui.clip_rect();
            let hover_idx = resp.hover_pos().and_then(idx_at);
            let hover = hover_idx.map(|i| used[i]);
            let sel_rect = self.sheet_sel.filter(|(b, _)| *b == base).map(|(_, s)| s);
            for (i, &(c, r)) in used.iter().enumerate() {
                let (vc, vr) = (i % vis_cols, i / vis_cols);
                let cr = egui::Rect::from_min_size(rect.min + egui::vec2(vc as f32 * cell, vr as f32 * cell), egui::vec2(cell, cell));
                if !clip.intersects(cr) {
                    continue;
                }
                let tr = cr.shrink(0.5);
                if !base {
                    checker(&painter, tr, (cell / 4.0).max(3.0));
                }
                paint_tile(&painter, map, c as u8, r as u8, 0, base, tr, egui::Color32::WHITE);
                if map.custom.iter().any(|t| t.base == base && t.col as usize == c && t.row as usize == r) {
                    painter.circle_filled(cr.right_top() + egui::vec2(-4.0, 4.0), 2.5, theme::ACCENT);
                }
                if let Some([sx, sy, sw, sh]) = sel_rect
                    && c >= sx && c < sx + sw && r >= sy && r < sy + sh
                {
                    painter.rect_stroke(cr, 1.0, egui::Stroke::new(2.0, theme::ACCENT), egui::StrokeKind::Inside);
                }
                if hover_idx == Some(i) {
                    painter.rect_stroke(cr, 1.0, egui::Stroke::new(1.5, egui::Color32::WHITE), egui::StrokeKind::Inside);
                }
            }
            if resp.clicked()
                && let Some((c, r)) = resp.interact_pointer_pos().and_then(idx_at).map(|i| used[i])
            {
                pick = Some([c, r, 1, 1]);
            }
            let custom_at = |c: usize, r: usize| map.custom.iter().any(|t| t.base == base && t.col as usize == c && t.row as usize == r);
            let resp = match hover {
                Some((c, r)) if custom_at(c, r) => resp.on_hover_text(format!("Custom tile ({c}, {r}). Right-click to remove.")),
                Some((c, r)) => resp.on_hover_text(format!("Tile ({c}, {r}) \u{b7} Click to paint with this tile")),
                None => resp,
            };
            if resp.secondary_clicked() {
                self.ctx_slot = hover;
            }
            resp.context_menu(|ui| {
                let Some((c, r)) = self.ctx_slot else {
                    ui.close();
                    return;
                };
                if custom_at(c, r) {
                    if crate::ui::widgets::btn_danger(ui, "Remove this tile").clicked() {
                        remove = Some((c as u8, r as u8));
                        ui.close();
                    }
                } else {
                    ui.label(theme::faint_label("A tile of the game (cannot be removed)"));
                }
            });
        });
        if let Some((c, r)) = remove {
            let ok = self.tiles.as_mut().is_some_and(|m| m.remove_slot(ctx, base, c, r));
            self.note = Some(if ok {
                if self.stamp.1.iter().any(|ch| self.tiles.as_ref().and_then(|m| m.chip_parts(*ch)).is_some_and(|(cc, rr, _)| cc == c && rr == r)) {
                    self.stamp = (1, vec![self.tiles.as_ref().map(|m| m.blank(self.layer)).unwrap_or(0)]);
                }
                self.recent.retain(|b| !b.chips.iter().any(|ch| self.tiles.as_ref().and_then(|m| m.chip_parts(*ch)).is_some_and(|(cc, rr, _)| cc == c && rr == r)));
                self.thumbs_dirty = true;
                self.edited = true;
                (false, "Tile removed from the sheet.".into())
            } else {
                (true, "This tile is painted on the map: erase it there first.".into())
            });
        }
        if let Some([x, y, w, h]) = pick {
            let all_free = (0..h).all(|dy| (0..w).all(|dx| free.get((y + dy) * sheet_cols + x + dx).copied().unwrap_or(false)));
            if !all_free {
                let chips: Vec<u16> = (0..h)
                    .flat_map(|dy| (0..w).map(move |dx| (x + dx, y + dy)))
                    .map(|(c, r)| {
                        if free.get(r * sheet_cols + c).copied().unwrap_or(false) {
                            EMPTY
                        } else {
                            self.tiles.as_mut().and_then(|m| m.chip_for(c as u8, r as u8, 0, base)).unwrap_or(EMPTY)
                        }
                    })
                    .collect();
                self.set_brush(w, chips, base);
                self.sheet_sel = Some((base, [x, y, w, h]));
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(theme::faint_label(format!("{n_free} empty slot(s) for new tiles")))
                .on_hover_text("The tile picture of this map has room left over. Tiles you add go there; Save to mod writes them into the game's file.");
            if n_custom > 0 {
                ui.label(egui::RichText::new(format!("\u{25cf} {n_custom} added")).size(11.0).color(theme::ACCENT));
            }
        });
        if let Some((err, text)) = &self.note {
            ui.label(egui::RichText::new(text).size(11.5).color(if *err { theme::ERR } else { theme::OK }));
        }
    }

    /// Popped-out resizable full-sheet window so users can view the entire 2D tile sheet at a large size
    /// and drag-select multi-tile blocks cleanly without fighting a narrow dock.
    fn tileset_popup_window(&mut self, ctx: &egui::Context) {
        if !self.tileset_window || self.tool != Tool2D::Tiles {
            return;
        }
        let Some((_, base)) = self.active_layer() else { return };
        let (cols, rows) = self.tiles.as_ref().map(|m| m.sheet_tiles(base)).unwrap_or((0, 0));
        if cols == 0 {
            return;
        }
        let (free, sheet_cols) = {
            let c = self.sheet_free(base);
            (c.free.clone(), c.cols)
        };
        let mut open = self.tileset_window;
        let mut pick: Option<[usize; 4]> = None;
        let (title, sub) = if base { ("Ground tile sheet", "16 px tiles") } else { ("Overlay tile sheet", "8 px tiles") };
        AppWindow::floating(("editor2d_tileset", base), title)
            .subtitle(sub)
            .size(860.0, 580.0)
            .min_size(360.0, 260.0)
            .show(ctx, &mut open, |ui| {
                ui.horizontal(|ui| {
                    ui.label(theme::faint_label("Click a tile or drag across tiles to pick a multi-tile block."));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add(egui::Slider::new(&mut self.tileset_zoom, 16.0..=48.0).fixed_decimals(0).suffix(" px").text("Tile size"));
                    });
                });
                ui.separator();
                let cell = self.tileset_zoom.clamp(16.0, 48.0);
                let grid_size = egui::vec2(cols as f32 * cell, rows as f32 * cell);
                egui::ScrollArea::both().id_salt(("tileset_popup", base)).auto_shrink([false, false]).show(ui, |ui| {
                    let (rect, resp) = ui.allocate_exact_size(grid_size, egui::Sense::click_and_drag());
                    let Some(map) = self.tiles.as_ref() else { return };
                    let painter = ui.painter_at(rect);
                    painter.rect_filled(rect, 0.0, egui::Color32::from_gray(16));
                    let slot_at = |p: egui::Pos2| -> Option<(usize, usize)> {
                        let v = (p - rect.min) / cell;
                        (v.x >= 0.0 && v.y >= 0.0 && (v.x as usize) < cols && (v.y as usize) < rows).then(|| (v.x as usize, v.y as usize))
                    };
                    let clip = ui.clip_rect();
                    let hover = resp.hover_pos().and_then(slot_at);
                    for r in 0..rows {
                        for c in 0..cols {
                            let cr = egui::Rect::from_min_size(rect.min + egui::vec2(c as f32 * cell, r as f32 * cell), egui::vec2(cell, cell));
                            if !clip.intersects(cr) {
                                continue;
                            }
                            if free.get(r * sheet_cols + c).copied().unwrap_or(false) {
                                painter.rect_stroke(cr.shrink(2.0), 0.0, egui::Stroke::new(1.0, egui::Color32::from_white_alpha(20)), egui::StrokeKind::Inside);
                                continue;
                            }
                            let tr = cr.shrink(0.5);
                            if !base {
                                checker(&painter, tr, (cell / 4.0).max(3.0));
                            }
                            paint_tile(&painter, map, c as u8, r as u8, 0, base, tr, egui::Color32::WHITE);
                        }
                    }
                    if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.drag_started() || resp.clicked()) {
                        self.sheet_anchor = slot_at(p);
                    }
                    let current = match (self.sheet_anchor, resp.interact_pointer_pos().and_then(slot_at).or(hover)) {
                        (Some((ax, ay)), Some((cx, cy))) if resp.dragged() || resp.drag_stopped() || resp.clicked() => {
                            Some([ax.min(cx), ay.min(cy), ax.abs_diff(cx) + 1, ay.abs_diff(cy) + 1])
                        }
                        _ => None,
                    };
                    if resp.drag_stopped() || resp.clicked() {
                        pick = current;
                        self.sheet_anchor = None;
                    }
                    let shown_sel = if resp.dragged() { current.map(|s| (base, s)) } else { self.sheet_sel.filter(|(b, _)| *b == base) };
                    if let Some((_, [x, y, w, h])) = shown_sel {
                        let r = egui::Rect::from_min_size(rect.min + egui::vec2(x as f32 * cell, y as f32 * cell), egui::vec2(w as f32, h as f32) * cell);
                        painter.rect_stroke(r, 1.0, egui::Stroke::new(2.0, theme::ACCENT), egui::StrokeKind::Inside);
                    }
                    if let Some((c, r)) = hover {
                        let cr = egui::Rect::from_min_size(rect.min + egui::vec2(c as f32 * cell, r as f32 * cell), egui::vec2(cell, cell));
                        painter.rect_stroke(cr, 1.0, egui::Stroke::new(1.5, egui::Color32::WHITE), egui::StrokeKind::Inside);
                    }
                });
            });
        self.tileset_window = open;
        if let Some([x, y, w, h]) = pick {
            let all_free = (0..h).all(|dy| (0..w).all(|dx| free.get((y + dy) * sheet_cols + x + dx).copied().unwrap_or(false)));
            if !all_free {
                let chips: Vec<u16> = (0..h)
                    .flat_map(|dy| (0..w).map(move |dx| (x + dx, y + dy)))
                    .map(|(c, r)| {
                        if free.get(r * sheet_cols + c).copied().unwrap_or(false) {
                            EMPTY
                        } else {
                            self.tiles.as_mut().and_then(|m| m.chip_for(c as u8, r as u8, 0, base)).unwrap_or(EMPTY)
                        }
                    })
                    .collect();
                self.set_brush(w, chips, base);
                self.sheet_sel = Some((base, [x, y, w, h]));
            }
        }
    }

    // -------------------------------------------------------------------------------- tiles of another map
    fn other_map_window(&mut self, ctx: &egui::Context, root: &Path) {
        let Some(mut other) = self.other.take() else { return };
        let Some((_, base)) = self.active_layer() else { return };
        let here = self.tiles.as_ref().map(|m| m.bg.clone()).unwrap_or_default();
        let time = self.time.clone();
        if other.list.is_empty() {
            let mut list: Vec<(String, String)> = std::fs::read_dir(root.join("game_assets/maps2d"))
                .map(|rd| {
                    rd.flatten()
                        .filter(|e| e.path().join("rgb_daytime.png").is_file())
                        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
                        .filter(|n| *n != here)
                        .map(|n| (crate::ui::panels::level_kind::readable_level(&n, false), n))
                        .collect()
                })
                .unwrap_or_default();
            list.sort();
            // two maps with the same readable name: the second part tells them apart
            let names: Vec<String> = list.iter().map(|(n, _)| n.clone()).collect();
            for (n, code) in list.iter_mut() {
                if names.iter().filter(|x| *x == n).count() > 1 {
                    n.push_str(&format!("  ({code})"));
                }
            }
            other.list = list;
        }
        let mut open = true;
        let mut take: Option<Vec<Option<Vec<egui::Color32>>>> = None;
        let mut take_w = 0;
        AppWindow::floating("editor2d_other_map_tiles", "Tiles from another map")
            .subtitle(if base { "ground" } else { "overlay" })
            .size(740.0, 580.0)
            .min_size(420.0, 300.0)
            .show(ctx, &mut open, |ui| {
            ui.label(theme::faint_label(format!(
                "Pick a map, then click or drag over its {} tiles. They are copied into this map's free slots (tiles this map already has are reused).",
                if base { "ground" } else { "overlay" }
            )));
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(210.0);
                    ui.add(egui::TextEdit::singleline(&mut other.filter).hint_text("Search maps").desired_width(200.0));
                    let f = other.filter.to_lowercase();
                    egui::ScrollArea::vertical().id_salt("other_maps").max_height(460.0).show(ui, |ui| {
                        for (name, code) in other.list.iter().filter(|(n, c)| f.is_empty() || n.to_lowercase().contains(&f) || c.contains(&f)) {
                            let on = other.bg.as_deref() == Some(code.as_str());
                            if ui.selectable_label(on, name).on_hover_text(code).clicked() {
                                other.bg = Some(code.clone());
                                other.sel = None;
                            }
                        }
                    });
                });
                ui.separator();
                ui.vertical(|ui| {
                    let Some(bg) = other.bg.clone() else {
                        ui.label(theme::faint_label("\u{2190} choose a map"));
                        return;
                    };
                    if other.sheet.as_ref().is_none_or(|(b, k, _, _)| *b != bg || *k != base) {
                        other.sheet = load_sheet_image(root, &bg, base, &time).map(|img| {
                            let tex = ctx.load_texture(format!("map2d/other/{bg}/{base}"), img.clone(), egui::TextureOptions::NEAREST);
                            (bg.clone(), base, tex, img)
                        });
                    }
                    let Some((_, _, tex, img)) = other.sheet.as_ref() else {
                        ui.label(theme::faint_label("This map has no sheet of this kind."));
                        return;
                    };
                    let s = if base { 16 } else { 8 };
                    let (cols, rows) = (img.size[0] / s, img.size[1] / s);
                    let cell = (ui.available_width() / cols as f32).floor().clamp(if base { 24.0 } else { 18.0 }, 40.0);
                    egui::ScrollArea::both().id_salt("other_sheet").max_height(440.0).show(ui, |ui| {
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(cols as f32 * cell, rows as f32 * cell), egui::Sense::click_and_drag());
                        let painter = ui.painter_at(rect);
                        if !base {
                            checker(&painter, rect, cell / 4.0);
                        } else {
                            painter.rect_filled(rect, 0.0, egui::Color32::from_gray(16));
                        }
                        painter.image(tex.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                        let slot_at = |p: egui::Pos2| -> Option<(usize, usize)> {
                            let v = (p - rect.min) / cell;
                            (v.x >= 0.0 && v.y >= 0.0 && (v.x as usize) < cols && (v.y as usize) < rows).then(|| (v.x as usize, v.y as usize))
                        };
                        if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.drag_started() || resp.clicked()) {
                            other.anchor = slot_at(p);
                        }
                        if let (Some((ax, ay)), Some((cx, cy))) = (other.anchor, resp.interact_pointer_pos().and_then(slot_at))
                            && (resp.dragged() || resp.clicked() || resp.drag_stopped())
                        {
                            other.sel = Some([ax.min(cx), ay.min(cy), ax.abs_diff(cx) + 1, ay.abs_diff(cy) + 1]);
                        }
                        if let Some([x, y, w, h]) = other.sel {
                            let r = egui::Rect::from_min_size(rect.min + egui::vec2(x as f32, y as f32) * cell, egui::vec2(w as f32, h as f32) * cell);
                            painter.rect_stroke(r, 1.0, egui::Stroke::new(2.0, theme::ACCENT), egui::StrokeKind::Inside);
                        }
                        if let Some((c, r)) = resp.hover_pos().and_then(slot_at) {
                            let cr = egui::Rect::from_min_size(rect.min + egui::vec2(c as f32, r as f32) * cell, egui::vec2(cell, cell));
                            painter.rect_stroke(cr, 1.0, egui::Stroke::new(1.0, egui::Color32::WHITE), egui::StrokeKind::Inside);
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let n = other.sel.map(|[_, _, w, h]| w * h).unwrap_or(0);
                        let label = if n == 1 { "Use this tile".to_string() } else { format!("Use these {n} tiles") };
                        if ui.add_enabled(n > 0, egui::Button::new(label)).clicked()
                            && let Some([x, y, w, h]) = other.sel
                        {
                            take_w = w;
                            take = Some(
                                (0..h)
                                    .flat_map(|dy| (0..w).map(move |dx| (x + dx, y + dy)))
                                    .map(|(c, r)| {
                                        let px = tile_pixels(img, s, c, r);
                                        (!tile_blank(&px)).then_some(px)
                                    })
                                    .collect(),
                            );
                        }
                        let place = crate::ui::panels::level_kind::readable_level(&bg, false);
                        ui.label(theme::faint_label(format!("{} of {place}", if base { "ground tiles" } else { "overlay tiles" }))).on_hover_text(bg.as_str());
                    });
                });
            });
        });
        if let Some(tiles) = take {
            self.note = Some(match self.add_tile_block(ctx, base, take_w, tiles) {
                Ok(m) => (false, m),
                Err(e) => (true, e),
            });
            open = false;
        }
        if open {
            self.other = Some(other);
        }
    }
}

// ------------------------------------------------------------------------------------------ painting helpers
/// Chip of a repeating brush pattern at offset (dx, dy) from its anchor.
pub(super) fn pattern_chip(w: usize, chips: &[u16], dx: i64, dy: i64) -> u16 {
    let w = w.max(1);
    let h = (chips.len() / w).max(1);
    chips[(dy.rem_euclid(h as i64) as usize) * w + dx.rem_euclid(w as i64) as usize]
}

/// Stamps the brush with its top-left at (cx, cy). Empty cells of a block brush leave the map as it is.
pub(super) fn stamp_at(map: &mut TileMap, layer: usize, cx: usize, cy: usize, w: usize, chips: &[u16], out: &mut Vec<(usize, u16, u16)>) {
    let w = w.max(1);
    let single = chips.len() == 1;
    for (k, chip) in chips.iter().enumerate() {
        if *chip == EMPTY && !single {
            continue;
        }
        if let Some(c) = map.set(layer, cx + k % w, cy + k / w, *chip) {
            push_tile(out, c);
        }
    }
}

/// Fills a rectangle of cells with the brush repeated from its top-left corner.
pub(super) fn fill_rect(map: &mut TileMap, layer: usize, a: (usize, usize), b: (usize, usize), w: usize, chips: &[u16], out: &mut Vec<(usize, u16, u16)>) {
    let (x0, x1, y0, y1) = (a.0.min(b.0), a.0.max(b.0), a.1.min(b.1), a.1.max(b.1));
    let single = chips.len() == 1;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let chip = pattern_chip(w, chips, (x - x0) as i64, (y - y0) as i64);
            if chip == EMPTY && !single {
                continue;
            }
            if let Some(c) = map.set(layer, x, y, chip) {
                push_tile(out, c);
            }
        }
    }
}

/// Flood fill: every cell connected to (cx, cy) that holds the same tile gets the brush (repeated from the
/// clicked cell). Returns the number of cells changed.
pub(super) fn flood_fill(map: &mut TileMap, layer: usize, cx: usize, cy: usize, w: usize, chips: &[u16], out: &mut Vec<(usize, u16, u16)>) -> usize {
    let g = map.geom(layer);
    let target = map.get(layer, cx, cy);
    if chips.len() == 1 && chips[0] == target {
        return 0;
    }
    let mut seen: HashSet<(usize, usize)> = HashSet::new();
    let mut queue = VecDeque::from([(cx, cy)]);
    let mut cells = Vec::new();
    while let Some((x, y)) = queue.pop_front() {
        if x >= g.cols || y >= g.rows || !seen.insert((x, y)) || map.get(layer, x, y) != target {
            continue;
        }
        cells.push((x, y));
        if x > 0 {
            queue.push_back((x - 1, y));
        }
        if y > 0 {
            queue.push_back((x, y - 1));
        }
        queue.push_back((x + 1, y));
        queue.push_back((x, y + 1));
    }
    let n = cells.len();
    for (x, y) in cells {
        let chip = pattern_chip(w, chips, x as i64 - cx as i64, y as i64 - cy as i64);
        if chip == EMPTY && chips.len() > 1 {
            continue;
        }
        if let Some(c) = map.set(layer, x, y, chip) {
            push_tile(out, c);
        }
    }
    n
}

/// Cells on the straight line from a to b (Bresenham).
pub(super) fn line_cells(a: (usize, usize), b: (usize, usize)) -> Vec<(usize, usize)> {
    let (mut x0, mut y0, x1, y1) = (a.0 as i64, a.1 as i64, b.0 as i64, b.1 as i64);
    let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
    let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
    let mut err = dx + dy;
    let mut out = Vec::new();
    loop {
        out.push((x0 as usize, y0 as usize));
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
    out
}
