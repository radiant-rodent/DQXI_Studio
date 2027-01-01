//! Selecting text with the mouse in lists of code that are drawn line by line: drag, Shift+click, double click, Ctrl+A
//! and Ctrl+C. Each list has columns, and a selection stays in the one where it began.

use eframe::egui;

use crate::theme;

/// Row, and character in it.
pub type Place = (usize, usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    /// which list, when a window has several
    pub list: u8,
    pub column: u8,
    from: Place,
    to: Place,
}

impl Selection {
    pub fn new(list: u8, column: u8, from: Place, to: Place) -> Selection {
        Selection { list, column, from, to }
    }

    pub fn ends(&self) -> (Place, Place) {
        (self.from.min(self.to), self.from.max(self.to))
    }

    pub fn is_empty(&self) -> bool {
        self.from == self.to
    }

    pub fn rows(&self) -> std::ops::RangeInclusive<usize> {
        let (a, b) = self.ends();
        a.0..=b.0
    }

    /// The selected characters of a row with so many of them.
    pub fn part(&self, row: usize, long: usize) -> Option<(usize, usize)> {
        let (a, b) = self.ends();
        if self.is_empty() || !(a.0..=b.0).contains(&row) {
            return None;
        }
        let from = if row == a.0 { a.1.min(long) } else { 0 };
        let to = if row == b.0 { b.1.min(long) } else { long };
        Some((from, to))
    }

    /// `of`: the text of a row; rows without one are left out.
    pub fn text<'a>(&self, of: impl Fn(u8, usize) -> Option<std::borrow::Cow<'a, str>>) -> String {
        let mut out: Vec<String> = Vec::new();
        for row in self.rows() {
            if let Some(t) = of(self.column, row)
                && let Some((a, b)) = self.part(row, t.chars().count())
            {
                out.push(t.chars().skip(a).take(b - a).collect());
            }
        }
        out.join("\n")
    }
}

/// What a list tells about itself each frame.
pub struct List<'a> {
    pub id: u8,
    pub rows: usize,
    pub high: f32,
    /// where row 0 begins on the screen
    pub top: f32,
    pub font: egui::FontId,
    /// where the text of each column begins, and the column itself
    pub columns: &'a [(f32, egui::Rangef)],
}

impl List<'_> {
    pub fn row(&self, y: f32) -> usize {
        (((y - self.top) / self.high).floor().max(0.0) as usize).min(self.rows.saturating_sub(1))
    }

    pub fn column(&self, x: f32) -> Option<u8> {
        self.columns.iter().position(|(_, r)| r.contains(x)).map(|c| c as u8)
    }

    fn place<'a>(&self, ui: &egui::Ui, column: u8, at: egui::Pos2, of: &impl Fn(u8, usize) -> Option<std::borrow::Cow<'a, str>>) -> Place {
        let row = self.row(at.y);
        let text = of(column, row).unwrap_or_default();
        let g = ui.fonts_mut(|f| f.layout_no_wrap(text.into_owned(), self.font.clone(), theme::TEXT));
        (row, g.cursor_from_pos(egui::vec2(at.x - self.columns[usize::from(column)].0, g.size().y / 2.0)).index.0)
    }

    /// Mouse and keyboard. `r` covers the visible part of the list. Call it where the list scrolls.
    pub fn input<'a>(&self, ui: &egui::Ui, r: &egui::Response, sel: &mut Option<Selection>, of: impl Fn(u8, usize) -> Option<std::borrow::Cow<'a, str>>) {
        let (pressed, shift, pos) = ui.input(|i| (i.pointer.primary_pressed(), i.modifiers.shift, i.pointer.interact_pos()));
        if let Some(pos) = pos.filter(|_| r.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down())) {
            if pressed {
                let old = sel.filter(|s| shift && s.list == self.id);
                match (old, self.column(pos.x)) {
                    (Some(s), _) => *sel = Some(Selection { to: self.place(ui, s.column, pos, &of), ..s }),
                    (None, Some(c)) => {
                        let at = self.place(ui, c, pos, &of);
                        *sel = Some(Selection::new(self.id, c, at, at));
                    }
                    (None, None) => *sel = None,
                }
            } else if let Some(s) = sel.as_mut().filter(|s| s.list == self.id) {
                s.to = self.place(ui, s.column, pos, &of);
                // past the edge: go on there
                let seen = ui.clip_rect();
                let over = (pos.y - seen.bottom()).max(0.0) - (seen.top() - pos.y).max(0.0);
                if over != 0.0 {
                    ui.scroll_with_delta(egui::vec2(0.0, -over.clamp(-30.0, 30.0)));
                    ui.ctx().request_repaint();
                }
            }
        }
        if r.double_clicked()
            && let Some(s) = sel.as_mut().filter(|s| s.list == self.id)
        {
            let long = of(s.column, s.to.0).map_or(0, |t| t.chars().count());
            (s.from, s.to) = ((s.to.0, 0), (s.to.0, long));
        }
        if r.hovered() && self.column(ui.input(|i| i.pointer.hover_pos()).unwrap_or_default().x).is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        let Some(s) = sel.as_mut().filter(|s| s.list == self.id && !ui.ctx().text_edit_focused()) else { return };
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)) {
            let last = self.rows.saturating_sub(1);
            (s.from, s.to) = ((0, 0), (last, of(s.column, last).map_or(0, |t| t.chars().count())));
        }
        if !s.is_empty() && ui.input(|i| i.events.contains(&egui::Event::Copy)) {
            ui.ctx().copy_text(s.text(&of));
        }
    }

    /// The selected part of a row, drawn over its text.
    pub fn paint(&self, ui: &egui::Ui, sel: Option<&Selection>, column: u8, row: usize, rect: egui::Rect, text: &str) {
        let Some((a, b)) = sel.filter(|s| s.list == self.id && s.column == column).and_then(|s| s.part(row, text.chars().count())) else { return };
        let g = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), self.font.clone(), theme::TEXT));
        let x = |c: usize| self.columns[usize::from(column)].0 + g.pos_from_cursor(egui::text::CCursor::new(c)).min.x;
        // an empty line in the middle can be seen too
        let part = egui::Rect::from_x_y_ranges(x(a)..=x(b).max(x(a) + 4.0), rect.y_range());
        ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).rect_filled(part, 0.0, theme::INFO.gamma_multiply(0.32));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_of_a_selection() {
        let rows = ["one", "", "thr\u{e9}e", "four"];
        let of = |_: u8, r: usize| (r != 1).then(|| rows[r].into());
        // dragged upwards
        let s = Selection::new(0, 0, (3, 2), (0, 1));
        assert_eq!((s.text(of), s.rows(), s.part(3, 4)), ("ne\nthr\u{e9}e\nfo".to_string(), 0..=3, Some((0, 2))));
        assert_eq!(Selection::new(0, 0, (2, 3), (2, 5)).text(of), "\u{e9}e");
        assert!(Selection::new(0, 0, (2, 3), (2, 3)).is_empty());
    }
}
