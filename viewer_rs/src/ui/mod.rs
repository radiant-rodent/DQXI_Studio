//! Shared UI helpers: text views with syntax colouring, JSON tree, images.

pub mod about;
pub mod asset_jobs;
pub mod choose_folder;
pub mod code_docs;
pub mod code_symbols;
pub mod code_view;
pub mod dock;
pub mod external_editor;
pub mod file_pick;
pub mod icons;
pub mod navigate;
pub mod panels;
pub mod preview_clock;
pub mod setup;
pub mod shell;
pub mod syntax;
pub mod talk_preview;
pub mod tool_job;
pub mod tour;
pub mod widgets;
pub mod window;

use eframe::egui;

use crate::theme;

// ---------------------------------------------------------------------------
// key/value rows
// ---------------------------------------------------------------------------
pub fn kv_rows(ui: &mut egui::Ui, rows: &[(&str, String)]) {
    egui::Grid::new(ui.next_auto_id())
        .num_columns(2)
        .spacing([12.0, 3.0])
        .striped(true)
        .show(ui, |ui| {
            for (key, value) in rows {
                ui.label(theme::faint_label(*key));
                ui.label(egui::RichText::new(value).color(theme::TEXT).size(12.0));
                ui.end_row();
            }
        });
}

// ---------------------------------------------------------------------------
// syntax highlighting
// ---------------------------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Plain,
    C,
    Asm,
    Nut,
    /// the annotated Squirrel bytecode listing (script.nut)
    NutAsm,
    Json,
    Python,
}

impl Lang {
    pub fn from_ext(ext: &str) -> Self {
        match ext.to_ascii_lowercase().as_str() {
            "c" | "h" | "cpp" => Lang::C,
            "s" | "asm" => Lang::Asm,
            "nut" => Lang::Nut,
            "json" => Lang::Json,
            "py" => Lang::Python,
            _ => Lang::Plain,
        }
    }
}

/// Colour one source line into an egui layout job (used by the simple line views).
pub fn highlight_line(line: &str, lang: Lang) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let font = egui::FontId::monospace(12.5);
    let mut push = |text: &str, color: egui::Color32, italics: bool| {
        if !text.is_empty() {
            job.append(text, 0.0, egui::TextFormat { font_id: font.clone(), color, italics, ..Default::default() });
        }
    };
    let mut at = 0;
    for t in syntax::tokenize(line, lang) {
        push(&line[at..t.start], theme::MONO, false);
        push(&line[t.start..t.end], syntax::color(t.kind), t.kind == syntax::Tok::Comment);
        at = t.end;
    }
    push(&line[at..], theme::MONO, false);
    job
}

// ---------------------------------------------------------------------------
// text view (virtualised, with line numbers)
// ---------------------------------------------------------------------------
pub struct TextState {
    pub lang: Lang,
    pub lines: Vec<String>,
    /// the whole text (for the code views)
    pub text: String,
    pub scroll_to: Option<usize>,
    pub lines_count: usize,
}

impl Default for TextState {
    fn default() -> Self {
        Self {
            lang: Lang::Plain,
            lines: Vec::new(),
            text: String::new(),
            scroll_to: None,
            lines_count: 0,
        }
    }
}

impl TextState {
    pub fn set(&mut self, text: &str, lang: Lang) {
        self.lines = text.lines().map(|l| l.to_string()).collect();
        self.text = text.replace("\r\n", "\n");
        self.lang = lang;
        self.lines_count = self.lines.len();
    }
}

pub fn text_view(ui: &mut egui::Ui, id: &str, state: &TextState, line_numbers: bool) {
    // Source/dialogue views are intentionally copyable, unlike list rows.
    ui.style_mut().interaction.selectable_labels = true;
    let row_height = 15.0;
    let total = state.lines.len();
    let gutter = if line_numbers { 62.0 } else { 0.0 };
    let mut scroll = egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, false]);
    if let Some(line) = state.scroll_to {
        scroll = scroll.vertical_scroll_offset((line as f32 / total.max(1) as f32) * total as f32 * row_height);
    }
    scroll.show_rows(ui, row_height, total, |ui, range| {
        for index in range {
            let line = &state.lines[index];
            let layout = highlight_line(line, state.lang);
            if line_numbers {
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [gutter - 8.0, row_height],
                        egui::Label::new(
                            egui::RichText::new(format!("{}", index + 1))
                                .monospace()
                                .color(theme::TEXT_FAINT)
                                .size(11.0),
                        ),
                    );
                    ui.label(layout);
                });
            } else {
                ui.label(layout);
            }
        }
    });
}

// ---------------------------------------------------------------------------
// JSON tree
// ---------------------------------------------------------------------------
pub fn json_tree(ui: &mut egui::Ui, value: &serde_json::Value, id: &str, depth: usize) {
    match value {
        serde_json::Value::Object(map) => {
            if map.is_empty() {
                ui.label(theme::faint_label("{}"));
                return;
            }
            let mut shown = 0;
            for (key, child) in map {
                if shown >= 400 {
                    ui.label(theme::faint_label(format!("\u{2026} {} more fields", map.len() - shown)));
                    break;
                }
                shown += 1;
                tree_entry(ui, key, child, &format!("{id}/{key}"), depth);
            }
        }
        serde_json::Value::Array(items) => {
            let mut shown = 0;
            for (i, child) in items.iter().enumerate() {
                if shown >= 400 {
                    ui.label(theme::faint_label(format!("\u{2026} {} more items", items.len() - shown)));
                    break;
                }
                shown += 1;
                tree_entry(ui, &format!("[{i}]"), child, &format!("{id}/{i}"), depth);
            }
        }
        other => {
            ui.label(scalar_text(other));
        }
    }
}

fn tree_entry(ui: &mut egui::Ui, key: &str, value: &serde_json::Value, id: &str, depth: usize) {
    match value {
        serde_json::Value::Object(map) => {
            egui::CollapsingHeader::new(
                egui::RichText::new(format!("{key}  {{{}}}", map.len())).color(theme::INFO),
            )
            .id_salt(id)
            .default_open(depth < 2)
            .show(ui, |ui| json_tree(ui, value, id, depth + 1));
        }
        serde_json::Value::Array(items) => {
            egui::CollapsingHeader::new(
                egui::RichText::new(format!("{key}  [{}]", items.len())).color(theme::INFO),
            )
            .id_salt(id)
            .default_open(depth < 2)
            .show(ui, |ui| json_tree(ui, value, id, depth + 1));
        }
        other => {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(key).color(theme::TEXT_DIM).size(12.0));
                ui.label(scalar_text(other));
            });
        }
    }
}

fn scalar_text(value: &serde_json::Value) -> egui::RichText {
    match value {
        serde_json::Value::String(s) => {
            egui::RichText::new(format!("\"{}\"", crate::utils::elide(s, 160)))
                .color(theme::COL_STRING)
                .size(12.0)
        }
        serde_json::Value::Number(n) => egui::RichText::new(n.to_string())
            .color(theme::COL_NUMBER)
            .size(12.0),
        serde_json::Value::Bool(b) => egui::RichText::new(b.to_string())
            .color(theme::COL_KEYWORD)
            .size(12.0),
        serde_json::Value::Null => theme::faint_label("null"),
        other => theme::dim_label(other.to_string()),
    }
}

// ---------------------------------------------------------------------------
// images
// ---------------------------------------------------------------------------
pub fn image_widget<'a>(
    handle: &'a egui::TextureHandle,
    size: egui::Vec2,
) -> egui::Image<'a> {
    egui::Image::from_texture(egui::load::SizedTexture::new(handle.id(), size))
}

/// Zoomable, pannable image pane.
pub struct ImagePaneState {
    pub zoom: f32,
    pub offset: egui::Vec2,
    pub fit: bool,
}

impl Default for ImagePaneState {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            offset: egui::Vec2::ZERO,
            fit: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageBg {
    #[default]
    Checker,
    Black,
    Slate,
}

impl ImageBg {
    pub fn label(self) -> &'static str {
        match self {
            Self::Checker => "Checker",
            Self::Black => "Black",
            Self::Slate => "Slate",
        }
    }
}

#[allow(dead_code)]
pub fn image_pane(
    ui: &mut egui::Ui,
    handle: &egui::TextureHandle,
    state: &mut ImagePaneState,
    background: egui::Color32,
) -> egui::Response {
    image_pane_impl(ui, handle, state, Some(background), ImageBg::Black)
}

pub fn image_pane_bg(
    ui: &mut egui::Ui,
    handle: &egui::TextureHandle,
    state: &mut ImagePaneState,
    bg: ImageBg,
) -> egui::Response {
    image_pane_impl(ui, handle, state, None, bg)
}

fn image_pane_impl(
    ui: &mut egui::Ui,
    handle: &egui::TextureHandle,
    state: &mut ImagePaneState,
    solid_bg: Option<egui::Color32>,
    bg: ImageBg,
) -> egui::Response {
    let size = ui.available_size();
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    if let Some(col) = solid_bg {
        painter.rect_filled(rect, 0.0, col);
    } else {
        match bg {
            ImageBg::Checker => crate::ui::panels::asset_chrome::paint_checkerboard(&painter, rect, 10.0),
            ImageBg::Black => {
                painter.rect_filled(rect, 0.0, egui::Color32::from_rgb(11, 13, 18));
            }
            ImageBg::Slate => {
                painter.rect_filled(rect, 0.0, egui::Color32::from_rgb(32, 37, 48));
            }
        }
    }
    let tex_size = handle.size_vec2();
    if tex_size.x <= 0.0 || tex_size.y <= 0.0 {
        return response;
    }
    if state.fit {
        let scale = ((rect.width() - 12.0) / tex_size.x)
            .min((rect.height() - 12.0) / tex_size.y)
            .min(8.0);
        state.zoom = scale.max(0.01);
    }
    if response.dragged() {
        state.offset += response.drag_delta();
        state.fit = false;
    }
    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
    if response.hovered() && scroll != 0.0 {
        let pointer = ui.input(|i| i.pointer.hover_pos());
        wheel_zoom(&mut state.zoom, &mut state.offset, scroll, rect.center(), pointer);
        state.fit = false;
    }
    if response.double_clicked() {
        state.fit = true;
        state.offset = egui::Vec2::ZERO;
    }
    let draw_size = tex_size * state.zoom;
    let center = rect.center() + state.offset;
    let draw_rect = egui::Rect::from_center_size(center, draw_size);
    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    painter.image(handle.id(), draw_rect, uv, egui::Color32::WHITE);
    if solid_bg.is_none() {
        painter.rect_stroke(
            draw_rect,
            0.0,
            egui::Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 26)),
            egui::StrokeKind::Outside,
        );
    }
    response
}

/// Mouse-wheel zoom for 2D views drawn at `origin + offset` with scale `zoom`.
///
/// egui spreads one wheel notch over several frames of `smooth_scroll_delta`, so the factor
/// follows the distance scrolled (about 10% per notch) instead of a fixed step per frame, which
/// used to jump from very close to very far in one notch. The point under the pointer stays put.
pub fn wheel_zoom(zoom: &mut f32, offset: &mut egui::Vec2, scroll: f32, origin: egui::Pos2,
                  pointer: Option<egui::Pos2>) {
    let old = *zoom;
    let new = (old * wheel_zoom_factor(scroll)).clamp(0.02, 16.0);
    if let Some(p) = pointer {
        let centre = origin + *offset;
        *offset = (p - origin) - (p - centre) * (new / old);
    }
    *zoom = new;
}

pub fn wheel_zoom_factor(scroll: f32) -> f32 {
    (scroll * 0.002).exp()
}

/// Waveform drawn straight onto the painter.
/// Min/max waveform. `playhead` (0..1) draws the current position; the
/// response is click-and-drag sensitive so callers can seek with
/// [`waveform_seek_fraction`].
pub fn waveform(
    ui: &mut egui::Ui,
    mins: &[f32],
    maxs: &[f32],
    duration: f32,
    playhead: Option<f32>,
) -> egui::Response {
    let size = ui.available_size();
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let ruler_h = if duration > 0.0 { 20.0 } else { 0.0 };
    let wave_bottom = (rect.bottom() - ruler_h).max(rect.top() + 16.0);
    let wave_rect = egui::Rect::from_min_max(rect.left_top(), egui::pos2(rect.right(), wave_bottom));
    let ruler_rect = egui::Rect::from_min_max(egui::pos2(rect.left(), wave_bottom), rect.right_bottom());

    painter.rect_filled(rect, 4.0, egui::Color32::from_rgb(13, 15, 20));
    if ruler_h > 0.0 {
        painter.rect_filled(ruler_rect, 0.0, egui::Color32::from_rgb(18, 21, 28));
        painter.line_segment(
            [ruler_rect.left_top(), ruler_rect.right_top()],
            egui::Stroke::new(1.0, theme::BORDER),
        );
    }

    let mid = wave_rect.center().y;
    let scale = wave_rect.height() * 0.44;
    let guide_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 14));
    for sign in [-0.5f32, 0.5] {
        let y = mid + sign * scale;
        painter.line_segment(
            [egui::pos2(rect.left() + 4.0, y), egui::pos2(rect.right() - 4.0, y)],
            guide_stroke,
        );
    }
    painter.line_segment(
        [egui::pos2(rect.left() + 4.0, mid), egui::pos2(rect.right() - 4.0, mid)],
        egui::Stroke::new(1.0, theme::BORDER),
    );

    if duration > 0.0 {
        let usable_w = (rect.width() - 8.0).max(1.0);
        for fraction in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
            let x = rect.left() + 4.0 + fraction * usable_w;
            if fraction > 0.0 && fraction < 1.0 {
                painter.line_segment(
                    [egui::pos2(x, wave_rect.top() + 2.0), egui::pos2(x, wave_rect.bottom())],
                    guide_stroke,
                );
            }
            painter.line_segment(
                [egui::pos2(x, ruler_rect.top()), egui::pos2(x, ruler_rect.top() + 4.0)],
                egui::Stroke::new(1.0, theme::BORDER_LIGHT),
            );
            let seconds = (duration * fraction).round() as u32;
            let align = if fraction <= 0.0 {
                egui::Align2::LEFT_CENTER
            } else if fraction >= 1.0 {
                egui::Align2::RIGHT_CENTER
            } else {
                egui::Align2::CENTER_CENTER
            };
            painter.text(
                egui::pos2(x, ruler_rect.center().y + 1.0),
                align,
                format!("{}:{:02}", seconds / 60, seconds % 60),
                egui::FontId::monospace(10.0),
                theme::TEXT_FAINT,
            );
        }
    }

    if mins.is_empty() {
        painter.text(
            wave_rect.center(),
            egui::Align2::CENTER_CENTER,
            "No waveform loaded",
            egui::FontId::proportional(12.0),
            theme::TEXT_FAINT,
        );
        painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
        return response;
    }

    let left = rect.left() + 4.0;
    let columns = ((rect.width() - 8.0).floor() as usize).max(1);
    let bins = mins.len().min(maxs.len());
    let play_col = playhead.map(|f| (f.clamp(0.0, 1.0) * columns as f32).round() as usize);
    let unplayed_outer = egui::Color32::from_rgba_unmultiplied(109, 179, 242, 165);
    let unplayed_core = egui::Color32::from_rgb(154, 207, 252);
    let played_outer = egui::Color32::from_rgba_unmultiplied(232, 184, 75, 170);
    let played_core = egui::Color32::from_rgb(246, 208, 118);

    for c in 0..columns {
        let from = c * bins / columns;
        let to = (((c + 1) * bins).div_ceil(columns)).clamp(from + 1, bins);
        let mut lo = f32::MAX;
        let mut hi = f32::MIN;
        for i in from..to {
            lo = lo.min(mins[i]);
            hi = hi.max(maxs[i]);
        }
        let x = (left + c as f32).round();
        let top = (mid - hi * scale).clamp(wave_rect.top() + 2.0, wave_rect.bottom() - 2.0);
        let bottom = (mid - lo * scale).max(top + 1.0).clamp(top + 1.0, wave_rect.bottom() - 2.0);
        let played = play_col.is_some_and(|pc| c <= pc);
        let (outer, core) = if played {
            (played_outer, played_core)
        } else {
            (unplayed_outer, unplayed_core)
        };
        painter.rect_filled(
            egui::Rect::from_min_max(egui::pos2(x, top), egui::pos2(x + 1.0, bottom)),
            0.0,
            outer,
        );
        let c_top = mid + (top - mid) * 0.52;
        let c_bot = (mid + (bottom - mid) * 0.52).max(c_top + 1.0);
        painter.rect_filled(
            egui::Rect::from_min_max(egui::pos2(x, c_top), egui::pos2(x + 1.0, c_bot)),
            0.0,
            core,
        );
    }

    if let Some(fraction) = playhead {
        let x = rect.left() + 4.0 + fraction.clamp(0.0, 1.0) * (rect.width() - 8.0).max(1.0);
        painter.line_segment(
            [egui::pos2(x, wave_rect.top() + 2.0), egui::pos2(x, wave_rect.bottom())],
            egui::Stroke::new(2.0, theme::ACCENT),
        );
        let cap = vec![
            egui::pos2(x - 4.5, wave_rect.top() + 1.0),
            egui::pos2(x + 4.5, wave_rect.top() + 1.0),
            egui::pos2(x, wave_rect.top() + 7.0),
        ];
        painter.add(egui::Shape::convex_polygon(cap, theme::ACCENT, egui::Stroke::NONE));
    }

    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if duration > 0.0
            && let Some(pos) = response.hover_pos()
                && rect.contains(pos) {
                    let frac = ((pos.x - rect.left() - 4.0) / (rect.width() - 8.0).max(1.0)).clamp(0.0, 1.0);
                    let hx = rect.left() + 4.0 + frac * (rect.width() - 8.0).max(1.0);
                    painter.line_segment(
                        [egui::pos2(hx, wave_rect.top() + 2.0), egui::pos2(hx, wave_rect.bottom())],
                        egui::Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(230, 232, 238, 120)),
                    );
                    let secs = (duration * frac).round() as u32;
                    let tip = format!("{}:{:02}", secs / 60, secs % 60);
                    let label_pos = egui::pos2(
                        hx.clamp(rect.left() + 26.0, rect.right() - 26.0),
                        wave_rect.top() + 12.0,
                    );
                    let pill = egui::Rect::from_center_size(label_pos, egui::vec2(42.0, 16.0));
                    painter.rect_filled(pill, 3.0, egui::Color32::from_rgba_unmultiplied(17, 19, 24, 220));
                    painter.rect_stroke(pill, 3.0, egui::Stroke::new(1.0, theme::BORDER_LIGHT), egui::StrokeKind::Inside);
                    painter.text(
                        pill.center(),
                        egui::Align2::CENTER_CENTER,
                        tip,
                        egui::FontId::monospace(10.0),
                        theme::TEXT,
                    );
                }
    }

    painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
    response
}

/// Where (0..1) a click or drag on a [`waveform`] landed, if it did.
pub fn waveform_seek_fraction(response: &egui::Response) -> Option<f32> {
    if !(response.clicked() || response.dragged()) {
        return None;
    }
    let pos = response.interact_pointer_pos()?;
    let rect = response.rect;
    Some(((pos.x - rect.left() - 4.0) / (rect.width() - 8.0).max(1.0)).clamp(0.0, 1.0))
}

#[cfg(test)]
mod zoom_tests {
    use super::*;

    #[test]
    fn a_wheel_notch_zooms_the_same_however_it_is_split_into_frames() {
        let whole = wheel_zoom_factor(50.0);
        let split = wheel_zoom_factor(20.0) * wheel_zoom_factor(20.0) * wheel_zoom_factor(10.0);
        assert!((whole - split).abs() < 1e-5);
        assert!(whole > 1.05 && whole < 1.2, "one notch should be a small step, got {whole}");
    }

    #[test]
    fn the_point_under_the_pointer_stays_put() {
        let (origin, pointer) = (egui::pos2(100.0, 100.0), egui::pos2(160.0, 70.0));
        let (mut zoom, mut offset) = (2.0, egui::vec2(10.0, -5.0));
        let before = (pointer - (origin + offset)) / zoom; // layout point under the pointer
        wheel_zoom(&mut zoom, &mut offset, -120.0, origin, Some(pointer));
        let after = (pointer - (origin + offset)) / zoom;
        assert!((before - after).length() < 1e-3);
    }
}

// ---------------------------------------------------------------------------
// keyboard navigation for lists
// ---------------------------------------------------------------------------

/// Up/Down/PageUp/PageDown/Home/End over a list: the newly selected item and its
/// row, or `None` when no navigation key was pressed (or a text field has focus).
pub fn list_nav<T: PartialEq + Clone>(ctx: &egui::Context, list: &[T], selected: Option<&T>) -> Option<(T, usize)> {
    if list.is_empty() || ctx.egui_wants_keyboard_input() {
        return None;
    }
    let (up, down, page_up, page_down, home, end) = ctx.input(|i| {
        (
            i.key_pressed(egui::Key::ArrowUp),
            i.key_pressed(egui::Key::ArrowDown),
            i.key_pressed(egui::Key::PageUp),
            i.key_pressed(egui::Key::PageDown),
            i.key_pressed(egui::Key::Home),
            i.key_pressed(egui::Key::End),
        )
    });
    if !(up || down || page_up || page_down || home || end) {
        return None;
    }
    let last = list.len() - 1;
    let current = selected.and_then(|s| list.iter().position(|x| x == s));
    let row = match current {
        None => {
            if end || up || page_up {
                last
            } else {
                0
            }
        }
        Some(c) => {
            if home {
                0
            } else if end {
                last
            } else if down {
                (c + 1).min(last)
            } else if up {
                c.saturating_sub(1)
            } else if page_down {
                (c + 15).min(last)
            } else {
                c.saturating_sub(15)
            }
        }
    };
    Some((list[row].clone(), row))
}

/// Lets a keyboard move scroll a table to the selected row.
pub trait TableNav {
    fn nav_scroll(self, row: Option<usize>) -> Self;
}

impl TableNav for egui_extras::TableBuilder<'_> {
    fn nav_scroll(self, row: Option<usize>) -> Self {
        match row {
            Some(r) => self.scroll_to_row(r, None),
            None => self,
        }
    }
}

/// Computes the vertical scroll offset needed so `row` is fully visible inside
/// a virtualized `show_rows` container, or `None` if already in view.
pub fn scroll_offset_for_row(
    row: usize,
    row_height: f32,
    row_gap: f32,
    view_offset: f32,
    view_height: f32,
) -> Option<f32> {
    let stride = (row_height + row_gap).max(1.0);
    let top = row as f32 * stride;
    let bottom = top + row_height;
    if view_height <= 0.0 {
        return (row > 0).then_some(top.max(0.0));
    }
    if top < view_offset {
        Some(top.max(0.0))
    } else if bottom > view_offset + view_height {
        Some((bottom - view_height).max(0.0))
    } else {
        None
    }
}

/// Returns the last recorded inner viewport height for a `show_rows_scrolled` list/grid.
pub fn scroll_view_height(ui: &egui::Ui, id_salt: impl std::hash::Hash + std::fmt::Debug) -> f32 {
    let view_id = ui.make_persistent_id((id_salt, "nav_view_state"));
    let (_, view_height): (f32, f32) = ui.ctx().data(|d| d.get_temp(view_id)).unwrap_or((0.0, 0.0));
    view_height
}

/// Virtualized vertical list with automatic scroll-to-row tracking. `add_row` gets one row at a time
/// (as a range), each at its exact place: with `ScrollArea::show_rows`, rows a fraction taller than
/// `row_height` add up, the content grows near the end and the list bounces while scrolling.
pub fn show_rows_scrolled<R>(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    row_height: f32,
    row_gap: f32,
    total_rows: usize,
    scroll_to_row: Option<usize>,
    mut add_row: impl FnMut(&mut egui::Ui, std::ops::Range<usize>) -> R,
) -> egui::scroll_area::ScrollAreaOutput<()> {
    let view_id = ui.make_persistent_id((&id_salt, "nav_view_state"));
    let (view_offset, view_height): (f32, f32) =
        ui.ctx().data(|d| d.get_temp(view_id)).unwrap_or((0.0, 0.0));
    let mut area = egui::ScrollArea::vertical()
        .id_salt(id_salt)
        .auto_shrink([false, false]);
    if let Some(row) = scroll_to_row
        && let Some(off) = scroll_offset_for_row(row, row_height, row_gap, view_offset, view_height) {
            area = area.vertical_scroll_offset(off);
        }
    let out = ui
        .scope(|ui| {
            ui.spacing_mut().item_spacing.y = row_gap;
            area.show_viewport(ui, |ui, view| {
                let stride = (row_height + row_gap).max(1.0);
                ui.set_height((stride * total_rows as f32 - row_gap).max(0.0));
                let first = ((view.min.y / stride).floor().max(0.0) as usize).min(total_rows);
                let last = ((view.max.y / stride).ceil().max(0.0) as usize + 1).min(total_rows);
                let area = ui.max_rect();
                for row in first..last {
                    let top = area.top() + row as f32 * stride;
                    let rect = egui::Rect::from_x_y_ranges(area.x_range(), top..=top + row_height);
                    // a child of its own does not make the list any bigger
                    add_row(&mut ui.new_child(egui::UiBuilder::new().id_salt(row).max_rect(rect)), row..row + 1);
                }
            })
        })
        .inner;
    ui.ctx()
        .data_mut(|d| d.insert_temp(view_id, (out.state.clamped_offset().y, out.inner_rect.height())));
    out
}

#[cfg(test)]
mod scroll_tests {
    use super::scroll_offset_for_row;
    use eframe::egui;

    #[test]
    fn rows_that_are_too_tall_do_not_make_the_list_bounce() {
        let ctx = egui::Context::default();
        let mut seen = std::collections::BTreeSet::new();
        for frame in 0..60 {
            let mut input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 400.0))), ..Default::default() };
            input.time = Some(frame as f64 / 60.0);
            let mut out = ctx.run_ui(input, |ui| {
                let jump = (frame > 0).then_some(530);
                let out = super::show_rows_scrolled(ui, "list", 46.0, 4.0, 541, jump.filter(|_| frame % 7 == 1), |ui, rows| {
                    for _ in rows {
                        ui.allocate_space(egui::vec2(100.0, 46.7));
                    }
                });
                seen.insert(out.content_size.y as i64);
            });
            out.textures_delta.clear();
        }
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), vec![541 * 50 - 4]);
    }

    #[test]
    fn visible_row_does_not_scroll() {
        assert_eq!(scroll_offset_for_row(3, 38.0, 2.0, 40.0, 300.0), None);
    }

    #[test]
    fn row_below_viewport_scrolls_bottom_flush() {
        // row 10: top = 400, bottom = 438; view [0, 300] -> offset = 138
        assert_eq!(scroll_offset_for_row(10, 38.0, 2.0, 0.0, 300.0), Some(138.0));
    }

    #[test]
    fn row_above_viewport_scrolls_top_flush() {
        // row 2: top = 80; view_offset = 160 -> offset = 80
        assert_eq!(scroll_offset_for_row(2, 38.0, 2.0, 160.0, 300.0), Some(80.0));
    }

    #[test]
    fn deep_row_uses_exact_stride() {
        // row 500: stride 40 -> top = 20000, bottom = 20038; view [0, 400] -> 19638
        assert_eq!(scroll_offset_for_row(500, 38.0, 2.0, 0.0, 400.0), Some(19_638.0));
    }
}
