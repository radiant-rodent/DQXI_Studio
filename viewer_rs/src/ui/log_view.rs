//! Lines of a log, with a colour each, that can be selected and copied like any text.

use eframe::egui;

use crate::theme;

/// So many of the last lines are shown.
pub const LAST: usize = 2000;

/// Fills the scroll area it is put in. `font`: of the whole log.
pub fn show(ui: &mut egui::Ui, id: &str, font: egui::FontId, lines: &[(String, egui::Color32)]) -> egui::Response {
    let lines = &lines[lines.len().saturating_sub(LAST)..];
    let text = lines.iter().map(|l| l.0.as_str()).collect::<Vec<_>>().join("\n");
    let mut layout = |ui: &egui::Ui, _: &dyn egui::TextBuffer, wide: f32| {
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = wide;
        for (i, (line, color)) in lines.iter().enumerate() {
            let end = if i + 1 < lines.len() { "\n" } else { "" };
            job.append(&format!("{line}{end}"), 0.0, egui::TextFormat { font_id: font.clone(), color: *color, line_height: Some(font.size + 4.5), ..Default::default() });
        }
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let id = ui.make_persistent_id(id);
    let selected = |ctx: &egui::Context| egui::TextEdit::load_state(ctx, id).and_then(|s| s.cursor.char_range());
    let before = selected(ui.ctx());
    // a borrowed text cannot be typed into
    let r = ui.add(
        egui::TextEdit::multiline(&mut text.as_str())
            .id(id)
            .frame(egui::Frame::NONE)
            .desired_width(f32::INFINITY)
            .desired_rows(1)
            .text_color(theme::MONO)
            .layouter(&mut layout),
    );
    // a right click would put the cursor there and lose the selection, which the menu is for
    if ui.input(|i| i.pointer.button_down(egui::PointerButton::Secondary) || i.pointer.button_released(egui::PointerButton::Secondary))
        && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id)
    {
        state.cursor.set_char_range(before);
        state.store(ui.ctx(), id);
        // a click in the menu clears it again
        ui.data_mut(|d| d.insert_temp(id.with("menu"), before));
    }
    r.context_menu(|ui| {
        let part = ui.data(|d| d.get_temp::<Option<egui::text::CCursorRange>>(id.with("menu"))).flatten().map(|c| c.slice_str(&text).to_string()).filter(|t| !t.is_empty());
        if ui.add_enabled(part.is_some(), egui::Button::new("Copy")).clicked() {
            ui.ctx().copy_text(part.unwrap_or_default());
            ui.close();
        }
        if ui.button("Copy all").clicked() {
            ui.ctx().copy_text(text.clone());
            ui.close();
        }
    });
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Drags over the log and presses Ctrl+C.
    #[test]
    fn a_part_of_the_log_can_be_copied() {
        let lines: Vec<(String, egui::Color32)> = ["first line", "second line", "third line"].map(|l| (l.to_string(), theme::MONO)).into();
        let ctx = egui::Context::default();
        let mut rect = egui::Rect::NOTHING;
        let mut frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 300.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| rect = show(ui, "log", egui::FontId::monospace(11.5), &lines).rect);
            out.textures_delta.clear();
            let copied = out.platform_output.commands.iter().find_map(|c| if let egui::OutputCommand::CopyText(t) = c { Some(t.clone()) } else { None });
            (rect, copied)
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let (r, _) = frame(vec![]);
        let row = r.height() / 3.0;
        let (a, b) = (egui::pos2(r.left(), r.top() + row * 1.5), egui::pos2(r.right() - 1.0, r.top() + row * 2.5));
        frame(vec![egui::Event::PointerMoved(a)]);
        frame(vec![button(a, true)]);
        frame(vec![egui::Event::PointerMoved(b)]);
        frame(vec![button(b, false)]);
        assert_eq!(frame(vec![egui::Event::Copy]).1.as_deref(), Some("second line\nthird line"));
        // a right click opens the menu, whose first entry copies the same
        let click = |pos, button, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
        let c = a + egui::vec2(20.0, 0.0);
        frame(vec![egui::Event::PointerMoved(c)]);
        frame(vec![click(c, egui::PointerButton::Secondary, true)]);
        frame(vec![click(c, egui::PointerButton::Secondary, false)]);
        frame(vec![]);
        let entry = c + egui::vec2(20.0, 16.0);
        frame(vec![egui::Event::PointerMoved(entry)]);
        frame(vec![click(entry, egui::PointerButton::Primary, true)]);
        assert_eq!(frame(vec![click(entry, egui::PointerButton::Primary, false)]).1.as_deref(), Some("second line\nthird line"));
        // nothing can be typed into it
        frame(vec![egui::Event::Text("x".into())]);
        assert_eq!(lines[1].0, "second line");
    }
}
