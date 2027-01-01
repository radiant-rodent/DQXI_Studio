//! The window that shows what the mod changes in the game's code and in scripts, line by line.

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use dqxi_decomp::project::{Project, Shared, Which};
use dqxi_formats::mod_diff::{self, Diff, Line, Mark, Parts, Row};
use eframe::egui;

use crate::app::ViewerApp;
use crate::theme;
use crate::ui::text_select::{List, Selection};
use crate::ui::window::AppWindow;
use crate::ui::{Lang, syntax, widgets};

/// What to look at.
#[derive(Clone, Debug, PartialEq)]
pub enum Of {
    /// the function at this address, or the first change
    Program(Option<u32>),
    /// pack and part
    Script(String, String),
}

#[derive(Default)]
pub struct CodeChanges {
    pub open: bool,
    of: Option<Of>,
    list: Vec<Diff>,
    at: usize,
    /// also the lines that are the same
    whole: bool,
    /// one list with - and + instead of before and after next to each other
    mixed: bool,
    rows: Vec<Row>,
    pairs: Vec<Pair>,
    /// what to highlight in each line
    parts: Vec<Parts>,
    /// characters of the longest line
    widest: usize,
    top: bool,
    job: Option<Receiver<Result<Vec<Diff>, String>>>,
    error: String,
    /// instructions instead of C
    assembly: bool,
    /// makes the C; the one of Engine Code when that is open
    project: Option<Arc<Project>>,
    /// the C of the function that is shown, once it is made
    c: Option<Result<Diff, String>>,
    c_job: Option<(std::time::Instant, Receiver<Result<Diff, String>>)>,
}

/// What the mod changes in a function, in C. `new`: it was not there before.
pub fn in_c(project: &Project, at: u32, name: &str, new: bool) -> Result<Diff, String> {
    let was = if new { "".into() } else { project.wait(Which::Before, at)? };
    Ok(mod_diff::texts(name, &was, &same_order(&was, &project.wait(Which::Now, at)?)))
}

/// `now` with its variables declared in the order `was` has them: the decompiler's order means nothing.
pub(super) fn same_order(was: &str, now: &str) -> String {
    let part = |t: &str| {
        let from = t.find("\n{\n")? + 3;
        let mut to = from;
        for l in t[from..].split_inclusive('\n') {
            let declares = l.trim_end().ends_with(';') && !l.contains(['=', '(', '>']) && !l.trim_start().starts_with("return") && l.trim().contains(' ');
            if !declares {
                break;
            }
            to += l.len();
        }
        Some(from..to)
    };
    let (Some(a), Some(b)) = (part(was), part(now)) else { return now.to_string() };
    let old: std::collections::HashMap<&str, usize> = was[a].lines().enumerate().map(|(i, l)| (l, i)).collect();
    let mut lines: Vec<&str> = now[b.clone()].lines().collect();
    lines.sort_by_key(|l| old.get(l).copied().unwrap_or(usize::MAX));
    format!("{}{}{}", &now[..b.start], lines.iter().map(|l| format!("{l}\n")).collect::<String>(), &now[b.end..])
}

const AROUND: usize = 3;

/// What stands in one row when before and after are next to each other: numbers of lines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Pair {
    Lines(Option<usize>, Option<usize>),
    Gap(usize),
}

/// The lines that are gone next to the new ones in their place.
pub(super) fn pairs(d: &Diff, rows: &[Row]) -> Vec<Pair> {
    let mut out: Vec<Pair> = Vec::new();
    let (mut gone, mut new): (Vec<usize>, Vec<usize>) = Default::default();
    for row in rows {
        let same = match row {
            Row::Gap(n) => Pair::Gap(*n),
            Row::Line(i) => match d.lines[*i].mark {
                Mark::Same => Pair::Lines(Some(*i), Some(*i)),
                Mark::Gone => {
                    gone.push(*i);
                    continue;
                }
                Mark::New => {
                    new.push(*i);
                    continue;
                }
            },
        };
        block(d, &mut gone, &mut new, &mut out);
        out.push(same);
    }
    block(d, &mut gone, &mut new, &mut out);
    out
}

/// One changed place: lines that are nearly the same stand next to each other, the others fill the rows between them.
fn block(d: &Diff, gone: &mut Vec<usize>, new: &mut Vec<usize>, out: &mut Vec<Pair>) {
    let (a, b) = (std::mem::take(gone), std::mem::take(new));
    let (n, m) = (a.len(), b.len());
    let mut partners = Vec::new();
    // instructions belong together by their address, which their order is already
    if d.place.is_none() && n * m <= 40_000 {
        let alike: Vec<f32> = a.iter().flat_map(|i| b.iter().map(|j| mod_diff::alike(&d.lines[*i].text, &d.lines[*j].text))).map(|s| if s < mod_diff::ALIKE { 0.0 } else { s }).collect();
        let mut best = vec![0f32; (n + 1) * (m + 1)];
        let at = |i: usize, j: usize| i * (m + 1) + j;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                best[at(i, j)] = best[at(i + 1, j)].max(best[at(i, j + 1)]).max(best[at(i + 1, j + 1)] + alike[i * m + j]);
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            let s = alike[i * m + j];
            if s > 0.0 && best[at(i, j)] == best[at(i + 1, j + 1)] + s {
                partners.push((i, j));
                (i, j) = (i + 1, j + 1);
            } else if best[at(i, j)] == best[at(i + 1, j)] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    let (mut i, mut j) = (0, 0);
    for (x, y) in partners.into_iter().chain([(n, m)]) {
        for k in 0..(x - i).max(y - j) {
            out.push(Pair::Lines(a[i..x].get(k).copied(), b[j..y].get(k).copied()));
        }
        if x < n && y < m {
            out.push(Pair::Lines(Some(a[x]), Some(b[y])));
        }
        (i, j) = (x + 1, y + 1);
    }
}

/// For each line the parts that its partner does not have.
pub(super) fn parts(d: &Diff, pairs: &[Pair]) -> Vec<Parts> {
    let mut out = vec![Parts::new(); d.lines.len()];
    for p in pairs {
        if let Pair::Lines(Some(i), Some(j)) = p && i != j && let Some((a, b)) = mod_diff::changed_parts(&d.lines[*i].text, &d.lines[*j].text) {
            (out[*i], out[*j]) = (a, b);
        }
    }
    out
}

impl CodeChanges {
    pub fn show(&mut self, root: &Path, of: Of) {
        self.open = true;
        let same = matches!((&self.of, &of), (Some(Of::Program(_)), Of::Program(_))) || self.of.as_ref() == Some(&of);
        if !same {
            self.list.clear();
        }
        self.of = Some(of);
        self.read(root);
    }

    /// The mod was changed.
    pub fn renew(&mut self, root: &Path) {
        if self.open {
            // stay where the reader is
            if let (Some(Of::Program(at)), Some(d)) = (&mut self.of, self.list.get(self.at)) {
                *at = d.place.map(|p| p.0);
            }
            self.read(root);
        } else {
            self.list.clear();
        }
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn making_c(&self) -> bool {
        self.c_job.is_some()
    }

    fn read(&mut self, root: &Path) {
        let (root, Some(of)) = (root.to_path_buf(), self.of.clone()) else { return };
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            _ = tx.send(match of {
                Of::Program(_) => mod_diff::program(&root),
                Of::Script(file, part) => mod_diff::script(&root, &file, &part).map(|d| vec![d]),
            });
        });
        self.job = Some(rx);
    }

    fn poll(&mut self) {
        let got = match self.job.as_ref().map(|j| j.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(Ok(r)) => r,
            Some(Err(TryRecvError::Disconnected)) => Err("It stopped with an error".into()),
        };
        self.job = None;
        (self.list, self.error) = match got {
            Ok(l) => (l, String::new()),
            Err(e) => (Vec::new(), e),
        };
        let want = match &self.of {
            Some(Of::Program(Some(a))) => self.list.iter().position(|d| d.place.is_some_and(|(at, size)| (at..at + size as u32).contains(a))),
            _ => None,
        };
        self.pick(want.unwrap_or(0));
    }

    fn pick(&mut self, at: usize) {
        self.at = at;
        (self.c, self.c_job) = (None, None);
        self.make_c();
        self.fold();
    }

    /// Is this a function, and not just data?
    fn has_c(&self) -> bool {
        self.project.is_some() && self.list.get(self.at).is_some_and(|d| d.function)
    }

    fn make_c(&mut self) {
        if self.assembly || !self.has_c() || self.c.is_some() || self.c_job.is_some() {
            return;
        }
        let (Some(project), Some(d)) = (self.project.clone(), self.list.get(self.at)) else { return };
        let (Some((at, _)), name, new) = (d.place, d.name.clone(), d.added) else { return };
        let (tx, rx) = channel();
        std::thread::spawn(move || _ = tx.send(in_c(&project, at, &name, new)));
        self.c_job = Some((std::time::Instant::now(), rx));
    }

    fn poll_c(&mut self) {
        let got = match self.c_job.as_ref().map(|j| j.1.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(Ok(r)) => r,
            Some(Err(TryRecvError::Disconnected)) => Err("it stopped with an error".into()),
        };
        (self.c, self.c_job) = (Some(got), None);
        self.fold();
    }

    /// The C, when it is wanted and shows a difference.
    fn c_diff(&self) -> Option<&Diff> {
        self.c.as_ref().filter(|_| !self.assembly)?.as_ref().ok().filter(|d| d.gone + d.new > 0)
    }

    fn shown(&self) -> Option<&Diff> {
        self.c_diff().or_else(|| self.list.get(self.at))
    }

    fn fold(&mut self) {
        let Some(d) = self.shown() else {
            self.rows.clear();
            self.pairs.clear();
            return;
        };
        let rows = d.rows(if self.whole { usize::MAX } else { AROUND });
        let (pairs, widest) = (pairs(d, &rows), d.lines.iter().map(|l| l.text.chars().count()).max().unwrap_or(0));
        let parts = parts(d, &pairs);
        (self.rows, self.pairs, self.parts, self.widest) = (rows, pairs, parts, widest);
        self.top = true;
    }

    #[cfg(test)]
    pub fn seen(&self) -> Option<(&Diff, &[Row])> {
        self.shown().map(|d| (d, &self.rows[..]))
    }
}

/// "2 instructions changed", for a list of instructions where every changed one replaces another.
fn overwritten(d: &Diff) -> Option<String> {
    let what = if d.function { "instruction" } else { "value" };
    if d.added {
        return Some(format!("new, {} {what}s", d.lines.len()));
    }
    (d.place.is_some() && d.gone == d.new && d.new > 0).then(|| format!("{} {what}{} changed", d.new, if d.new == 1 { "" } else { "s" }))
}

/// "-1 +2" in their colours
fn counts(ui: &mut egui::Ui, d: &Diff) {
    ui.spacing_mut().item_spacing.x = 6.0;
    // instructions are overwritten in place: the same number on both sides would only be confusing
    if let Some(text) = overwritten(d) {
        ui.add(egui::Label::new(egui::RichText::new(text).color(theme::ACCENT)).selectable(false));
        return;
    }
    ui.label(theme::mono(format!("\u{2212}{}", d.gone)).color(theme::ERR));
    ui.label(theme::mono(format!("+{}", d.new)).color(theme::OK));
}

/// What makes the C: the one of Engine Code when that is open.
pub(super) fn readable(app: &mut ViewerApp) -> Arc<Project> {
    if let Some(p) = app.data.as_deref().and_then(|d| d.code.c.as_ref()).map(|c| c.project.clone()) {
        app.changes.code.project = Some(p);
    }
    let root = &app.dirs.root;
    app.changes.code.project.get_or_insert_with(|| Arc::new(Project::new(root, Shared::load(root), crate::data::code_c::start))).clone()
}

pub fn tick(app: &mut ViewerApp, ctx: &egui::Context) {
    if app.changes.code.open && matches!(app.changes.code.of, Some(Of::Program(_))) {
        readable(app);
    }
    app.changes.code.poll();
    app.changes.code.poll_c();
    if !app.changes.code.open {
        return;
    }
    if app.changes.code.busy() || app.changes.code.c_job.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
    let (mut open, mut function) = (true, None);
    let c = &mut app.changes.code;
    AppWindow::floating("mod_code_changes", "Code changes").size(1240.0, 700.0).min_size(520.0, 300.0).show(ctx, &mut open, |ui| {
        if !c.error.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(format!("The changes cannot be shown: {}", c.error)).color(theme::ERR)).wrap());
            return;
        }
        if c.list.is_empty() {
            ui.label(theme::dim_label(if c.busy() { "Comparing\u{2026}" } else { "The mod changes nothing here any more." }));
            return;
        }
        if c.list.len() > 1 {
            let mut to = None;
            egui::Panel::left("code_changes_list").resizable(true).default_size(290.0).size_range(160.0..=460.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                egui::ScrollArea::vertical().id_salt("code_changes_list").auto_shrink([false, false]).show_rows(ui, 44.0, c.list.len(), |ui, range| {
                    for i in range {
                        let d = &c.list[i];
                        let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 44.0), egui::Sense::click());
                        let fill = if i == c.at { theme::BG_SELECT } else if r.hovered() { theme::BG_HOVER } else { egui::Color32::TRANSPARENT };
                        ui.painter().rect_filled(rect, 4.0, fill);
                        ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(8.0, 4.0))), |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.spacing_mut().interact_size.y = 0.0;
                            ui.add(egui::Label::new(egui::RichText::new(&d.name).color(theme::TEXT)).truncate().selectable(false));
                            ui.horizontal(|ui| {
                                ui.add(egui::Label::new(theme::faint_label(d.place.map_or(String::new(), |p| format!("0x{:08X}", p.0)))).selectable(false));
                                counts(ui, d);
                            });
                        });
                        if r.on_hover_text(&d.name).clicked() {
                            to = Some(i);
                        }
                    }
                });
            });
            if let Some(i) = to {
                c.pick(i);
            }
        }
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(egui::Margin { left: 8, ..Default::default() })).show(ui, |ui| {
            let d = &c.list[c.at];
            let (mut whole, mut assembly, mut side) = (c.whole, c.assembly, !c.mixed);
            let (has_c, in_c) = (c.has_c(), c.c_diff().is_some());
            let shown = c.shown().unwrap_or(d);
            ui.horizontal(|ui| {
                ui.label(theme::heading(&d.name));
                counts(ui, shown);
                if let Some((_, size)) = d.place {
                    ui.label(theme::faint_label(format!("{size} bytes")));
                }
            });
            ui.horizontal(|ui| {
                if has_c {
                    ui.selectable_value(&mut assembly, false, "C").on_hover_text("The function as readable source, before and with the mod");
                    ui.selectable_value(&mut assembly, true, "Assembly").on_hover_text("The instructions that are different");
                    ui.separator();
                }
                let what = if d.place.is_some() { "Show unchanged lines too" } else { "Show the whole script" };
                ui.checkbox(&mut whole, what);
                ui.checkbox(&mut side, "Side by side");
                if widgets::btn_small(ui, "Copy").on_hover_text("Copies what is shown, in the format of git diff").clicked() {
                    ui.ctx().copy_text(shown.text(&c.rows));
                }
                if let Some((at, _)) = d.place && widgets::btn_small(ui, "Open in Engine Code").on_hover_text("The function as the mod has it, with its readable source, where it is used, and an editor").clicked() {
                    function = Some(at);
                }
            });
            if let Some(old) = &d.instead_of {
                ui.label(theme::dim_label(format!("The mod put this function where the game had {old}. What was there before has nothing to do with it, so it is not shown here.")));
            }
            if has_c && !c.assembly {
                match (&c.c, &c.c_job) {
                    (None, Some((since, _))) if since.elapsed().as_millis() > 250 => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(theme::dim_label("Turning the function into C\u{2026} These are its instructions meanwhile."));
                        });
                    }
                    (Some(Err(e)), _) => _ = ui.label(theme::dim_label(format!("There is no C of this function: {e}. These are its instructions."))),
                    (Some(Ok(_)), _) if !in_c => _ = ui.label(theme::dim_label("The C is the same before and with the mod. Only these instructions are different.")),
                    _ => {}
                }
            }
            ui.add_space(4.0);
            let lang = if in_c { Lang::C } else if d.place.is_some() { Lang::Asm } else { Lang::Nut };
            let top = c.top;
            if !side { lines(ui, shown, &c.rows, &c.parts, lang, c.widest, top) } else { beside(ui, shown, &c.pairs, &c.parts, lang, c.widest, top) }
            (c.top, c.mixed) = (false, !side);
            if (whole, assembly) != (c.whole, c.assembly) {
                (c.whole, c.assembly) = (whole, assembly);
                c.make_c();
                c.fold();
            }
        });
    });
    c.open = open;
    if let Some(at) = function {
        app.open_code_as_changed(at);
        app.changes.open = false;
        app.changes.code.open = false;
    }
}

/// Sizes and drawing that both views share.
struct Paper {
    font: egui::FontId,
    wide: f32,
    high: f32,
    digits: f32,
    lang: Lang,
}

impl Paper {
    fn new(ui: &egui::Ui, d: &Diff, lang: Lang) -> Paper {
        let font = egui::FontId::monospace(12.0);
        let (wide, high) = ui.fonts_mut(|f| (f.glyph_width(&font, '0'), f.row_height(&font) + 3.0));
        Paper { font, wide, high, digits: d.lines.iter().map(|l| l.at.len()).max().unwrap_or(0) as f32, lang }
    }

    /// Where the code begins.
    fn code_x(&self) -> f32 {
        (self.digits + 4.0) * self.wide
    }

    fn area(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
        egui::Frame::new().fill(theme::BG_INPUT).stroke(egui::Stroke::new(1.0, theme::BORDER)).corner_radius(4.0).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            add(ui);
        });
    }

    fn put(&self, p: &egui::Painter, rect: egui::Rect, x: f32, text: &str, color: egui::Color32) {
        p.text(egui::pos2(rect.left() + x, rect.center().y), egui::Align2::LEFT_CENTER, text, self.font.clone(), color);
    }

    fn gap(&self, p: &egui::Painter, rect: egui::Rect, n: usize) {
        p.rect_filled(rect, 0.0, theme::BG_RAISED);
        self.put(p, rect, self.code_x(), &format!("\u{2026} {n} unchanged line{}", if n == 1 { "" } else { "s" }), theme::TEXT_FAINT);
    }

    /// `false` when the line is longer than the space for it.
    /// `x`: how far the code is scrolled to the side.
    fn line(&self, ui: &egui::Ui, rect: egui::Rect, l: &Line, at: &str, parts: &Parts, x: f32) -> bool {
        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let strong = if l.mark == Mark::Gone { theme::ERR } else { theme::OK }.gamma_multiply(0.5);
        let sign = match l.mark {
            Mark::Same => None,
            Mark::Gone => Some(("\u{2212}", theme::ERR)),
            Mark::New => Some(("+", theme::OK)),
        };
        if let Some((s, color)) = sign {
            p.rect_filled(rect, 0.0, color.gamma_multiply(0.14));
            self.put(&p, rect, (self.digits + 2.0) * self.wide, s, color);
        }
        self.put(&p, rect, self.wide * 0.5, at, theme::TEXT_FAINT);
        let mut job = egui::text::LayoutJob::default();
        // a piece of one colour, split where a highlight begins or ends
        let mut add = |from: usize, to: usize, color: egui::Color32| {
            let mut at = from;
            while at < to {
                let part = parts.iter().find(|r| r.end > at);
                let (end, inside) = match part {
                    Some(r) if r.start <= at => (r.end.min(to), true),
                    Some(r) => (r.start.min(to), false),
                    None => (to, false),
                };
                let (color, background) = if inside { (egui::Color32::WHITE, strong) } else { (color, egui::Color32::TRANSPARENT) };
                job.append(&l.text[at..end], 0.0, egui::TextFormat { font_id: self.font.clone(), color, background, ..Default::default() });
                at = end;
            }
        };
        let mut from = 0;
        for t in syntax::tokenize(&l.text, self.lang) {
            add(from, t.start, theme::MONO);
            add(t.start, t.end, syntax::color(t.kind));
            from = t.end;
        }
        add(from, l.text.len(), theme::MONO);
        let g = ui.fonts_mut(|f| f.layout_job(job));
        let size = g.size();
        let left = rect.left() + self.code_x();
        p.with_clip_rect(p.clip_rect().intersect(egui::Rect::everything_right_of(left))).galley(egui::pos2(left - x, rect.center().y - size.y / 2.0), g, theme::MONO);
        self.code_x() + size.x <= rect.width()
    }
}

/// One list, like `git diff` shows it.
pub(super) fn lines(ui: &mut egui::Ui, d: &Diff, rows: &[Row], parts: &[Parts], lang: Lang, widest: usize, top: bool) {
    let paper = Paper::new(ui, d, lang);
    Paper::area(ui, |ui| {
        let mut area = egui::ScrollArea::both().id_salt("code_changes").auto_shrink([false, false]);
        if top {
            area = area.scroll_offset(egui::Vec2::ZERO);
        }
        area.show_rows(ui, paper.high, rows.len(), |ui, range| {
            let width = ui.available_width().max(paper.code_x() + (widest as f32 + 2.0) * paper.wide);
            for row in &rows[range] {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(width, paper.high), egui::Sense::hover());
                match row {
                    Row::Gap(n) => paper.gap(ui.painter(), rect, *n),
                    Row::Line(i) => _ = paper.line(ui, rect, &d.lines[*i], &d.lines[*i].at, &parts[*i], 0.0),
                }
            }
        });
    });
}

/// How many characters to the right the first highlight ends, so that it can be scrolled to.
fn first_part(d: &Diff, pairs: &[Pair], parts: &[Parts]) -> Option<usize> {
    let end = |i: &Option<usize>| i.and_then(|i| parts[i].first().map(|r| d.lines[i].text[..r.end].chars().count()));
    pairs.iter().find_map(|p| match p {
        Pair::Lines(a, b) => end(a).max(end(b)),
        Pair::Gap(_) => None,
    })
}

/// Before on the left, after on the right.
fn beside(ui: &mut egui::Ui, d: &Diff, pairs: &[Pair], parts: &[Parts], lang: Lang, widest: usize, top: bool) {
    beside_named(ui, d, pairs, parts, lang, widest, top, ["Before", "With the mod"], &mut None);
}

/// With names for both sides, and text that can be selected (as list 1).
#[allow(clippy::too_many_arguments)]
pub(super) fn beside_named(ui: &mut egui::Ui, d: &Diff, pairs: &[Pair], parts: &[Parts], lang: Lang, widest: usize, top: bool, names: [&str; 2], sel: &mut Option<Selection>) {
    let paper = Paper::new(ui, d, lang);
    Paper::area(ui, |ui| {
        let halves = |rect: egui::Rect| rect.split_left_right_at_fraction(0.5);
        let (head, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), paper.high + 2.0), egui::Sense::hover());
        let (a, b) = halves(head);
        paper.put(ui.painter(), a, paper.wide * 0.5, names[0], theme::TEXT_DIM);
        paper.put(ui.painter(), b, paper.wide * 1.5, names[1], theme::TEXT_DIM);
        // one bar at the bottom moves the code of both sides
        let half = ui.available_width() / 2.0;
        let over = (paper.code_x() + (widest as f32 + 3.0) * paper.wide - half).max(0.0);
        let bar = if over > 0.0 { 14.0 } else { 0.0 };
        let id = egui::Id::unique("code_changes_side_at");
        let mut x = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
        if top {
            x = first_part(d, pairs, parts).map_or(0.0, |n| paper.code_x() + (n as f32 + 2.0) * paper.wide - half);
        } else if ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
            x -= ui.input(|i| i.smooth_scroll_delta().x);
        }
        x = x.clamp(0.0, over);
        let mut area = egui::ScrollArea::vertical().id_salt("code_changes_beside").auto_shrink([false, false]).max_height(ui.available_height() - bar);
        if top {
            area = area.vertical_scroll_offset(0.0);
        }
        area.show_rows(ui, paper.high, pairs.len(), |ui, range| {
            let (a, mut b) = halves(ui.max_rect());
            b.min.x += paper.wide;
            let columns = [a, b].map(|r| (r.left() + paper.code_x() - x, egui::Rangef::new(r.left() + paper.code_x(), r.right())));
            let list = List { id: 1, rows: pairs.len(), high: paper.high, top: ui.max_rect().top() - range.start as f32 * paper.high, font: paper.font.clone(), columns: &columns };
            let touch = ui.interact(ui.clip_rect(), egui::Id::unique("merge_c_select"), egui::Sense::click_and_drag());
            list.input(ui, &touch, sel, |c, row| match pairs.get(row)? {
                Pair::Lines(l, r) => (if c == 0 { *l } else { *r }).map(|i| d.lines[i].text.as_str().into()),
                Pair::Gap(_) => None,
            });
            for (nr, row) in range.clone().zip(&pairs[range]) {
                let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), paper.high), egui::Sense::hover());
                let (a, mut b) = halves(rect);
                b.min.x += paper.wide;
                let (left, right) = match row {
                    Pair::Gap(n) => {
                        paper.gap(ui.painter(), rect, *n);
                        continue;
                    }
                    Pair::Lines(l, r) => (l, r),
                };
                for (i, side, old) in [(left, a, true), (right, b, false)] {
                    let at = |l: &'_ Line| if old { l.was_at.clone() } else { l.at.clone() };
                    match i {
                        Some(i) if !paper.line(ui, side, &d.lines[*i], &at(&d.lines[*i]), &parts[*i], x) && r.hover_pos().is_some_and(|p| side.contains(p)) => {
                            r.clone().on_hover_text(theme::mono(d.lines[*i].text.trim_start()));
                        }
                        Some(_) => {}
                        None => _ = ui.painter().rect_filled(side, 0.0, theme::BG_PANEL),
                    }
                    if let Some(i) = i {
                        let seen = egui::Rect::from_x_y_ranges(side.left() + paper.code_x()..=side.right(), side.y_range());
                        list.paint(ui, sel.as_ref(), u8::from(!old), nr, seen, &d.lines[*i].text);
                    }
                }
            }
        });
        if over > 0.0 {
            let (track, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), bar), egui::Sense::click_and_drag());
            let track = track.shrink2(egui::vec2(0.0, 3.0));
            let long = (track.width() * half / (half + over)).max(40.0);
            let way = (track.width() - long).max(1.0);
            if r.dragged() {
                x = (x + r.drag_delta().x * over / way).clamp(0.0, over);
            } else if let Some(p) = r.interact_pointer_pos().filter(|_| r.clicked()) {
                x = ((p.x - track.left() - long / 2.0) * over / way).clamp(0.0, over);
            }
            ui.painter().rect_filled(track, 4.0, theme::BG_RAISED);
            let handle = egui::Rect::from_min_size(egui::pos2(track.left() + way * x / over, track.top()), egui::vec2(long, track.height()));
            ui.painter().rect_filled(handle, 4.0, if r.hovered() || r.dragged() { theme::TEXT_DIM } else { theme::TEXT_FAINT });
        }
        ui.data_mut(|d| d.insert_temp(id, x));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_order_of_variables_is_no_change() {
        let was = "void f(void)\n{\n  int a;\n  u32 *b;\n  u8 c [4];\n  \n  a = 1;\n}\n";
        let now = "void f(void)\n{\n  u8 c [4];\n  int n;\n  int a;\n  u32 *b;\n  \n  a = 2;\n}\n";
        assert_eq!(same_order(was, now), was.replace("[4];\n", "[4];\n  int n;\n").replace("a = 1", "a = 2"));
        assert_eq!(same_order("", now), now);
    }

    #[test]
    fn new_lines_stand_next_to_the_ones_they_replace() {
        let d = mod_diff::texts("t", "a\nb\nc\nd\ne", "a\nx\ny\nc\ne\nz");
        let l = |i| Some(i);
        // lines: a -b +x +y c -d e +z
        assert_eq!(
            pairs(&d, &d.rows(usize::MAX)),
            [Pair::Lines(l(0), l(0)), Pair::Lines(l(1), l(2)), Pair::Lines(None, l(3)), Pair::Lines(l(4), l(4)), Pair::Lines(l(5), None), Pair::Lines(l(6), l(6)), Pair::Lines(None, l(7))]
        );
        // the lines that belong together stand next to each other, whatever is added before them
        let d = mod_diff::texts("t", "call(a, 1);", "int n;\ncall(a, 2);");
        assert_eq!(pairs(&d, &d.rows(3)), [Pair::Lines(None, l(1)), Pair::Lines(l(0), l(2))]);
        assert_eq!(parts(&d, &pairs(&d, &d.rows(3))), [vec![8..9], vec![], vec![8..9]]);
        let long = mod_diff::texts("t", "1\n2\n3\n4\n5\n6\n7", "1\n2\n3\n4\n5\n6\n8");
        assert_eq!(pairs(&long, &long.rows(1)), [Pair::Gap(5), Pair::Lines(l(5), l(5)), Pair::Lines(l(6), l(7))]);
    }
}
