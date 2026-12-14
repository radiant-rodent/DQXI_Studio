//! Shared visual chrome primitives for asset browser panels (Textures,
//! Models, Audio, Layouts), matching the Level Editor / Layouts studio style.

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

use crate::theme;

/// Raised top toolbar frame (`BG_RAISED` with 1px bottom/outer border).
pub fn toolbar_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .inner_margin(egui::Margin::symmetric(8, 4))
}

/// Dark secondary info/header strip frame below a panel toolbar.
pub fn header_strip_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::from_rgb(20, 22, 28))
        .stroke(Stroke::new(1.0, theme::BORDER))
        .inner_margin(egui::Margin::symmetric(10, 5))
}

/// Bordered `BG_RAISED` card for category filter chip grids and info callouts.
pub fn category_card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::same(6))
}

/// Recessed subtle hint strip pinned along the bottom of a central workspace.
pub fn bottom_hint_bar(ui: &mut egui::Ui, text: &str) {
    let (_, bar_rect) = ui.allocate_space(Vec2::new(ui.available_width(), 22.0));
    let p = ui.painter();
    p.rect_filled(bar_rect, 0.0, Color32::from_rgb(18, 20, 26));
    p.line_segment(
        [bar_rect.left_top(), bar_rect.right_top()],
        Stroke::new(1.0, theme::BORDER),
    );
    p.text(
        Pos2::new(bar_rect.left() + 8.0, bar_rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(11.0),
        theme::TEXT_FAINT,
    );
}

/// Clickable color-accented category / subcategory pill chip.
pub fn category_chip(ui: &mut egui::Ui, label: &str, accent: Color32, active: bool) -> egui::Response {
    let fill = if active {
        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 54)
    } else {
        theme::BG_INPUT
    };
    let stroke = if active {
        Stroke::new(1.0, accent)
    } else {
        Stroke::new(1.0, theme::BORDER)
    };
    let text_col = if active { theme::TEXT } else { theme::TEXT_DIM };
    ui.add(
        egui::Button::new(egui::RichText::new(label).size(11.0).color(text_col))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(10.0)
            .min_size(Vec2::new(0.0, 20.0)),
    )
}

/// Non-interactive colored status/metadata badge pill.
pub fn pill_badge(ui: &mut egui::Ui, label: &str, accent: Color32) {
    let fill = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 34);
    let stroke = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 110);
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(3.5)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(label).size(10.5).strong().color(accent));
        });
}

/// Compact 26px-tall Soft Minimal toolbar toggle button.
pub fn toggle_pill(ui: &mut egui::Ui, label: &str, active: bool, tooltip: &str) -> egui::Response {
    let text = egui::RichText::new(label).size(12.0);
    let (fill, text) = if active {
        (Color32::from_rgba_unmultiplied(0xe8, 0xb8, 0x4b, 38), text.color(theme::ACCENT).strong())
    } else {
        (theme::BG_SOFT, text.color(theme::TEXT_DIM))
    };
    let resp = ui.add(
        egui::Button::new(text)
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(7.0)
            .min_size(Vec2::new(0.0, 26.0)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(tooltip)
}

/// Matte Technical primary accent CTA button (`4px` corners, WCAG-safe dark ink on `theme::ACCENT`).
pub fn accent_button(ui: &mut egui::Ui, label: &str, enabled: bool, tooltip: &str) -> egui::Response {
    let resp = crate::ui::widgets::btn_primary(ui, label, None, None, enabled);
    if enabled {
        resp.on_hover_text(tooltip)
    } else {
        resp.on_disabled_hover_text(tooltip).on_hover_text(tooltip)
    }
}

/// Clearable single-line search bar returning `true` when edited or cleared.
///
/// Laid out right to left inside a box exactly as wide as the space there is: the clear button takes
/// its room first and the text field gets the rest, so the row can never be wider than its panel (a
/// guessed button width made resizable side panels creep wider every frame while a query was typed).
pub fn search_bar(ui: &mut egui::Ui, query: &mut String, hint: &str) -> bool {
    let mut changed = false;
    let w = ui.available_width();
    ui.allocate_ui_with_layout(egui::vec2(w, 26.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if !query.is_empty()
            && crate::ui::icons::icon_button_sized(ui, crate::ui::icons::Icon::Close, egui::vec2(24.0, 26.0), false, true, None, "Clear search").clicked()
        {
            query.clear();
            changed = true;
        }
        let rest = ui.available_width().max(40.0);
        if ui.add_sized([rest, 26.0], egui::TextEdit::singleline(query).hint_text(hint).id_salt(("search_bar", hint))).changed() {
            changed = true;
        }
    });
    changed
}

/// Clean 2-column key-value grid for right-hand Inspector sections.
pub fn kv_grid(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, rows: &[(&str, String)]) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            for (k, v) in rows {
                ui.label(theme::faint_label(*k));
                ui.add(egui::Label::new(egui::RichText::new(v.as_str()).size(12.0).color(theme::TEXT)).wrap());
                ui.end_row();
            }
        });
}

/// Dark transparency checkerboard backdrop clipped to `rect`.
pub fn paint_checkerboard(painter: &egui::Painter, rect: Rect, tile: f32) {
    let c1 = Color32::from_rgb(24, 27, 34);
    let c2 = Color32::from_rgb(36, 40, 50);
    let p = painter.with_clip_rect(rect);
    p.rect_filled(rect, 0.0, c1);
    let tile = tile.max(4.0);
    let cols = (rect.width() / tile).ceil() as i32;
    let rows = (rect.height() / tile).ceil() as i32;
    for r in 0..rows {
        for c in 0..cols {
            if (r + c) % 2 == 1 {
                let x = rect.left() + c as f32 * tile;
                let y = rect.top() + r as f32 * tile;
                p.rect_filled(Rect::from_min_size(Pos2::new(x, y), Vec2::splat(tile)), 0.0, c2);
            }
        }
    }
}

/// Standardized 38px 2-line rich browser list row matching the Layouts browser.
pub fn list_row(
    ui: &mut egui::Ui,
    tag: &str,
    tag_color: Color32,
    title: &str,
    subtitle: &str,
    selected: bool,
    dot: Option<Color32>,
) -> egui::Response {
    let row_h = 38.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            theme::BG_SELECT
        } else if resp.hovered() {
            theme::BG_HOVER
        } else {
            Color32::TRANSPARENT
        };
        if fill != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, 4.0, fill);
        }
        if selected {
            let bar = Rect::from_min_max(rect.left_top(), Pos2::new(rect.left() + 3.0, rect.bottom()));
            ui.painter().rect_filled(bar, 1.5, tag_color);
        }

        let badge_rect = Rect::from_min_size(Pos2::new(rect.left() + 7.0, rect.top() + 5.0), Vec2::new(32.0, 14.0));
        ui.painter().rect_filled(
            badge_rect,
            3.0,
            Color32::from_rgba_unmultiplied(tag_color.r(), tag_color.g(), tag_color.b(), 34),
        );
        ui.painter().text(
            badge_rect.center(),
            egui::Align2::CENTER_CENTER,
            tag,
            egui::FontId::proportional(9.5),
            tag_color,
        );

        let title_x = badge_rect.right() + 6.0;
        let text_clip = Rect::from_min_max(
            Pos2::new(title_x, rect.top()),
            Pos2::new(rect.right() - if dot.is_some() { 16.0 } else { 6.0 }, rect.bottom()),
        );
        let row_painter = ui.painter().with_clip_rect(text_clip);

        let title_galley = row_painter.layout_no_wrap(
            title.to_string(),
            egui::FontId::proportional(12.2),
            if selected { theme::TEXT } else { Color32::from_rgb(224, 228, 236) },
        );
        row_painter.galley(Pos2::new(title_x, rect.top() + 4.0), title_galley, theme::TEXT);

        if let Some(dot_color) = dot {
            ui.painter()
                .circle_filled(Pos2::new(rect.right() - 8.0, rect.top() + 11.0), 3.2, dot_color);
        }

        let sub_galley = row_painter.layout_no_wrap(
            subtitle.to_string(),
            egui::FontId::monospace(10.5),
            theme::TEXT_FAINT,
        );
        row_painter.galley(Pos2::new(title_x, rect.top() + 21.0), sub_galley, theme::TEXT_FAINT);
    }
    resp
}
