//! Collapsible dock panels: a hide button in each panel's own header, and a
//! slim tab on the window edge while the panel is hidden (click it to bring
//! the panel back). The panel and its controls stay in one place.

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

use crate::theme;
use crate::ui::icons::{self, Icon};

const TAB_W: f32 = 28.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    Left,
    Right,
}

/// The hide button for a panel header: a double chevron pointing at the edge
/// the panel folds into. Returns true when clicked.
pub fn collapse_button(ui: &mut egui::Ui, side: Side, name: &str) -> bool {
    let icon = if side == Side::Left { Icon::CollapseLeft } else { Icon::CollapseRight };
    icons::icon_button_sized(
        ui,
        icon,
        Vec2::new(24.0, 22.0),
        false,
        true,
        None,
        &format!("Hide the {name} panel\nIt folds into a tab on the edge; click the tab to bring it back"),
    )
    .clicked()
}

/// While a panel is hidden: a slim full-height tab on its edge with the
/// panel's icon and name. Returns true when clicked (show the panel again).
pub fn edge_tab(ui: &mut egui::Ui, id: &str, side: Side, icon: Icon, name: &str) -> bool {
    let panel = match side {
        Side::Left => egui::Panel::left(id.to_string()),
        Side::Right => egui::Panel::right(id.to_string()),
    };
    let mut clicked = false;
    panel
        .resizable(false)
        .exact_size(TAB_W)
        .show_separator_line(true)
        .frame(egui::Frame::new().fill(theme::BG_PANEL))
        .show(ui, |ui| {
            let rect = ui.max_rect();
            let resp = ui.allocate_rect(rect, egui::Sense::click()).on_hover_text(format!("Show the {name} panel"));
            let hovered = resp.hovered();
            let ink = if hovered { theme::TEXT } else { theme::TEXT_DIM };
            let painter = ui.painter();
            if hovered {
                painter.rect_filled(rect, 0.0, theme::BG_HOVER);
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            // Subtle edge line; lights up in ACCENT on hover
            let x = if side == Side::Left { rect.right() - 1.5 } else { rect.left() + 1.5 };
            painter.vline(x, rect.top()..=rect.bottom(), Stroke::new(2.0, if hovered { theme::ACCENT } else { theme::BORDER }));

            let cx = rect.center().x;
            let chevron = if side == Side::Left { Icon::CollapseRight } else { Icon::CollapseLeft };
            icons::paint(painter, Rect::from_center_size(Pos2::new(cx, rect.top() + 16.0), Vec2::splat(13.0)), chevron, ink);
            icons::paint(painter, Rect::from_center_size(Pos2::new(cx, rect.top() + 40.0), Vec2::splat(15.0)), icon, if hovered { theme::ACCENT } else { ink });
            // Name, written top to bottom
            let galley = painter.layout_no_wrap(name.to_string(), egui::FontId::proportional(12.5), ink);
            let pos = Pos2::new(cx + galley.size().y * 0.5, rect.top() + 56.0);
            painter.add(egui::epaint::TextShape::new(pos, galley, Color32::PLACEHOLDER).with_angle(std::f32::consts::FRAC_PI_2));
            clicked = resp.clicked();
        });
    clicked
}

// ---------------------------------------------------------------------------
// Side docks of the other pages: one spec per dock, visibility kept here and
// saved with the window layout (editor_layout.json, "hidden_docks").
// ---------------------------------------------------------------------------

static HIDDEN: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Whether the dock `id` is shown (every dock starts shown).
pub fn shown(id: &str) -> bool {
    HIDDEN.lock().map(|h| !h.contains(id)).unwrap_or(true)
}

pub fn set_shown(id: &str, show: bool) {
    if let Ok(mut h) = HIDDEN.lock() {
        if show {
            h.remove(id);
        } else {
            h.insert(id.to_string());
        }
    }
}

/// Hidden dock ids, for saving the layout.
pub fn hidden_list() -> Vec<String> {
    HIDDEN.lock().map(|h| h.iter().cloned().collect()).unwrap_or_default()
}

/// Restore hidden docks from the saved layout.
pub fn load_hidden(ids: impl IntoIterator<Item = String>) {
    if let Ok(mut h) = HIDDEN.lock() {
        h.clear();
        h.extend(ids);
    }
}

/// A side dock of a page: its panel id, edge, readable name and tab icon.
#[derive(Clone, Copy)]
pub struct Dock {
    pub id: &'static str,
    pub side: Side,
    pub name: &'static str,
    pub icon: Icon,
}

impl Dock {
    pub const fn left(id: &'static str, name: &'static str, icon: Icon) -> Self {
        Self { id, side: Side::Left, name, icon }
    }

    pub const fn right(id: &'static str, name: &'static str, icon: Icon) -> Self {
        Self { id, side: Side::Right, name, icon }
    }

    pub fn shown(&self) -> bool {
        shown(self.id)
    }

    pub fn set_shown(&self, show: bool) {
        set_shown(self.id, show);
    }

    /// The panel while shown, else the slim tab on its edge.
    pub fn show(&self, ui: &mut egui::Ui, panel: egui::Panel, add: impl FnOnce(&mut egui::Ui)) {
        if self.shown() {
            panel.show(ui, add);
        } else if edge_tab(ui, &format!("{}_tab", self.id), self.side, self.icon, self.name) {
            self.set_shown(true);
        }
    }

    /// Standard dock header: the name on the left, `extras` and the hide button on the right.
    pub fn header(&self, ui: &mut egui::Ui, extras: impl FnOnce(&mut egui::Ui)) {
        ui.horizontal(|ui| {
            ui.label(theme::dock_title(self.name));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.hide_button(ui);
                extras(ui);
            });
        });
        ui.add_space(2.0);
    }

    /// Only the hide button, for docks that keep their own title row.
    pub fn hide_button(&self, ui: &mut egui::Ui) {
        if collapse_button(ui, self.side, self.name) {
            self.set_shown(false);
        }
    }
}
