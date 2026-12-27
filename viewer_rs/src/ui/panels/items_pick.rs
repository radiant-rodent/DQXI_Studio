//! The picture picker of the Items editor: a searchable grid of models or 2D sprites. The caller builds the
//! list once (`Picker::fill`), and only the rows on screen are drawn and loaded.

use eframe::egui;

use crate::app::ViewerApp;
use crate::theme;
use crate::ui::window::AppWindow;

pub struct Tile {
    /// table row and letter
    pub value: (u16, u8),
    /// file name without its extension
    pub file: String,
    pub name: String,
}

#[derive(Default)]
pub struct Picker {
    pub search: String,
    pub all: bool,
    tiles: Vec<Tile>,
    /// what the list was built for
    built: Option<String>,
    shown: Vec<usize>,
    shown_for: Option<String>,
}

/// A picture: texture, the part of it to show, and that part's width divided by its height.
pub type Picture = (egui::TextureHandle, egui::Rect, f32);

pub struct Window<'a> {
    pub title: &'a str,
    pub subtitle: &'a str,
    pub current: Option<(u16, u8)>,
    /// a checkbox for a longer list: label and tooltip
    pub more: Option<(&'a str, &'a str)>,
}

pub const FULL: egui::Rect = egui::Rect { min: egui::Pos2::ZERO, max: egui::pos2(1.0, 1.0) };
const TILE: egui::Vec2 = egui::vec2(124.0, 150.0);
const GAP: f32 = 8.0;

impl Picker {
    pub fn open(&mut self) {
        self.search.clear();
        self.built = None;
    }

    /// Builds the list when `key` (what it depends on) changed.
    pub fn fill(&mut self, key: String, build: impl FnOnce() -> Vec<Tile>) {
        if self.built.as_ref() != Some(&key) {
            self.tiles = build();
            self.built = Some(key);
            self.shown_for = None;
        }
    }

    /// Shows the window; `open` turns false when it is closed or something was picked.
    pub fn show(
        &mut self,
        app: &mut ViewerApp,
        ctx: &egui::Context,
        w: &Window,
        open: &mut bool,
        picture: &mut dyn FnMut(&mut ViewerApp, &mut egui::Ui, &str) -> Option<Vec<Picture>>,
    ) -> Option<(u16, u8)> {
        let mut picked = None;
        AppWindow::modal("items_model_pick", w.title).subtitle(w.subtitle).width(720.0).show(ctx, open, |ui| {
            super::editor::poll_model_thumbs(app, ui);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search\u{2026}").desired_width(260.0));
                if let Some((label, tip)) = w.more {
                    ui.checkbox(&mut self.all, label).on_hover_text(tip);
                }
                ui.label(theme::faint_label(format!("{} shown", self.shown.len())));
            });
            ui.add_space(6.0);
            let q = self.search.trim().to_lowercase();
            if self.shown_for.as_ref() != Some(&q) {
                let hit = |t: &Tile| q.is_empty() || t.name.to_lowercase().contains(&q) || t.file.contains(&q);
                self.shown = (0..self.tiles.len()).filter(|&i| hit(&self.tiles[i])).collect();
                self.shown_for = Some(q);
            }
            let cols = (((ui.available_width() - 14.0 + GAP) / (TILE.x + GAP)) as usize).max(1);
            ui.spacing_mut().item_spacing = egui::vec2(GAP, GAP);
            egui::ScrollArea::vertical().max_height(480.0).min_scrolled_height(480.0).auto_shrink([false, true]).show_rows(ui, TILE.y, self.shown.len().div_ceil(cols), |ui, rows| {
                for r in rows {
                    ui.horizontal(|ui| {
                        for &i in self.shown.iter().skip(r * cols).take(cols) {
                            let t = &self.tiles[i];
                            let pic = picture(app, ui, &t.file);
                            if tile(ui, t, w.current == Some(t.value), pic).clicked() {
                                picked = Some(t.value);
                            }
                        }
                    });
                }
            });
        });
        if picked.is_some() {
            *open = false;
        }
        picked
    }
}

fn tile(ui: &mut egui::Ui, t: &Tile, current: bool, pics: Option<Vec<Picture>>) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(TILE, egui::Sense::click());
    let fill = if current {
        egui::Color32::from_rgba_unmultiplied(0xe8, 0xb8, 0x4b, 30)
    } else if resp.hovered() {
        theme::BG_RAISED
    } else {
        theme::BG_PANEL
    };
    let stroke = if current { egui::Stroke::new(1.5, theme::ACCENT) } else { egui::Stroke::new(1.0, theme::BORDER) };
    ui.painter().rect(rect, 6.0, fill, stroke, egui::StrokeKind::Inside);
    let img = egui::Rect::from_min_size(rect.min + egui::vec2(6.0, 6.0), egui::vec2(112.0, 112.0));
    match &pics {
        Some(all) => {
            // front and back next to each other
            let w = img.width() / all.len().max(1) as f32;
            for (i, pic) in all.iter().enumerate() {
                draw(ui, egui::Rect::from_min_size(img.min + egui::vec2(w * i as f32, 0.0), egui::vec2(w, img.height())), Some(pic));
            }
        }
        None => draw(ui, img, None),
    }
    ui.painter().text(egui::pos2(rect.center().x, rect.bottom() - 18.0), egui::Align2::CENTER_CENTER, super::items::clip_text(&t.name, 18), egui::FontId::proportional(11.5), theme::TEXT);
    resp.on_hover_text(format!("{}\nFile {}", t.name, t.file))
}

/// A picture as large as it fits into `area`, or a placeholder.
pub fn draw(ui: &egui::Ui, area: egui::Rect, pic: Option<&Picture>) {
    let Some((tex, uv, aspect)) = pic else {
        ui.painter().rect_filled(area, 4.0, theme::BG);
        ui.painter().text(area.center(), egui::Align2::CENTER_CENTER, "\u{2026}", egui::FontId::proportional(14.0), theme::TEXT_FAINT);
        return;
    };
    let size = if *aspect >= area.aspect_ratio() { egui::vec2(area.width(), area.width() / aspect) } else { egui::vec2(area.height() * aspect, area.height()) };
    ui.painter().image(tex.id(), egui::Rect::from_center_size(area.center(), size), *uv, egui::Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_built_once() {
        let (mut p, mut n) = (Picker::default(), 0);
        for key in ["a", "a", "b"] {
            p.fill(key.into(), || {
                n += 1;
                vec![Tile { value: (1, 0), file: "w0100a".into(), name: "Sword".into() }]
            });
        }
        assert_eq!((n, p.tiles.len()), (2, 1));
    }
}
