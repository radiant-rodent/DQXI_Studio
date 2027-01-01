//! Shared UI component primitives for DQXI Studio.
//!
//! Combines **Matte Technical** (`4px` corners, crisp flat fills) for primary
//! CTAs (`Play`, `Save to mod`) and precision controls (`Snap`) with **Soft
//! Minimal** (`6-7px` corners, quiet borderless fills) for everything else.

use dqxi_formats::paths::Shown;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

use crate::theme;
use crate::ui::icons::{self, Icon};

const BTN_H: f32 = 26.0;
const BTN_H_COMPACT: f32 = 22.0;

// ---------------------------------------------------------------------------
// App monogram logo (Option C: geometric "XI")
// ---------------------------------------------------------------------------

/// Paint the compact vector "XI" monogram inside `rect` (used in the menu bar).
pub fn paint_app_logo(painter: &egui::Painter, rect: Rect) {
    let s = rect.width().min(rect.height());
    let tl = rect.center() - Vec2::splat(s * 0.5);
    let r = Rect::from_min_size(tl, Vec2::splat(s));
    let p = |x: f32, y: f32| Pos2::new(r.left() + x * s, r.top() + y * s);

    painter.rect_filled(r, s * 0.22, Color32::from_rgb(0x17, 0x1b, 0x24));
    painter.rect_stroke(r, s * 0.22, Stroke::new(1.0, theme::BORDER_LIGHT), egui::StrokeKind::Inside);
    // Gold top accent bar
    painter.rect_filled(
        Rect::from_min_max(p(0.19, 0.16), p(0.81, 0.22)),
        1.0,
        theme::ACCENT,
    );
    // Crisp off-white X (two crossed thick strokes)
    let x_stroke = Stroke::new((s * 0.11).max(1.5), theme::TEXT);
    painter.line_segment([p(0.26, 0.34), p(0.56, 0.74)], x_stroke);
    painter.line_segment([p(0.56, 0.34), p(0.26, 0.74)], x_stroke);
    // Gold I
    painter.rect_filled(
        Rect::from_min_max(p(0.69, 0.31), p(0.79, 0.76)),
        1.0,
        theme::ACCENT,
    );
}

// ---------------------------------------------------------------------------
// Unified Button System
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    /// Matte Technical: flat gold primary CTA (`4px` radius, dark ink).
    Primary,
    /// Soft Minimal: quiet borderless surface (`7px` radius).
    Secondary,
    /// Soft Minimal: gold-tinted creation button (`+ Add ▾`).
    Tinted,
    /// Soft Minimal: muted red-tinted destructive button (`Delete`, `Revert`).
    Destructive,
    /// Soft Minimal: transparent at rest, subtle hover fill.
    Ghost,
}

/// Draw a unified button with optional leading icon, optional trailing caret,
/// and optional inline count badge (e.g. dirty change count on `Save to mod`).
pub fn button(
    ui: &mut egui::Ui,
    kind: BtnKind,
    label: &str,
    icon: Option<Icon>,
    badge: Option<&str>,
    trailing_caret: bool,
    enabled: bool,
    compact: bool,
) -> egui::Response {
    // a button inside a disabled ui (add_enabled_ui) looks and acts disabled, like egui's own
    let enabled = enabled && ui.is_enabled();
    let height = if compact { BTN_H_COMPACT } else { BTN_H };
    let font_size = if compact { 12.0 } else { 12.5 };
    let pad_x = if compact { 8.0 } else { 11.0 };
    let icon_px = if compact { 11.5 } else { 12.5 };
    let gap = 5.5;

    let base_ink = match kind {
        BtnKind::Primary => theme::ON_LIGHT,
        BtnKind::Secondary => theme::TEXT,
        BtnKind::Tinted => theme::ACCENT,
        BtnKind::Destructive => Color32::from_rgb(0xf4, 0x86, 0x79),
        BtnKind::Ghost => theme::TEXT_DIM,
    };
    let ink = if enabled { base_ink } else { theme::TEXT_FAINT };

    let text_galley = ui.painter().layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(font_size),
        ink,
    );
    let badge_galley = badge.map(|b| {
        ui.painter().layout_no_wrap(
            b.to_string(),
            egui::FontId::monospace(10.5),
            ink,
        )
    });

    let mut width = pad_x * 2.0 + text_galley.size().x;
    if icon.is_some() {
        width += icon_px + gap;
    }
    if let Some(bg) = &badge_galley {
        width += gap + bg.size().x + 10.0;
    }
    if trailing_caret {
        width += 10.0;
    }

    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), sense);
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    if ui.is_rect_visible(rect) {
        let hovered = enabled && response.hovered();
        let pressed = enabled && response.is_pointer_button_down_on();
        let radius = match kind {
            BtnKind::Primary => 4.0,
            BtnKind::Ghost => 6.0,
            _ => if compact { 5.0 } else { 7.0 },
        };

        let (fill, stroke, draw_ink) = match kind {
            BtnKind::Primary => {
                if !enabled {
                    (theme::BG_SOFT.gamma_multiply(0.7), Stroke::NONE, theme::TEXT_FAINT)
                } else if pressed {
                    (theme::ACCENT.gamma_multiply(0.9), Stroke::NONE, theme::ON_LIGHT)
                } else if hovered {
                    (theme::ACCENT_HOVER, Stroke::NONE, theme::ON_LIGHT)
                } else {
                    (theme::ACCENT, Stroke::NONE, theme::ON_LIGHT)
                }
            }
            BtnKind::Secondary => {
                if !enabled {
                    (theme::BG_SOFT.gamma_multiply(0.55), Stroke::NONE, theme::TEXT_FAINT)
                } else if pressed {
                    (theme::BG_SELECT, Stroke::NONE, theme::TEXT)
                } else if hovered {
                    (theme::BG_HOVER, Stroke::NONE, theme::TEXT)
                } else {
                    (theme::BG_SOFT, Stroke::NONE, theme::TEXT)
                }
            }
            BtnKind::Tinted => {
                let a = if !enabled {
                    (Color32::from_rgba_unmultiplied(0xe8, 0xb8, 0x4b, 14), theme::TEXT_FAINT)
                } else if pressed {
                    (Color32::from_rgba_unmultiplied(0xe8, 0xb8, 0x4b, 46), theme::ACCENT_HOVER)
                } else if hovered {
                    (Color32::from_rgba_unmultiplied(0xe8, 0xb8, 0x4b, 56), theme::ACCENT_HOVER)
                } else {
                    (Color32::from_rgba_unmultiplied(0xe8, 0xb8, 0x4b, 33), theme::ACCENT)
                };
                (a.0, Stroke::NONE, a.1)
            }
            BtnKind::Destructive => {
                let a = if !enabled {
                    (Color32::from_rgba_unmultiplied(0xe8, 0x6a, 0x5b, 14), theme::TEXT_FAINT)
                } else if pressed {
                    (Color32::from_rgba_unmultiplied(0xe8, 0x6a, 0x5b, 64), Color32::from_rgb(0xff, 0xb4, 0xab))
                } else if hovered {
                    (Color32::from_rgba_unmultiplied(0xe8, 0x6a, 0x5b, 54), Color32::from_rgb(0xff, 0xa6, 0x9c))
                } else {
                    (Color32::from_rgba_unmultiplied(0xe8, 0x6a, 0x5b, 30), Color32::from_rgb(0xf4, 0x86, 0x79))
                };
                (a.0, Stroke::NONE, a.1)
            }
            BtnKind::Ghost => {
                if !enabled {
                    (Color32::TRANSPARENT, Stroke::NONE, theme::TEXT_FAINT)
                } else if pressed {
                    (theme::BG_SELECT, Stroke::NONE, theme::TEXT)
                } else if hovered {
                    (theme::BG_HOVER, Stroke::NONE, theme::TEXT)
                } else {
                    (Color32::TRANSPARENT, Stroke::NONE, theme::TEXT_DIM)
                }
            }
        };

        if fill != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, radius, fill);
        }
        if stroke != Stroke::NONE {
            ui.painter().rect_stroke(rect, radius, stroke, egui::StrokeKind::Inside);
        }

        let cy = rect.center().y;
        let mut x = rect.left() + pad_x;
        if let Some(ic) = icon {
            let ic_rect = Rect::from_center_size(Pos2::new(x + icon_px * 0.5, cy), Vec2::splat(icon_px));
            icons::paint(ui.painter(), ic_rect, ic, draw_ink);
            x += icon_px + gap;
        }

        let draw_galley = if draw_ink == ink {
            text_galley
        } else {
            ui.painter().layout_no_wrap(
                label.to_string(),
                egui::FontId::proportional(font_size),
                draw_ink,
            )
        };
        let tw = draw_galley.size().x;
        ui.painter().galley(Pos2::new(x, cy - draw_galley.size().y * 0.5), draw_galley, draw_ink);
        x += tw;

        if let Some(bg) = badge_galley {
            x += gap;
            let pill_w = bg.size().x + 10.0;
            let pill_rect = Rect::from_center_size(Pos2::new(x + pill_w * 0.5, cy), Vec2::new(pill_w, 16.0));
            let pill_fill = match kind {
                BtnKind::Primary => Color32::from_rgba_unmultiplied(0, 0, 0, 48),
                BtnKind::Tinted => Color32::from_rgba_unmultiplied(0xe8, 0xb8, 0x4b, 50),
                _ => theme::BG_INPUT,
            };
            ui.painter().rect_filled(pill_rect, 4.0, pill_fill);
            ui.painter().galley(
                Pos2::new(pill_rect.center().x - bg.size().x * 0.5, cy - bg.size().y * 0.5),
                bg,
                draw_ink,
            );
        }

        if trailing_caret {
            let cx = rect.right() - 8.0;
            let cy_c = cy + 1.0;
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(cx - 3.0, cy_c - 2.0),
                    Pos2::new(cx + 3.0, cy_c - 2.0),
                    Pos2::new(cx, cy_c + 2.0),
                ],
                draw_ink.gamma_multiply(0.8),
                Stroke::NONE,
            ));
        }
    }

    response
}

/// Toolbar button that shows its name next to the icon when the toolbar has room
/// (see `toolbar_labeled`), and is a bare icon with a tooltip otherwise.
pub fn tool_button(ui: &mut egui::Ui, icon: Icon, label: &str, active: bool, enabled: bool, tip: &str) -> egui::Response {
    if toolbar_labeled(ui.ctx()) {
        let kind = if active { BtnKind::Tinted } else { BtnKind::Ghost };
        button(ui, kind, label, Some(icon), None, false, enabled, true).on_hover_text(tip)
    } else {
        icons::icon_button(ui, icon, active, enabled, tip)
    }
}

fn toolbar_labeled_id() -> egui::Id {
    egui::Id::unique("editor_toolbar_labeled")
}

/// Whether the Level Editor toolbar is wide enough for text labels this frame.
pub fn toolbar_labeled(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(toolbar_labeled_id())).unwrap_or(false)
}

pub fn set_toolbar_labeled(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(toolbar_labeled_id(), on));
}

/// Small dim caption in front of a toolbar drop-down ("Story phase", "Time"), only when labelled.
pub fn toolbar_caption(ui: &mut egui::Ui, text: &str) {
    if toolbar_labeled(ui.ctx()) {
        ui.label(theme::dim_label(text));
    }
}

pub fn btn_primary(ui: &mut egui::Ui, label: &str, icon: Option<Icon>, badge: Option<&str>, enabled: bool) -> egui::Response {
    button(ui, BtnKind::Primary, label, icon, badge, false, enabled, false)
}

/// "+1" to "+3" in the corner of an item's picture. Forged items share the picture of the plain one.
pub fn upgrade_badge(ui: &egui::Ui, icon: Rect, level: i64) {
    if level <= 0 {
        return;
    }
    let size = (icon.height() * 0.36).clamp(10.0, 22.0);
    let g = ui.fonts_mut(|f| f.layout_no_wrap(format!("+{level}"), egui::FontId::proportional(size), egui::Color32::WHITE));
    let at = icon.max - g.size() + egui::vec2(1.0, 2.0);
    for d in [[-1.0, 0.0], [1.0, 0.0], [0.0, -1.0], [0.0, 1.0], [-1.0, -1.0], [1.0, 1.0], [-1.0, 1.0], [1.0, -1.0]] {
        ui.painter().galley_with_override_text_color(at + egui::vec2(d[0], d[1]), g.clone(), egui::Color32::from_black_alpha(230));
    }
    ui.painter().galley(at, g, egui::Color32::WHITE);
}

/// Opens a file with the program Windows uses for it. One that is not there: the closest folder above it.
pub fn open_file(path: &std::path::Path) {
    show_path(there(path), false);
}

/// Opens a folder in the file manager. One that is not there yet: the closest one above it.
pub fn open_folder(path: &std::path::Path) {
    show_path(there(path), false);
}

/// Opens the folder of a file with the file selected.
pub fn reveal_file(path: &std::path::Path) {
    if path.exists() { show_path(path, true) } else { open_folder(path) }
}

fn there(path: &std::path::Path) -> &std::path::Path {
    path.ancestors().find(|p| p.exists()).unwrap_or(path)
}

/// What Explorer is started with. It takes a `/` for the start of an option and then shows the user's documents
/// instead, and splits at a comma outside of quotes.
#[cfg(any(windows, test))]
fn explorer_args(path: &std::path::Path, select: bool) -> String {
    format!("{}\"{}\"", if select { "/select," } else { "" }, path.shown())
}

fn show_path(path: &std::path::Path, select: bool) {
    if path.as_os_str().is_empty() {
        return;
    }
    let path = &std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer").raw_arg(explorer_args(path, select)).spawn();
    }
    #[cfg(not(windows))]
    start(&if select { path.parent().unwrap_or(path) } else { path }.to_string_lossy());
}

/// Opens a web page in the user's default browser. eframe is built without its link feature, so
/// `ctx.open_url` does nothing; this hands the URL to the OS instead.
pub fn open_in_browser(url: &str) {
    // Explorer shows the user's documents for a folder written with `/`
    if is_page(url) { start(url) } else { open_folder(url.as_ref()) }
}

fn is_page(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

fn start(url: &str) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(url).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

/// The plain button of the app (replaces `ui.button`): secondary style, standard height.
pub fn btn(ui: &mut egui::Ui, label: &str) -> egui::Response {
    // inside a context or drop-down menu the entry stays a menu row
    if egui::containers::menu::is_in_menu(ui) {
        return ui.button(label);
    }
    button(ui, BtnKind::Secondary, label, None, None, false, true, false)
}

/// The small inline button (replaces `ui.small_button`): secondary style, compact height.
pub fn btn_small(ui: &mut egui::Ui, label: &str) -> egui::Response {
    // inside a context or drop-down menu the entry stays a menu row
    if egui::containers::menu::is_in_menu(ui) {
        return ui.button(label);
    }
    button(ui, BtnKind::Secondary, label, None, None, false, true, true)
}

/// Delete / Remove / Discard / Revert: the muted red button.
pub fn btn_danger(ui: &mut egui::Ui, label: &str) -> egui::Response {
    // inside a context or drop-down menu the entry stays a menu row
    if egui::containers::menu::is_in_menu(ui) {
        return ui.button(label);
    }
    button(ui, BtnKind::Destructive, label, None, None, false, true, false)
}

/// Compact muted red button for inline remove actions.
pub fn btn_danger_small(ui: &mut egui::Ui, label: &str) -> egui::Response {
    // inside a context or drop-down menu the entry stays a menu row
    if egui::containers::menu::is_in_menu(ui) {
        return ui.button(label);
    }
    button(ui, BtnKind::Destructive, label, None, None, false, true, true)
}

pub fn btn_secondary(ui: &mut egui::Ui, label: &str, icon: Option<Icon>, enabled: bool) -> egui::Response {
    button(ui, BtnKind::Secondary, label, icon, None, false, enabled, false)
}

#[allow(dead_code)]
pub fn btn_tinted(ui: &mut egui::Ui, label: &str, icon: Option<Icon>, enabled: bool) -> egui::Response {
    button(ui, BtnKind::Tinted, label, icon, None, false, enabled, false)
}

pub fn btn_destructive(ui: &mut egui::Ui, label: &str, icon: Option<Icon>, enabled: bool) -> egui::Response {
    button(ui, BtnKind::Destructive, label, icon, None, false, enabled, false)
}

// ---------------------------------------------------------------------------
// Compound Matte-Technical Snap Pill: [ 🧲 Snap | 0.25 ]
// ---------------------------------------------------------------------------

/// Fused snap toggle + inline step drag value (`4px` Matte Technical container).
pub fn snap_pill(ui: &mut egui::Ui, snap: &mut bool, step: &mut f32, compact: bool) {
    let row_h = 24.0_f32.max(ui.text_style_height(&egui::TextStyle::Button).ceil() + 4.0);
    let frame = egui::Frame::new()
        .fill(theme::BG_INPUT)
        .stroke(Stroke::new(1.0, if *snap { Color32::from_rgba_unmultiplied(0xe8, 0xb8, 0x4b, 96) } else { theme::BORDER }))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::ZERO);
    frame.show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.spacing_mut().interact_size.y = row_h;
        ui.spacing_mut().button_padding = Vec2::new(6.0, 2.0);
        ui.horizontal(|ui| {
            // Left half: clickable toggle
            let label = if compact { "" } else { "Snap" };
            let w = if compact { 26.0 } else { 58.0 };
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, row_h), egui::Sense::click());
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if ui.is_rect_visible(rect) {
                let fill = if *snap {
                    if resp.hovered() {
                        Color32::from_rgba_unmultiplied(0xe8, 0xb8, 0x4b, 50)
                    } else {
                        Color32::from_rgba_unmultiplied(0xe8, 0xb8, 0x4b, 36)
                    }
                } else if resp.hovered() {
                    theme::BG_HOVER
                } else {
                    Color32::TRANSPARENT
                };
                if fill != Color32::TRANSPARENT {
                    ui.painter().rect_filled(
                        rect,
                        egui::CornerRadius { nw: 3, sw: 3, ne: 0, se: 0 },
                        fill,
                    );
                }
                let ink = if *snap {
                    theme::ACCENT
                } else if resp.hovered() {
                    theme::TEXT
                } else {
                    theme::TEXT_DIM
                };
                if compact {
                    icons::paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(13.0)), Icon::Snap, ink);
                } else {
                    let ic_rect = Rect::from_center_size(Pos2::new(rect.left() + 13.0, rect.center().y), Vec2::splat(12.5));
                    icons::paint(ui.painter(), ic_rect, Icon::Snap, ink);
                    let g = ui.painter().layout_no_wrap(label.to_string(), egui::FontId::proportional(12.0), ink);
                    ui.painter().galley(Pos2::new(rect.left() + 23.0, rect.center().y - g.size().y * 0.5), g, ink);
                }
                // Divider line between toggle and numeric field
                ui.painter().line_segment(
                    [Pos2::new(rect.right(), rect.top()), Pos2::new(rect.right(), rect.bottom())],
                    Stroke::new(1.0, theme::BORDER),
                );
            }
            if resp.on_hover_text("Snap  (X)\nRound moves to the step, rotations to 15\u{b0}").clicked() {
                *snap = !*snap;
            }

            // Right half: inline DragValue
            ui.scope(|ui| {
                ui.visuals_mut().widgets.inactive.bg_fill = Color32::TRANSPARENT;
                ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                ui.visuals_mut().widgets.hovered.bg_fill = theme::BG_HOVER;
                ui.visuals_mut().widgets.hovered.bg_stroke = Stroke::NONE;
                ui.visuals_mut().widgets.active.bg_stroke = Stroke::NONE;
                let right_r = egui::CornerRadius { nw: 0, sw: 0, ne: 3, se: 3 };
                ui.visuals_mut().widgets.inactive.corner_radius = right_r;
                ui.visuals_mut().widgets.hovered.corner_radius = right_r;
                ui.visuals_mut().widgets.active.corner_radius = right_r;
                ui.add_enabled_ui(*snap, |ui| {
                    ui.add_sized(
                        [44.0, row_h],
                        egui::DragValue::new(step)
                            .range(0.01..=16.0)
                            .speed(0.05)
                            .max_decimals(2),
                    )
                    .on_hover_text("Snap step in world units");
                });
            });
        });
    });
}

// ---------------------------------------------------------------------------
// Recessed Soft Minimal Tool Dock (e.g. Select / Move / Rotate / Scale)
// ---------------------------------------------------------------------------

/// Recessed dark track containing compact icon buttons; active item uses
/// `BG_HOVER` + `ACCENT` icon. Returns index of clicked item.
pub fn tool_dock(
    ui: &mut egui::Ui,
    items: &[(Icon, bool, &str)], // (icon, active, tooltip)
) -> Option<usize> {
    let mut clicked = None;
    egui::Frame::new()
        .fill(theme::BG_INPUT)
        .corner_radius(8.0)
        .inner_margin(egui::Margin::same(3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().interact_size.y = 20.0;
            ui.horizontal(|ui| {
                for (i, &(icon, active, tip)) in items.iter().enumerate() {
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(26.0, 20.0), egui::Sense::click());
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if ui.is_rect_visible(rect) {
                        let fill = if active {
                            theme::BG_HOVER
                        } else if resp.hovered() {
                            Color32::from_rgb(0x1e, 0x23, 0x2e)
                        } else {
                            Color32::TRANSPARENT
                        };
                        if fill != Color32::TRANSPARENT {
                            ui.painter().rect_filled(rect, 5.0, fill);
                        }
                        let ink = if active {
                            theme::ACCENT
                        } else if resp.hovered() {
                            theme::TEXT
                        } else {
                            theme::TEXT_DIM
                        };
                        icons::paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(13.5)), icon, ink);
                    }
                    if resp.on_hover_text(tip).clicked() {
                        clicked = Some(i);
                    }
                }
            });
        });
    clicked
}

// ---------------------------------------------------------------------------
// Unified Menus & Toggle Switch
// ---------------------------------------------------------------------------

/// Quiet menu-bar trigger button that connects cleanly to its dropdown popup.
///
/// Transparent at rest (no noisy pill box), `BG_HOVER` on hover, and elevated
/// `BG_POPUP` + `BORDER_LIGHT` when open so the menu visually attaches to it.
pub fn menu_button(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    menu_width: f32,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let btn_id = ui.make_persistent_id(("menubar_btn", id));
    #[cfg(debug_assertions)]
    if ui.ctx().data(|d| d.get_temp::<String>(egui::Id::unique("shot_menu"))).as_deref() == Some(id) {
        egui::Popup::open_id(ui.ctx(), btn_id);
    }
    let is_open = egui::Popup::is_id_open(ui.ctx(), btn_id);
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(12.5),
        theme::TEXT,
    );
    let w = galley.size().x + 16.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 24.0), egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if ui.is_rect_visible(rect) {
        if is_open {
            ui.painter().rect_filled(rect, 5.0, theme::BG_POPUP);
            ui.painter().rect_stroke(rect, 5.0, Stroke::new(1.0, theme::BORDER_LIGHT), egui::StrokeKind::Inside);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, 5.0, theme::BG_HOVER);
        }
        let ink = if is_open {
            theme::ACCENT
        } else if resp.hovered() {
            theme::TEXT
        } else {
            theme::TEXT_DIM
        };
        let draw_g = ui.painter().layout_no_wrap(label.to_string(), egui::FontId::proportional(12.5), ink);
        ui.painter().galley(
            Pos2::new(rect.center().x - draw_g.size().x * 0.5, rect.center().y - draw_g.size().y * 0.5),
            draw_g,
            ink,
        );
    }
    egui::Popup::menu(&resp)
        .id(btn_id)
        .gap(2.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(menu_width);
            ui.spacing_mut().item_spacing.y = 2.0;
            add_contents(ui);
        });
}

/// Full-width elevated menu row with optional checkmark gutter and right-aligned keycap shortcut.
///
/// Pass `checked = Some(true/false)` for checkable items, or set `reserve_gutter = true`
/// on sibling items in the same menu so every label aligns on the exact same vertical edge.
pub fn menu_row(
    ui: &mut egui::Ui,
    label: &str,
    shortcut: &str,
    checked: Option<bool>,
    destructive: bool,
    enabled: bool,
) -> bool {
    menu_row_aligned(ui, label, shortcut, checked, checked.is_some(), destructive, enabled)
}

/// A menu entry with a line below it that says what it does.
pub fn menu_row_about(ui: &mut egui::Ui, label: &str, about: &str, shortcut: &str, enabled: bool) -> bool {
    let shape = ui.painter().add(egui::Shape::Noop);
    let spacing = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
    let clicked = menu_row(ui, label, shortcut, None, false, enabled);
    ui.spacing_mut().item_spacing.y = spacing;
    let top = ui.min_rect().bottom() - 25.0;
    let w = ui.available_width();
    let (line, resp) = ui.allocate_exact_size(Vec2::new(w, 17.0), if enabled { egui::Sense::click() } else { egui::Sense::hover() });
    let row = Rect::from_min_max(Pos2::new(line.left(), top), line.max);
    if enabled && ui.rect_contains_pointer(row) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().set(shape, egui::Shape::rect_filled(row, 5.0, theme::BG_HOVER));
    }
    let color = if enabled { theme::TEXT_DIM } else { theme::TEXT_FAINT };
    ui.painter().text(Pos2::new(line.left() + 8.0, line.top() + 5.0), egui::Align2::LEFT_CENTER, about, egui::FontId::proportional(11.0), color);
    clicked || (enabled && resp.clicked())
}

pub fn menu_row_aligned(
    ui: &mut egui::Ui,
    label: &str,
    shortcut: &str,
    checked: Option<bool>,
    reserve_gutter: bool,
    destructive: bool,
    enabled: bool,
) -> bool {
    let w = ui.available_width().clamp(180.0, 280.0);
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(w, 25.0),
        if enabled { egui::Sense::click() } else { egui::Sense::hover() },
    );
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if ui.is_rect_visible(rect) {
        if enabled && resp.hovered() {
            let hover_fill = if destructive {
                Color32::from_rgba_unmultiplied(0xe8, 0x6a, 0x5b, 36)
            } else {
                theme::BG_HOVER
            };
            ui.painter().rect_filled(rect, 5.0, hover_fill);
        }
        let text_col = if !enabled {
            theme::TEXT_FAINT
        } else if destructive {
            theme::ERR
        } else {
            theme::TEXT
        };

        let mut x = rect.left() + 8.0;
        if reserve_gutter || checked.is_some() {
            if checked == Some(true) {
                let c = Pos2::new(x + 6.0, rect.center().y);
                let st = Stroke::new(1.8, theme::ACCENT);
                ui.painter().line_segment([c + Vec2::new(-4.0, 0.5), c + Vec2::new(-1.0, 3.5)], st);
                ui.painter().line_segment([c + Vec2::new(-1.0, 3.5), c + Vec2::new(4.5, -3.5)], st);
            }
            x += 18.0;
        }

        ui.painter().text(
            Pos2::new(x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(12.5),
            text_col,
        );

        if !shortcut.is_empty() {
            let kg = ui.painter().layout_no_wrap(
                shortcut.to_string(),
                egui::FontId::monospace(10.5),
                theme::TEXT_DIM,
            );
            let kw = kg.size().x + 10.0;
            let krect = Rect::from_center_size(
                Pos2::new(rect.right() - 6.0 - kw * 0.5, rect.center().y),
                Vec2::new(kw, 17.0),
            );
            ui.painter().rect_filled(krect, 4.0, theme::BG_INPUT);
            ui.painter().rect_stroke(krect, 4.0, Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
            ui.painter().galley(
                Pos2::new(krect.center().x - kg.size().x * 0.5, krect.center().y - kg.size().y * 0.5),
                kg,
                theme::TEXT_DIM,
            );
        }
    }
    enabled && resp.clicked()
}

/// Compact pill toggle switch (used in the 2-column View popover and Inspector).
pub fn toggle_switch(ui: &mut egui::Ui, label: &str, value: &mut bool, enabled: bool) -> egui::Response {
    // capped so the switch stays next to its label on wide cards (Playtest), unchanged in docks
    let w = ui.available_width().min(380.0).max(130.0);
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(w, 22.0),
        if enabled { egui::Sense::click() } else { egui::Sense::hover() },
    );
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if enabled && resp.clicked() {
        *value = !*value;
    }
    if ui.is_rect_visible(rect) {
        if enabled && resp.hovered() {
            ui.painter().rect_filled(rect, 4.0, Color32::from_rgba_unmultiplied(255, 255, 255, 10));
        }
        let ink = if !enabled {
            theme::TEXT_FAINT
        } else if *value {
            theme::TEXT
        } else {
            theme::TEXT_DIM
        };
        ui.painter().text(
            Pos2::new(rect.left() + 4.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(12.0),
            ink,
        );
        // Track on right
        let track = Rect::from_center_size(Pos2::new(rect.right() - 17.0, rect.center().y), Vec2::new(28.0, 15.0));
        let track_fill = if !enabled {
            theme::BG_INPUT
        } else if *value {
            theme::ACCENT
        } else {
            theme::BG_INPUT
        };
        ui.painter().rect_filled(track, 7.5, track_fill);
        if !*value || !enabled {
            ui.painter().rect_stroke(track, 7.5, Stroke::new(1.0, theme::BORDER_LIGHT), egui::StrokeKind::Inside);
        }
        let knob_x = if *value { track.right() - 7.5 } else { track.left() + 7.5 };
        let knob_col = if !enabled {
            theme::TEXT_FAINT
        } else if *value {
            theme::ON_LIGHT
        } else {
            theme::TEXT_DIM
        };
        ui.painter().circle_filled(Pos2::new(knob_x, track.center().y), 5.0, knob_col);
    }
    resp
}

/// Indented sub-layer toggle switch with a colored dot and subtle left tree guide,
/// aligned to the exact same right edge as `toggle_switch`.
pub fn toggle_switch_sub(
    ui: &mut egui::Ui,
    label: &str,
    dot: Color32,
    value: &mut bool,
    enabled: bool,
) -> egui::Response {
    let w = ui.available_width().max(130.0);
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(w, 20.0),
        if enabled { egui::Sense::click() } else { egui::Sense::hover() },
    );
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if enabled && resp.clicked() {
        *value = !*value;
    }
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        // Subtle vertical tree guide on the left
        p.line_segment(
            [Pos2::new(rect.left() + 8.0, rect.top()), Pos2::new(rect.left() + 8.0, rect.bottom())],
            Stroke::new(1.0, theme::BORDER),
        );
        if enabled && resp.hovered() {
            let hover_r = Rect::from_min_max(Pos2::new(rect.left() + 12.0, rect.top()), rect.max);
            p.rect_filled(hover_r, 4.0, Color32::from_rgba_unmultiplied(255, 255, 255, 10));
        }
        let dot_col = if enabled && *value { dot } else { dot.gamma_multiply(0.35) };
        p.circle_filled(Pos2::new(rect.left() + 18.0, rect.center().y), 3.0, dot_col);
        let ink = if !enabled {
            theme::TEXT_FAINT
        } else if *value {
            theme::TEXT
        } else {
            theme::TEXT_DIM
        };
        p.text(
            Pos2::new(rect.left() + 26.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(11.5),
            ink,
        );
        // Same right-aligned pill track (slightly slimmer 24x13)
        let track = Rect::from_center_size(Pos2::new(rect.right() - 17.0, rect.center().y), Vec2::new(24.0, 13.0));
        let track_fill = if enabled && *value { theme::ACCENT } else { theme::BG_INPUT };
        p.rect_filled(track, 6.5, track_fill);
        if !*value || !enabled {
            p.rect_stroke(track, 6.5, Stroke::new(1.0, theme::BORDER_LIGHT), egui::StrokeKind::Inside);
        }
        let knob_x = if *value { track.right() - 6.5 } else { track.left() + 6.5 };
        let knob_col = if !enabled {
            theme::TEXT_FAINT
        } else if *value {
            theme::ON_LIGHT
        } else {
            theme::TEXT_DIM
        };
        p.circle_filled(Pos2::new(knob_x, track.center().y), 4.5, knob_col);
    }
    resp
}

// ---------------------------------------------------------------------------
// Axis-Coded Vec3 Drag Row & Carded Inspector Section
// ---------------------------------------------------------------------------

/// Extra horizontal mouse movement when a `DragValue` is being dragged against the screen edge.
/// When the OS cursor clamps at the monitor border, `resp.drag_delta()` drops to 0, while raw
/// hardware `pointer.motion()` keeps reporting physical mouse travel—so dragging can continue infinitely.
pub fn edge_overflow_drag_x(ui: &egui::Ui, resp: &egui::Response) -> f32 {
    if !resp.dragged() {
        return 0.0;
    }
    let dd = resp.drag_delta().x;
    if dd.abs() > 1e-4 {
        return 0.0; // normal cursor movement already applied by DragValue
    }
    ui.input(|i| i.pointer.motion().map(|m| m.x).unwrap_or(0.0))
}

/// 3-column X/Y/Z numeric drag row with subtle colored axis strips.
pub fn vec3_drag(ui: &mut egui::Ui, values: &mut [f32; 3], speed: f32, suffix: &str) -> bool {
    let mut changed = false;
    let row_h = 22.0_f32.max(ui.text_style_height(&egui::TextStyle::Button).ceil() + 4.0);
    let axes = [
        ("X", Color32::from_rgba_unmultiplied(0xe8, 0x6a, 0x5b, 48), Color32::from_rgb(0xf0, 0x86, 0x7a)),
        ("Y", Color32::from_rgba_unmultiplied(0x5e, 0xc9, 0x8a, 48), Color32::from_rgb(0x75, 0xd6, 0x9c)),
        ("Z", Color32::from_rgba_unmultiplied(0x6d, 0xb3, 0xf2, 48), Color32::from_rgb(0x85, 0xc2, 0xf7)),
    ];
    ui.columns(3, |cols| {
        for (i, (axis, bg, fg)) in axes.iter().enumerate() {
            egui::Frame::new()
                .fill(theme::BG_INPUT)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .corner_radius(5.0)
                .inner_margin(egui::Margin::ZERO)
                .show(&mut cols[i], |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.spacing_mut().interact_size.y = row_h;
                    ui.spacing_mut().button_padding = Vec2::new(4.0, 2.0);
                    ui.horizontal(|ui| {
                        let (badge_rect, _) = ui.allocate_exact_size(Vec2::new(18.0, row_h), egui::Sense::hover());
                        if ui.is_rect_visible(badge_rect) {
                            ui.painter().rect_filled(
                                badge_rect,
                                egui::CornerRadius { nw: 4, sw: 4, ne: 0, se: 0 },
                                *bg,
                            );
                            ui.painter().text(
                                badge_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                *axis,
                                egui::FontId::proportional(10.5),
                                *fg,
                            );
                        }
                        ui.scope(|ui| {
                            ui.visuals_mut().widgets.inactive.bg_fill = Color32::TRANSPARENT;
                            ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                            ui.visuals_mut().widgets.hovered.bg_fill = theme::BG_HOVER;
                            ui.visuals_mut().widgets.hovered.bg_stroke = Stroke::NONE;
                            ui.visuals_mut().widgets.active.bg_stroke = Stroke::NONE;
                            let right_r = egui::CornerRadius { nw: 0, sw: 0, ne: 4, se: 4 };
                            ui.visuals_mut().widgets.inactive.corner_radius = right_r;
                            ui.visuals_mut().widgets.hovered.corner_radius = right_r;
                            ui.visuals_mut().widgets.active.corner_radius = right_r;
                            let mut dv = egui::DragValue::new(&mut values[i]).speed(speed);
                            if !suffix.is_empty() {
                                dv = dv.suffix(suffix);
                            }
                            let resp = ui.add_sized([ui.available_width().max(36.0), row_h], dv);
                            if resp.changed() {
                                changed = true;
                            }
                            let extra_x = edge_overflow_drag_x(ui, &resp);
                            if extra_x.abs() > 1e-4 {
                                values[i] += extra_x * speed;
                                changed = true;
                            }
                        });
                    });
                });
        }
    });
    changed
}

/// Centered "nothing selected yet" state for a page's main area: a faint icon in a ring,
/// a short title and one sentence on what to do. Fills the visible part of the area.
pub fn empty_state(ui: &mut egui::Ui, icon: Icon, title: &str, hint: &str) {
    let mut rect = ui.available_rect_before_wrap();
    rect.max.y = rect.max.y.min(ui.clip_rect().bottom());
    if rect.height() < 120.0 {
        rect.max.y = rect.min.y + 220.0;
    }
    ui.allocate_rect(rect, egui::Sense::hover());
    let p = ui.painter();
    let c = rect.center() - Vec2::new(0.0, 30.0);
    p.circle_filled(c, 34.0, theme::BG_RAISED);
    p.circle_stroke(c, 34.0, Stroke::new(1.0, theme::BORDER_LIGHT));
    icons::paint(p, Rect::from_center_size(c, Vec2::splat(28.0)), icon, theme::TEXT_DIM);
    p.text(c + Vec2::new(0.0, 56.0), egui::Align2::CENTER_CENTER, title, egui::FontId::proportional(16.0), theme::TEXT);
    let g = p.layout(hint.to_string(), egui::FontId::proportional(12.5), theme::TEXT_DIM, 420.0);
    let gp = c + Vec2::new(-g.size().x * 0.5, 74.0);
    p.galley(Pos2::new(gp.x, gp.y), g, theme::TEXT_DIM);
}

/// Two card columns for the data pages when the window is wide enough, one column otherwise.
/// Cards go to `next_left()` / `next_right()` in reading order; in one-column mode both are the
/// same column, so the order stays exactly as written. Call `finish` to hand the used height
/// back to the parent (and its scroll area).
pub struct FormColumns {
    a: egui::Ui,
    b: Option<egui::Ui>,
    a_used: bool,
    b_used: bool,
    origin: Pos2,
}

impl FormColumns {
    pub const GAP: f32 = 14.0;

    pub fn new(ui: &mut egui::Ui, two_col_from: f32, single_max: f32) -> Self {
        let avail = ui.available_width();
        let origin = ui.cursor().min;
        let two = avail >= two_col_from;
        let col_w = if two { (avail - Self::GAP) * 0.5 } else { avail.min(single_max) };
        let mk = |ui: &mut egui::Ui, x: f32, salt: &str| {
            let rect = Rect::from_min_size(Pos2::new(x, origin.y), Vec2::new(col_w, f32::INFINITY));
            ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(egui::Layout::top_down(egui::Align::Min))
                    .id_salt(salt),
            )
        };
        let a = mk(ui, origin.x, "form_col_a");
        let b = two.then(|| mk(ui, origin.x + col_w + Self::GAP, "form_col_b"));
        Self { a, b, a_used: false, b_used: false, origin }
    }

    /// The left column, with the usual 10 px gap above every card but the first.
    pub fn next_left(&mut self) -> &mut egui::Ui {
        if self.a_used {
            self.a.add_space(10.0);
        }
        self.a_used = true;
        &mut self.a
    }

    /// The right column (the left one in one-column mode).
    pub fn next_right(&mut self) -> &mut egui::Ui {
        if self.b.is_none() {
            return self.next_left();
        }
        let gap = self.b_used;
        self.b_used = true;
        let b = self.b.as_mut().expect("checked above");
        if gap {
            b.add_space(10.0);
        }
        b
    }

    pub fn finish(self, ui: &mut egui::Ui) {
        let mut bottom = self.a.min_rect().bottom();
        let mut right = self.a.min_rect().right();
        if let Some(b) = &self.b {
            bottom = bottom.max(b.min_rect().bottom());
            right = right.max(b.min_rect().right());
        }
        let used = Rect::from_min_max(self.origin, Pos2::new(right.max(self.origin.x + 1.0), bottom.max(self.origin.y)));
        ui.advance_cursor_after_rect(used);
    }
}

/// The buttons at the end of a dialog, right-aligned, the main one first. A bare right-to-left layout would take all the
/// height that is left and stretch the window to the whole screen.
pub fn button_row(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 28.0), egui::Layout::right_to_left(egui::Align::Center), add);
}

/// A titled card for the data pages (Items, Monsters, Quests, Recipes, Titles): one look
/// everywhere — panel fill, hairline border, 8 px corners, title row with a divider.
pub fn form_card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(theme::BG_PANEL)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(8.0)
        .inner_margin(egui::Margin { left: 16, right: 16, top: 12, bottom: 14 })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(egui::RichText::new(title).color(theme::TEXT).size(14.0).strong());
            ui.add_space(4.0);
            let r = ui.available_rect_before_wrap();
            ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, theme::BORDER));
            ui.add_space(10.0);
            body(ui);
        });
}

/// Carded collapsible section for the Inspector dock.
pub fn section_card(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    title: &str,
    default_open: bool,
    body: impl FnOnce(&mut egui::Ui),
) {
    let state_id = ui.make_persistent_id(("section_card", id_salt));
    let mut open = ui.ctx().data_mut(|d| d.get_persisted::<bool>(state_id).unwrap_or(default_open));

    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::ZERO)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let (hdr_rect, hdr_resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), egui::Sense::click());
            if hdr_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if hdr_resp.clicked() {
                open = !open;
                ui.ctx().data_mut(|d| d.insert_persisted(state_id, open));
            }
            if ui.is_rect_visible(hdr_rect) {
                if hdr_resp.hovered() {
                    ui.painter().rect_filled(
                        hdr_rect,
                        if open {
                            egui::CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 }
                        } else {
                            egui::CornerRadius::same(5)
                        },
                        Color32::from_rgba_unmultiplied(255, 255, 255, 8),
                    );
                }
                let cy = hdr_rect.center().y;
                let x = hdr_rect.left() + 9.0;
                let col = theme::TEXT_DIM;
                if open {
                    ui.painter().add(egui::Shape::convex_polygon(
                        vec![Pos2::new(x, cy - 2.0), Pos2::new(x + 7.0, cy - 2.0), Pos2::new(x + 3.5, cy + 3.0)],
                        col,
                        Stroke::NONE,
                    ));
                } else {
                    ui.painter().add(egui::Shape::convex_polygon(
                        vec![Pos2::new(x + 1.0, cy - 3.5), Pos2::new(x + 1.0, cy + 3.5), Pos2::new(x + 5.5, cy)],
                        col,
                        Stroke::NONE,
                    ));
                }
                ui.painter().text(
                    Pos2::new(x + 13.0, cy),
                    egui::Align2::LEFT_CENTER,
                    title,
                    egui::FontId::proportional(12.0),
                    theme::TEXT,
                );
                if open {
                    ui.painter().line_segment(
                        [Pos2::new(hdr_rect.left(), hdr_rect.bottom()), Pos2::new(hdr_rect.right(), hdr_rect.bottom())],
                        Stroke::new(1.0, theme::BORDER),
                    );
                }
            }
            if open {
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        body(ui);
                    });
            }
        });
}

/// A fold-out section of an inspector, drawn like the level card rows above it: a 32 px row with the
/// title, a faint summary ("151 shapes, 0 added"), an amber dot when something in it is edited and the
/// same chevron; the body sits in the same raised panel as the card's open rows.
/// `force_open` opens it from outside (a collision shape picked in the viewport). Returns the body's
/// value when open.
pub fn tool_section<R>(
    ui: &mut egui::Ui,
    id_salt: &str,
    title: &str,
    summary: &str,
    edited: bool,
    default_open: bool,
    force_open: bool,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    let id = ui.make_persistent_id(id_salt);
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, default_open);
    if force_open && !state.is_open() {
        state.set_open(true);
    }
    let open = state.is_open();
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 32.0), egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let painter = ui.painter_at(rect);
    let fill = if open {
        theme::BG_RAISED
    } else if resp.hovered() {
        theme::BG_HOVER
    } else {
        egui::Color32::TRANSPARENT
    };
    let corners = if open { egui::CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 } } else { egui::CornerRadius::same(4) };
    painter.rect_filled(rect, corners, fill);
    let title_g = painter.text(
        egui::pos2(rect.left() + 8.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(13.0),
        theme::TEXT,
    );
    let right = rect.right() - if edited { 32.0 } else { 24.0 };
    let x = title_g.right() + 10.0;
    if !summary.is_empty() && right - x > 24.0 {
        let clip = egui::Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(right, rect.bottom()));
        let g = painter.layout_no_wrap(summary.to_string(), egui::FontId::proportional(11.5), theme::TEXT_FAINT);
        painter.with_clip_rect(clip).galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g.clone(), theme::TEXT_FAINT);
        if g.size().x > clip.width() {
            painter.text(egui::pos2(right, rect.center().y), egui::Align2::RIGHT_CENTER, "\u{2026}", egui::FontId::proportional(11.5), theme::TEXT_FAINT);
        }
    }
    if edited {
        painter.circle_filled(egui::pos2(rect.right() - 24.0, rect.center().y), 3.5, theme::ACCENT);
    }
    let c = egui::pos2(rect.right() - 13.0, rect.center().y);
    let pts = if open {
        vec![c + egui::vec2(-4.0, -2.0), c + egui::vec2(4.0, -2.0), c + egui::vec2(0.0, 3.0)]
    } else {
        vec![c + egui::vec2(-2.0, -4.0), c + egui::vec2(3.0, 0.0), c + egui::vec2(-2.0, 4.0)]
    };
    painter.add(egui::Shape::convex_polygon(pts, if resp.hovered() { theme::TEXT } else { theme::TEXT_FAINT }, egui::Stroke::NONE));
    if resp.clicked() {
        state.set_open(!open);
    }
    state.store(ui.ctx());
    if !open {
        ui.add_space(2.0);
        return None;
    }
    let out = egui::Frame::new()
        .fill(theme::BG_RAISED)
        .corner_radius(egui::CornerRadius { nw: 0, ne: 0, sw: 4, se: 4 })
        .inner_margin(egui::Margin { left: 10, right: 10, top: 6, bottom: 10 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // inside the raised panel, idle widgets get a recessed fill and a border (as in the level card)
            let w = &mut ui.style_mut().visuals.widgets;
            w.inactive.bg_fill = theme::BG_PANEL;
            w.inactive.weak_bg_fill = theme::BG_PANEL;
            w.inactive.bg_stroke = egui::Stroke::new(1.0, theme::BORDER);
            w.hovered.bg_stroke = egui::Stroke::new(1.0, theme::BORDER_LIGHT);
            add(ui)
        })
        .inner;
    ui.add_space(4.0);
    Some(out)
}

#[cfg(test)]
mod folder_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn explorer_gets_a_path_it_can_read() {
        let p = Path::new("C:\\Data\\DQXI Studio\\projects/60 FPS\\out");
        assert_eq!(explorer_args(p, false), "\"C:\\Data\\DQXI Studio\\projects\\60 FPS\\out\"");
        assert_eq!(explorer_args(p, true), "/select,\"C:\\Data\\DQXI Studio\\projects\\60 FPS\\out\"");
    }

    /// No page opens a folder as if it were a web page (Explorer then shows the documents) or shows a path with both slashes.
    #[test]
    fn every_page_uses_the_shared_helpers() {
        fn look(dir: &Path, bad: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    look(&p, bad);
                    continue;
                }
                if p.ends_with("widgets.rs") {
                    continue;
                }
                for (i, l) in std::fs::read_to_string(&p).unwrap_or_default().lines().enumerate() {
                    let path_shown = l.contains(".display()") && !p.ends_with("tables.rs") && !p.ends_with("recovery_tests.rs");
                    let as_page = l.contains("open_in_browser(") && (l.contains("lossy") || l.contains("join("));
                    if path_shown || as_page || l.contains("Command::new(\"explorer") {
                        bad.push(format!("{}:{}: {}", p.shown(), i + 1, l.trim()));
                    }
                }
            }
        }
        let mut bad = Vec::new();
        look(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut bad);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
        assert!(is_page("https://example.org") && !is_page("C:\\Data/out"));
    }

    #[test]
    fn a_shown_path_has_one_kind_of_slash() {
        let p = Path::new("C:\\Data\\projects\\60 FPS").join("build/share").join("60 FPS.zip");
        assert_eq!(p.shown(), "C:\\Data\\projects\\60 FPS\\build\\share\\60 FPS.zip");
    }

    #[test]
    fn a_folder_that_is_not_there_yet_opens_the_one_above() {
        let here = std::env::temp_dir();
        assert_eq!(there(&here), here);
        assert_eq!(there(&here.join("dqxi_not_there/out")), here);
    }
}
