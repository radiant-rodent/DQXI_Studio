//! One shared chrome for every pop-up surface in DQXI Studio.
//!
//! egui's stock `Window` title bar (centred title, collapse triangle, a tiny
//! close cross in the corner) looks foreign next to the rest of the app. Every
//! floating surface goes through [`AppWindow`] instead, in one of three forms:
//!
//! * [`AppWindow::floating`]: a movable tool window (drag it by its header).
//! * [`AppWindow::popover`]: anchored under the toolbar button that opened it;
//!   a click outside closes it.
//! * [`AppWindow::modal`]: centred over a dimmed backdrop that blocks the rest
//!   of the app (forms, confirmations, settings).
//!
//! All three share the same compact header: left-aligned title, optional
//! extra controls, and a large close button. Esc closes the top-most one
//! (unless a text field has focus, in which case Esc only leaves the field).

use eframe::egui::{self, Align2, Color32, Id, Pos2, Rect, Vec2};

use crate::theme;
use crate::ui::icons::{self, Icon};

const HEADER_H: f32 = 36.0;
const CLOSE_SIZE: Vec2 = Vec2::new(30.0, 28.0);
const RADIUS: u8 = 8;
const CONTENT_MARGIN: i8 = 12;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Floating,
    Popover,
    Modal,
}

/// Where a floating window first appears (it remembers where the user moves it).
#[derive(Clone, Copy)]
pub enum Placement {
    /// Centred in the app.
    Center,
    /// Pinned to a corner/edge of the app with an offset, e.g. `(RIGHT_TOP, [-360, 120])`.
    Screen(Align2, Vec2),
    /// Left-top corner at this point.
    At(Pos2),
}

type HeaderFn<'a> = Box<dyn FnOnce(&mut egui::Ui) + 'a>;

/// See the module docs. Build with [`AppWindow::floating`], [`AppWindow::popover`]
/// or [`AppWindow::modal`], then call [`AppWindow::show`].
pub struct AppWindow<'a> {
    id: Id,
    title: String,
    subtitle: Option<String>,
    kind: Kind,
    anchor: Option<Rect>,
    placement: Placement,
    size: Vec2,
    min_size: Vec2,
    resizable: bool,
    auto_height: bool,
    order: egui::Order,
    dismiss_outside: bool,
    esc: bool,
    closable: bool,
    header: Option<HeaderFn<'a>>,
}

impl<'a> AppWindow<'a> {
    fn new(id_salt: impl std::hash::Hash + std::fmt::Debug, title: impl Into<String>, kind: Kind) -> Self {
        Self {
            id: Id::unique(("app_window", id_salt)),
            title: title.into(),
            subtitle: None,
            kind,
            anchor: None,
            placement: Placement::Center,
            size: Vec2::new(420.0, 360.0),
            min_size: Vec2::new(260.0, 140.0),
            resizable: kind == Kind::Floating,
            auto_height: kind != Kind::Floating,
            order: egui::Order::Middle,
            dismiss_outside: kind == Kind::Popover,
            esc: true,
            closable: true,
            header: None,
        }
    }

    /// A movable, resizable tool window. Drag it by its header.
    pub fn floating(id_salt: impl std::hash::Hash + std::fmt::Debug, title: impl Into<String>) -> Self {
        Self::new(id_salt, title, Kind::Floating)
    }

    /// A panel anchored under `anchor` (the toolbar button that opened it).
    /// A click anywhere else closes it.
    pub fn popover(id_salt: impl std::hash::Hash + std::fmt::Debug, title: impl Into<String>, anchor: Rect) -> Self {
        let mut w = Self::new(id_salt, title, Kind::Popover);
        w.anchor = Some(anchor);
        w
    }

    /// A centred dialog over a dimmed backdrop; the rest of the app is blocked
    /// until it closes. The backdrop does not close it unless
    /// [`Self::dismiss_outside`] is set (forms keep what was typed).
    pub fn modal(id_salt: impl std::hash::Hash + std::fmt::Debug, title: impl Into<String>) -> Self {
        Self::new(id_salt, title, Kind::Modal)
    }

    /// Faint text after the title (e.g. the level the window is about).
    pub fn subtitle(mut self, text: impl Into<String>) -> Self {
        let text = text.into();
        if !text.is_empty() {
            self.subtitle = Some(text);
        }
        self
    }

    /// Default outer size. For modals and popovers with auto height only the width counts.
    pub fn size(mut self, w: f32, h: f32) -> Self {
        self.size = Vec2::new(w, h);
        self
    }

    /// Fixed width, height follows the content.
    pub fn width(mut self, w: f32) -> Self {
        self.size.x = w;
        self.auto_height = true;
        self.resizable = false;
        self
    }

    /// Fixed size (modals: the content gets exactly this much room).
    pub fn fixed_height(mut self, h: f32) -> Self {
        self.size.y = h;
        self.auto_height = false;
        self
    }

    pub fn min_size(mut self, w: f32, h: f32) -> Self {
        self.min_size = Vec2::new(w, h);
        self
    }

    pub fn resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        if resizable {
            self.auto_height = false;
        }
        self
    }

    pub fn placement(mut self, placement: Placement) -> Self {
        self.placement = placement;
        self
    }

    pub fn order(mut self, order: egui::Order) -> Self {
        self.order = order;
        self
    }

    /// Popover: close on a click outside (default on). Modal: close on a backdrop click (default off).
    pub fn dismiss_outside(mut self, dismiss: bool) -> Self {
        self.dismiss_outside = dismiss;
        self
    }

    /// Whether Esc closes the window (default on).
    pub fn close_on_esc(mut self, esc: bool) -> Self {
        self.esc = esc;
        self
    }

    /// Hide the close button (for dialogs whose own buttons are the only way out).
    pub fn closable(mut self, closable: bool) -> Self {
        self.closable = closable;
        self
    }

    /// Extra controls drawn in the header, right-aligned just left of the close button.
    pub fn header(mut self, add: impl FnOnce(&mut egui::Ui) + 'a) -> Self {
        self.header = Some(Box::new(add));
        self
    }

    /// Show the window while `*open` is true. Sets `*open = false` when the
    /// user closes it (close button, Esc, click outside). Returns the content's
    /// result when the window was drawn.
    pub fn show<R>(self, ctx: &egui::Context, open: &mut bool, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> Option<R> {
        if !*open {
            return None;
        }
        let id = self.id;
        let esc_now = self.esc && stack_touch(ctx, id) && esc_available(ctx);
        let mut close = false;
        let result = match self.kind {
            Kind::Modal => self.show_modal(ctx, &mut close, add_contents),
            _ => self.show_window(ctx, &mut close, add_contents),
        };
        if esc_now && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            close = true;
        }
        if close {
            *open = false;
            stack_remove(ctx, id);
        }
        result
    }

    fn show_window<R>(self, ctx: &egui::Context, close: &mut bool, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> Option<R> {
        let screen = ctx.content_rect();
        let size = self.size.min(screen.size() - Vec2::splat(24.0)).max(self.min_size.min(screen.size()));
        let mut win = egui::Window::new(self.title.clone())
            .id(self.id)
            .title_bar(false)
            .collapsible(false)
            .movable(false)
            .order(self.order)
            .frame(frame(self.kind))
            .min_size(self.min_size);
        win = if self.resizable {
            win.resizable(true).default_size(size)
        } else if self.auto_height {
            win.resizable(false).min_width(size.x).max_width(size.x).default_width(size.x)
        } else {
            win.resizable(false).fixed_size(size)
        };
        let popover_pos = self.anchor.map(|a| popover_pos(screen, a, size.x));
        if let Some(pos) = popover_pos {
            // Follows its button (the toolbar can move when the app resizes).
            win = win.current_pos(pos);
        } else {
            win = win.default_pos(initial_pos(screen, self.placement, size));
        }

        let kind = self.kind;
        let title = self.title;
        let subtitle = self.subtitle;
        let header = self.header;
        let closable = self.closable;
        let mut drag = Vec2::ZERO;
        let resp = win.show(ctx, |ui| {
            let h = header_ui(ui, &title, subtitle.as_deref(), header, closable, kind != Kind::Popover);
            *close |= h.close;
            drag = h.drag;
            content_ui(ui, add_contents)
        })?;
        let rect = resp.response.rect;
        let layer = resp.response.layer_id;

        if drag != Vec2::ZERO {
            if let Some(mut state) = egui::AreaState::load(ctx, self.id) {
                if let Some(p) = state.pivot_pos.as_mut() {
                    *p += drag;
                    // Keep the header reachable.
                    p.x = p.x.clamp(screen.left() - rect.width() + 80.0, screen.right() - 80.0);
                    p.y = p.y.clamp(screen.top(), screen.bottom() - HEADER_H);
                }
                ctx.memory_mut(|m| m.areas_mut().set_state(layer, state));
            }
        }
        if kind == Kind::Popover && self.dismiss_outside && clicked_outside(ctx, layer, rect, self.anchor) {
            *close = true;
        }
        if ctx.input(|i| i.pointer.any_pressed() && i.pointer.press_origin().is_some_and(|p| rect.contains(p))) {
            stack_raise(ctx, self.id);
        }
        resp.inner
    }

    fn show_modal<R>(self, ctx: &egui::Context, close: &mut bool, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> Option<R> {
        let screen = ctx.content_rect();
        let max = screen.size() - Vec2::new(48.0, 48.0);
        let auto_height = self.auto_height;
        let sized = self.resizable && !auto_height;
        let size_id = self.id.with("size");
        // what the user made of it
        let size = ctx.data(|d| d.get_temp::<Vec2>(size_id)).filter(|_| sized).unwrap_or(self.size);
        let size = size.max(self.min_size).min(max);
        let (w, h) = (size.x, size.y);
        let title = self.title;
        let subtitle = self.subtitle;
        let header = self.header;
        let closable = self.closable;
        let resp = egui::Modal::new(self.id)
            .frame(frame(Kind::Modal))
            .backdrop_color(Color32::from_black_alpha(140))
            .show(ctx, |ui| {
                ui.set_width(w);
                if auto_height {
                    ui.set_max_height(max.y);
                } else {
                    ui.set_height(h);
                }
                let hd = header_ui(ui, &title, subtitle.as_deref(), header, closable, false);
                *close |= hd.close;
                if auto_height {
                    // Tall forms scroll instead of running off the screen.
                    egui::ScrollArea::vertical()
                        .id_salt("app_window_scroll")
                        .max_height(max.y - HEADER_H)
                        .auto_shrink([false, true])
                        .show(ui, |ui| content_ui(ui, add_contents))
                        .inner
                } else {
                    content_ui(ui, add_contents)
                }
            });
        if sized {
            let (rect, layer) = (resp.response.rect, resp.response.layer_id);
            if let Some(new) = modal_edges(ctx, self.id, layer, rect, size) {
                ctx.data_mut(|d| d.insert_temp(size_id, new.max(self.min_size).min(max)));
            }
        }
        if self.dismiss_outside && resp.backdrop_response.clicked() {
            *close = true;
        }
        Some(resp.inner)
    }
}

/// The edges and corners of a modal that can be dragged, and the size that gives. It stays in the middle, so both sides
/// move; the mouse stays on the edge it took.
fn modal_edges(ctx: &egui::Context, id: Id, layer: egui::LayerId, rect: Rect, size: Vec2) -> Option<Vec2> {
    const GRAB: f32 = 6.0;
    let mut ui = egui::Ui::new(ctx.clone(), id.with("edges"), egui::UiBuilder::new().layer_id(layer).max_rect(rect));
    ui.set_clip_rect(rect.expand(GRAB));
    let mut new = None;
    for (k, [x, y]) in [[-1.0f32, 0.0f32], [1.0, 0.0], [0.0, -1.0], [0.0, 1.0], [-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0], [1.0, 1.0]].into_iter().enumerate() {
        let corner = x != 0.0 && y != 0.0;
        let half = if corner { Vec2::splat(GRAB * 1.5) } else { Vec2::new(if x != 0.0 { GRAB / 2.0 } else { rect.width() / 2.0 - GRAB * 2.0 }, if y != 0.0 { GRAB / 2.0 } else { rect.height() / 2.0 - GRAB * 2.0 }) };
        let at = rect.center() + Vec2::new(x * rect.width() / 2.0, y * rect.height() / 2.0);
        let r = ui.interact(Rect::from_center_size(at, half * 2.0), id.with(("edge", k)), egui::Sense::drag());
        let cursor = match (corner, x != 0.0, x == y) {
            (true, _, true) => egui::CursorIcon::ResizeNwSe,
            (true, ..) => egui::CursorIcon::ResizeNeSw,
            (_, true, _) => egui::CursorIcon::ResizeHorizontal,
            _ => egui::CursorIcon::ResizeVertical,
        };
        if r.hovered() || r.dragged() {
            ctx.set_cursor_icon(cursor);
        }
        if r.dragged() && let Some(p) = r.interact_pointer_pos() {
            // the middle of the screen: the window itself is a frame late
            let to = (p - ctx.content_rect().center()).abs() * 2.0;
            new = Some(Vec2::new(if x != 0.0 { to.x } else { size.x }, if y != 0.0 { to.y } else { size.y }));
        }
    }
    let end = rect.max - Vec2::splat(4.0);
    for d in [4.0, 8.0, 12.0] {
        ui.painter().line_segment([end - Vec2::new(d, 0.0), end - Vec2::new(0.0, d)], egui::Stroke::new(1.0, theme::TEXT_FAINT));
    }
    new
}

/// The window/popover/modal frame: panel fill, light hairline, soft shadow.
fn frame(kind: Kind) -> egui::Frame {
    let shadow = match kind {
        Kind::Floating => egui::Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(90) },
        _ => egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(130) },
    };
    egui::Frame::new()
        .fill(theme::BG_PANEL)
        .stroke(egui::Stroke::new(1.0, theme::BORDER_LIGHT))
        .corner_radius(RADIUS)
        .shadow(shadow)
        .inner_margin(egui::Margin::ZERO)
}

struct HeaderOut {
    close: bool,
    drag: Vec2,
}

fn header_ui(ui: &mut egui::Ui, title: &str, subtitle: Option<&str>, extra: Option<HeaderFn<'_>>, closable: bool, draggable: bool) -> HeaderOut {
    let width = ui.available_width().max(ui.min_rect().width());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, HEADER_H), egui::Sense::hover());
    // Drag area first so the title row's buttons (added after) win the hit test.
    let drag_resp = ui.interact(rect, ui.scope_id().with("app_window_header"), if draggable { egui::Sense::drag() } else { egui::Sense::hover() });
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        egui::CornerRadius { nw: RADIUS, ne: RADIUS, sw: 0, se: 0 },
        theme::BG_RAISED,
    );
    painter.hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1.0, theme::BORDER));

    let mut close = false;
    let inner = rect.shrink2(Vec2::new(0.0, 4.0));
    // Right side first (close button, extras), then the title takes what is left.
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(inner.min + Vec2::new(14.0, 0.0), inner.max - Vec2::new(4.0, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 6.0;
    if closable && icons::icon_button_sized(&mut row, Icon::Close, CLOSE_SIZE, false, true, None, "Close (Esc)").clicked() {
        close = true;
    }
    if let Some(extra) = extra {
        extra(&mut row);
    }
    row.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let title = egui::Label::new(egui::RichText::new(title).size(14.0).strong().color(theme::TEXT)).selectable(false);
        ui.add(if subtitle.is_some() { title } else { title.truncate() });
        if let Some(sub) = subtitle {
            ui.add(egui::Label::new(egui::RichText::new(sub).size(12.0).color(theme::TEXT_FAINT)).truncate().selectable(false));
        }
    });

    if draggable && (drag_resp.hovered() || drag_resp.dragged()) {
        ui.ctx().set_cursor_icon(if drag_resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
    }
    HeaderOut { close, drag: if draggable { drag_resp.drag_delta() } else { Vec2::ZERO } }
}

fn content_ui<R>(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(egui::Margin { left: CONTENT_MARGIN, right: CONTENT_MARGIN, top: 10, bottom: CONTENT_MARGIN })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui)
        })
        .inner
}

fn initial_pos(screen: Rect, placement: Placement, size: Vec2) -> Pos2 {
    let p = match placement {
        Placement::Center => screen.center() - size * 0.5,
        Placement::At(p) => p,
        Placement::Screen(align, offset) => {
            let anchor = align.pos_in_rect(&screen) + offset;
            anchor - Vec2::new(align.x().to_factor() * size.x, align.y().to_factor() * size.y)
        }
    };
    clamp_pos(screen, p, size)
}

/// Under the anchor, aligned with its left edge (right edge for buttons on the
/// right half of the app), shifted to stay on screen.
fn popover_pos(screen: Rect, anchor: Rect, width: f32) -> Pos2 {
    let x = if anchor.center().x > screen.center().x { anchor.right() - width } else { anchor.left() };
    let x = x.min(screen.right() - width - 8.0).max(screen.left() + 8.0);
    Pos2::new(x, anchor.bottom() + 6.0)
}

fn clamp_pos(screen: Rect, p: Pos2, size: Vec2) -> Pos2 {
    Pos2::new(
        p.x.min(screen.right() - size.x - 8.0).max(screen.left() + 8.0),
        p.y.min(screen.bottom() - size.y - 8.0).max(screen.top() + 8.0),
    )
}

fn clicked_outside(ctx: &egui::Context, layer: egui::LayerId, rect: Rect, anchor: Option<Rect>) -> bool {
    let Some(pos) = ctx.input(|i| if i.pointer.any_pressed() { i.pointer.press_origin() } else { None }) else {
        return false;
    };
    if rect.contains(pos) || anchor.is_some_and(|a| a.contains(pos)) || egui::Popup::is_any_open(ctx) {
        return false;
    }
    // Combo-box lists, menus and tooltips opened from inside live on higher layers.
    match ctx.layer_id_at(pos) {
        Some(l) if l == layer => false,
        Some(l) => matches!(l.order, egui::Order::Background | egui::Order::Middle),
        None => true,
    }
}

// ---------------------------------------------------------------------------
// Which window gets Esc: the most recently opened or clicked one still open.
// ---------------------------------------------------------------------------

fn stack_id() -> Id {
    Id::unique("app_window_stack")
}

/// Record that `id` is shown this pass; returns whether it is the top one.
fn stack_touch(ctx: &egui::Context, id: Id) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        let stack = d.get_temp_mut_or_default::<Vec<(Id, u64)>>(stack_id());
        // Drop windows that were not shown last pass (closed elsewhere).
        stack.retain(|(_, seen)| *seen + 1 >= pass);
        match stack.iter_mut().find(|(w, _)| *w == id) {
            Some(entry) => entry.1 = pass,
            None => stack.push((id, pass)),
        }
        stack.last().is_some_and(|(w, _)| *w == id)
    })
}

fn stack_raise(ctx: &egui::Context, id: Id) {
    ctx.data_mut(|d| {
        let stack = d.get_temp_mut_or_default::<Vec<(Id, u64)>>(stack_id());
        if let Some(i) = stack.iter().position(|(w, _)| *w == id) {
            let e = stack.remove(i);
            stack.push(e);
        }
    });
}

fn stack_remove(ctx: &egui::Context, id: Id) {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<(Id, u64)>>(stack_id()).retain(|(w, _)| *w != id));
}

/// Esc belongs to a window only when no text field holds focus and no menu is open.
fn esc_available(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.key_pressed(egui::Key::Escape))
        && ctx.memory(|m| m.focused().is_none())
        && !egui::Popup::is_any_open(ctx)
}
