//! The other mod next to yours. First only what has to be decided, in plain words. "Piece by piece" shows all of it like
//! a Git merge: functions and entries on the left, and for the chosen one a table of its lines with your version, theirs
//! and the result, and for code the C of two versions below it. Nothing is written before "Add to my mod".

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use dqxi_decomp::project::{Project, Which};
use dqxi_formats::edits::{Choices, Hunk, Plan, Side};
use dqxi_formats::mod_diff::{self, Diff, Parts};
use eframe::egui;

use crate::theme;
use crate::ui::changes::{count, readable, text, value};
use crate::ui::icons::Icon;
use crate::ui::text_select::{List, Selection};
use crate::ui::{Lang, code_changes, syntax, widgets};

/// Which two versions of the C are shown next to each other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Both,
    Result,
}

const TABS: [(Tab, &str, &str); 2] = [
    (Tab::Both, "Yours and theirs", "Your version of the function on the left, the other mod's on the right"),
    (Tab::Result, "Original and result", "The game's function on the left. On the right, what you have chosen so far; what is not decided counts as yours"),
];

/// What a button asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Add,
    Cancel,
}

/// A piece of C that was asked for: hunk, tab, and for the result the state of the choices.
type Key = (usize, Tab, u64);

struct Shown {
    key: Key,
    diff: Diff,
    pairs: Vec<code_changes::Pair>,
    parts: Vec<Parts>,
    widest: usize,
}

#[derive(Default)]
pub struct MergeView {
    /// piece by piece
    pub details: bool,
    at: usize,
    /// the first function or entry was chosen
    begun: bool,
    /// selected text in the table (list 0) or the C (list 1)
    sel: Option<Selection>,
    edit: Option<Editing>,
    hide_c: bool,
    /// the list scrolls to the entry that is shown; how far it is scrolled
    reveal: bool,
    list_at: f32,
    /// all choices before each step, and the ones that were taken back
    undo: Vec<Choices>,
    redo: Vec<Choices>,
    now: Option<Choices>,
    /// "throw your choices away?"
    leaving: bool,
    pub tab: Tab,
    /// all lines of the C
    whole: bool,
    /// the C, and the list of lines, begin at their first change
    top: bool,
    first: bool,
    /// goes up with every choice
    choices: u64,
    changed: Option<Instant>,
    c: Option<Result<Shown, (Key, String)>>,
    job: Option<(Key, Instant, Receiver<Result<Diff, String>>)>,
}

impl MergeView {
    pub fn making_c(&self) -> bool {
        self.job.is_some() || self.changed.is_some()
    }

    /// Shows another function or entry.
    fn go(&mut self, at: usize) {
        (self.at, self.top, self.first, self.reveal) = (at, true, true, true);
        (self.sel, self.edit) = (None, None);
    }

    /// May the window close? With choices that would be lost it asks first.
    pub fn may_leave(&mut self) -> bool {
        let yes = self.undo.is_empty() || self.leaving;
        self.leaving = true;
        yes
    }

    /// One step back or forward, and to the place where something changed.
    pub fn step(&mut self, plan: &mut Plan, back: bool) {
        let Some(to) = (if back { &mut self.undo } else { &mut self.redo }).pop() else { return };
        let was = plan.hunks.clone();
        let from = plan.choices();
        plan.restore(&to);
        if back { self.redo.push(from) } else { self.undo.push(from) }
        self.now = Some(to);
        let other = |i: &usize| plan.hunks[*i].lines != was[*i].lines && !repeats(&plan.hunks[*i]);
        if !other(&self.at)
            && let Some(i) = (0..was.len()).find(other)
        {
            self.go(i);
        }
        self.edit = None;
        self.touched();
    }

    /// Ctrl+Z and Ctrl+Y, and what was chosen since the last frame becomes a step.
    fn keys(&mut self, ui: &egui::Ui, plan: &mut Plan) {
        if ui.ctx().text_edit_focused() {
            return;
        }
        let key = |m: egui::Modifiers, k| ui.input_mut(|i| i.consume_key(m, k));
        let again = key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z) || key(egui::Modifiers::COMMAND, egui::Key::Y);
        if again || key(egui::Modifiers::COMMAND, egui::Key::Z) {
            self.step(plan, !again);
        }
    }

    pub fn remember(&mut self, plan: &Plan) {
        let now = plan.choices();
        if let Some(was) = self.now.take().filter(|w| *w != now) {
            self.undo.push(was);
            self.redo.clear();
            self.leaving = false;
        }
        self.now = Some(now);
    }

    fn touched(&mut self) {
        self.choices += 1;
        self.changed = Some(Instant::now());
    }

    fn fold(&mut self) {
        if let Some(Ok(s)) = &mut self.c {
            // what is the same everywhere is shown whole
            let whole = self.whole || s.diff.gone + s.diff.new == 0;
            s.pairs = code_changes::pairs(&s.diff, &s.diff.rows(if whole { usize::MAX } else { 6 }));
            self.sel = self.sel.filter(|s| s.list == 0);
        }
    }

    /// Fetches the C that is wanted, on a thread.
    fn poll(&mut self, ctx: &egui::Context, plan: &Plan, project: &Arc<Project>, root: &Path) {
        if let Some((key, _, rx)) = &self.job {
            let key = *key;
            let got = match rx.try_recv() {
                Err(TryRecvError::Empty) => None,
                Ok(r) => Some(r),
                Err(TryRecvError::Disconnected) => Some(Err("it stopped with an error".into())),
            };
            if let Some(got) = got {
                self.job = None;
                // the same function after another choice: stay where the reader is
                self.top = !matches!(&self.c, Some(Ok(s)) if (s.key.0, s.key.1) == (key.0, key.1));
                self.c = Some(got.map_err(|e| (key, e)).map(|diff| {
                    let pairs = code_changes::pairs(&diff, &diff.rows(usize::MAX));
                    let widest = diff.lines.iter().map(|l| l.text.chars().count()).max().unwrap_or(0);
                    Shown { key, parts: code_changes::parts(&diff, &pairs), pairs: Vec::new(), widest, diff }
                }));
                self.fold();
            }
        }
        // several clicks in a row are one change
        if self.changed.is_some_and(|t| t.elapsed() >= Duration::from_millis(350)) {
            self.changed = None;
        }
        let want = (self.at, self.tab, if self.tab == Tab::Result { self.choices } else { 0 });
        let have = self.c.as_ref().map(|c| c.as_ref().map_or_else(|e| e.0, |s| s.key));
        if have != Some(want) && self.job.is_none() && !(self.tab == Tab::Result && self.changed.is_some()) && plan.hunks.get(self.at).is_some_and(|h| h.code) {
            let (tx, rx) = channel();
            let (project, root) = (project.clone(), root.to_path_buf());
            let addresses: Vec<u32> = plan.hunks[self.at].lines.iter().filter_map(|l| l.address).collect();
            // only what this program is made from
            let plan = plan.clone();
            let (at, tab) = (self.at, self.tab);
            std::thread::spawn(move || _ = tx.send(in_c(&project, &root, &plan, at, tab, &addresses)));
            self.job = Some((want, Instant::now(), rx));
        }
        if self.making_c() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}

/// Removes the programs that were only made to look at.
pub fn clean(root: &Path) {
    let _ = std::fs::remove_dir_all(root.join("build/merge"));
}

/// Writes the program when it is not there like this already: the decompiler reads it from a file.
fn put(root: &Path, which: Which, code: &[u8]) -> Result<(), String> {
    let path = dqxi_decomp::project::code_path(root, which);
    if std::fs::read(&path).is_ok_and(|d| d == code) {
        return Ok(());
    }
    std::fs::create_dir_all(root.join("build/merge")).and_then(|()| std::fs::write(&path, code)).map_err(|e| e.to_string())
}

fn in_c(project: &Project, root: &Path, plan: &Plan, at: usize, tab: Tab, addresses: &[u32]) -> Result<Diff, String> {
    let (from, to, code) = match tab {
        Tab::Both => (Which::Now, Which::Theirs, plan.their_code(root)?),
        Tab::Result => (Which::Before, Which::Merged, plan.merged_code(root)?),
    };
    put(root, to, &code)?;
    let [mine, theirs] = &plan.own_code;
    let moved = plan.their_code_now();
    let now = project.around(to, addresses)?;
    let was = project.around(from, addresses).unwrap_or_default();
    let uses_theirs = plan.whose_code() == Some(Side::Theirs) || plan.hunks.get(at).is_some_and(|h| h.taken().1 > 0 && !h.moves());
    let (was, now) = match tab {
        Tab::Both => (mine.in_text(&was), theirs.in_text(&now)),
        Tab::Result if uses_theirs => (was, mine.in_text(&moved.in_text(&now))),
        Tab::Result => (was, mine.in_text(&now)),
    };
    Ok(mod_diff::texts("", &was, &code_changes::same_order(&was, &now)))
}

/// Everything below the file buttons, and what was clicked at the end of it.
pub fn show(ui: &mut egui::Ui, plan: &mut Plan, titles: &BTreeMap<String, String>, view: &mut MergeView, project: Option<&Arc<Project>>, root: &Path) -> Option<Act> {
    if view.now.is_none() {
        view.remember(plan);
    }
    view.keys(ui, plan);
    let act = if view.details { pieces(ui, plan, titles, view, project, root) } else { simple(ui, plan, titles, view) };
    // no C is shown, so none is waited for
    if !view.details || !plan.hunks.get(view.at).is_some_and(|h| h.code) {
        view.changed = None;
    }
    // choices only come from a click or a key
    if ui.input(|i| i.events.iter().any(|e| !matches!(e, egui::Event::PointerMoved(_) | egui::Event::MouseMoved(_) | egui::Event::MouseWheel { .. }))) {
        view.remember(plan);
    }
    act
}

/// Big buttons with what each of them means: (side, title, about).
fn cards(ui: &mut egui::Ui, keep: Option<Side>, list: &[(Side, &str, String)]) -> Option<Side> {
    let mut chosen = None;
    let n = list.len() as f32;
    let wide = (ui.available_width() - 8.0 * (n - 1.0)) / n;
    let galley = |ui: &egui::Ui, t: &str, size: f32, color| ui.fonts_mut(|f| f.layout(t.to_string(), egui::FontId::proportional(size), color, wide - 44.0));
    let texts: Vec<_> = list.iter().map(|(_, title, about)| (galley(ui, title, 14.0, theme::TEXT), galley(ui, about, 12.5, theme::TEXT_DIM))).collect();
    let high = texts.iter().zip(list).map(|((a, b), l)| 18.0 + a.size().y + if l.2.is_empty() { 0.0 } else { b.size().y + 3.0 }).fold(0.0, f32::max);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for ((side, title, _), (a, b)) in list.iter().zip(texts) {
            let on = keep == Some(*side);
            let (rect, r) = ui.allocate_exact_size(egui::vec2(wide, high), egui::Sense::click());
            let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, *title));
            let edge = if on { theme::ACCENT } else if r.hovered() || r.has_focus() { theme::CONTROL_EDGE_HOVER } else { theme::CONTROL_EDGE };
            ui.painter().rect(rect, 6.0, if on { theme::BG_SELECT } else if r.hovered() { theme::BG_HOVER } else { theme::BG_RAISED }, egui::Stroke::new(if on { 1.5 } else { 1.0 }, edge), egui::StrokeKind::Inside);
            let dot = rect.left_top() + egui::vec2(18.0, 9.0 + a.size().y / 2.0);
            ui.painter().circle_stroke(dot, 6.0, egui::Stroke::new(1.5, if on { theme::ACCENT } else { theme::TEXT_DIM }));
            if on {
                ui.painter().circle_filled(dot, 3.0, theme::ACCENT);
            }
            let y = a.size().y;
            ui.painter().galley(rect.left_top() + egui::vec2(34.0, 9.0), a, theme::TEXT);
            ui.painter().galley(rect.left_top() + egui::vec2(34.0, 12.0 + y), b, theme::TEXT_DIM);
            if r.clicked() {
                chosen = Some(*side);
            }
        }
    });
    chosen
}

/// What a value is: the field of the table, or what it is called in a level.
fn field_of(l: &dqxi_formats::edits::Line) -> Option<&str> {
    l.field.as_deref().or(Some(l.what.as_str()).filter(|w| *w == "destination map"))
}

/// A value of the other mod. The number of a new item of theirs is another item here.
fn their_value(plan: &Plan, field: Option<&str>, shown: &str) -> String {
    let space = field.and_then(|f| match f.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches('_') {
        "item" | "reward_item" | "drop_common" | "drop_rare" => Some("item"),
        "monster" | "extra_monster" | "enemy" => Some("monster"),
        "destination map" | "giver_map" | "target_map" => Some("map"),
        _ => None,
    });
    let new = space.zip(shown.parse().ok()).and_then(|(s, n)| plan.their_name(s, n));
    new.map_or_else(|| value(field, shown), str::to_string)
}

/// Without the game's own signs, such as the one for "the".
fn plain(name: &str) -> String {
    name.chars().filter(|c| !('\u{e000}'..='\u{f8ff}').contains(c)).collect()
}

/// "Item: Medicinal herb"
fn thing(h: &Hunk, titles: &BTreeMap<String, String>) -> String {
    let (file, name) = (readable(titles, &h.path), plain(h.name.split(" (entry ").next().unwrap_or("")));
    let kind = h.space.map(|s| capital(dqxi_formats::merge_new::word(s)));
    match kind {
        Some(kind) if h.new => format!("New {}s", kind.to_lowercase()),
        Some(kind) if FIRST.iter().any(|f| h.path.ends_with(f)) => format!("{kind}: {name}"),
        Some(kind) => format!("{kind}: {name} ({})", file.to_lowercase()),
        None if h.new => format!("{file}: {}", h.name.to_lowercase()),
        None if name.is_empty() => file,
        None => format!("{file}: {name}"),
    }
}

/// One of the tables that have a row for the same new entry is enough to ask about it.
fn repeats(h: &Hunk) -> bool {
    h.new && h.space.is_some() && !FIRST.iter().any(|f| h.path.ends_with(f))
}

const FIRST: [&str; 4] = ["syscmn.pack/item.bxon", "gamecmn.pack/enemy_base.bxon", "syscmn.pack/level_map.bxon", "fieldcmn.pack/fixed_drop_param.bxon"];

/// The code of a mod only works as a whole, so it is one decision here.
fn code_choice(ui: &mut egui::Ui, plan: &mut Plan, view: &mut MergeView) {
    ui.label(egui::RichText::new("The game's code").color(theme::TEXT).strong());
    let both = plan.can_move();
    text(ui, if both { "Both mods put code of their own in the same place. Whose code do you want?" } else { "Both mods rewrite the same part of the game's code, so they cannot both work. Whose code do you want?" }, theme::TEXT_DIM);
    ui.add_space(4.0);
    let whose = plan.whose_code();
    let theirs = "Replaces all code changes of your mod. A copy is kept, and everything that is not code stays.";
    let mut list = vec![(Side::Mine, "Keep mine", "Their code is left out. Your mod works as before.".to_string()), (Side::Theirs, "Use theirs", theirs.to_string())];
    if both {
        list.push((Side::Both, "Keep both", "Their code moves to a free place. Test the game afterwards: the two can still get in each other's way.".to_string()));
    }
    if let Some(side) = cards(ui, whose, &list) {
        plan.take_code(side);
        view.touched();
    }
    if whose.is_none() && plan.hunks.iter().filter(|h| h.code).all(|h| h.open() == 0) {
        text(ui, "Now: a mix of both, which you chose piece by piece. It may crash the game.", theme::WARN);
    }
}

fn simple(ui: &mut egui::Ui, plan: &mut Plan, titles: &BTreeMap<String, String>, view: &mut MergeView) -> Option<Act> {
    let code_clash = plan.hunks.iter().any(|h| h.code && h.clashes() > 0);
    let code_left = code_clash && plan.hunks.iter().any(|h| h.code && h.open() > 0);
    let mut asked: Vec<usize> = (0..plan.hunks.len()).filter(|i| !plan.hunks[*i].code && plan.hunks[*i].clashes() > 0 && !repeats(&plan.hunks[*i])).collect();
    // new entries are decided already
    asked.sort_by_key(|i| plan.hunks[*i].new);
    let choices = asked.len() + usize::from(code_clash);
    let left = asked.iter().filter(|i| plan.hunks[**i].open() > 0).count() + usize::from(code_left);
    title(ui, plan);
    if plan.hunks.is_empty() {
        text(ui, "Your mod has all of this already.", theme::OK);
        ui.add_space(8.0);
        return foot(ui, plan, view, 0);
    }
    if choices == 0 {
        text(ui, "It fits together with your mod. There is nothing to decide.", theme::OK);
    } else if !asked.is_empty() {
        let what = if left == 0 { "Everything is decided. You can still change it.".to_string() } else { "Choose what you want for each.".to_string() };
        text(ui, format!("Both mods change {}. {what}", count(choices, "thing")), theme::TEXT);
    }
    ui.add_space(6.0);
    let high = (ui.ctx().content_rect().height() - 380.0).max(160.0);
    egui::ScrollArea::vertical().id_salt("merge_simple").max_height(high).auto_shrink([false, true]).show(ui, |ui| {
        // the scroll bar is drawn over the content
        ui.set_max_width(ui.available_width() - 12.0);
        if code_clash {
            code_choice(ui, plan, view);
            ui.add_space(12.0);
        }
        if asked.len() > 3 {
            ui.horizontal(|ui| {
                ui.label(theme::dim_label("For everything below:"));
                let both = asked.iter().any(|i| plan.hunks[*i].both);
                for (label, side, tip) in [
                    ("Keep mine", Side::Mine, "Leaves out what the other mod changes there"),
                    ("Use theirs", Side::Theirs, "Replaces what your mod changes there"),
                    ("Keep both", Side::Both, "Where both can be in the game, such as items or new levels. The rest stays as it is"),
                ] {
                    if (side != Side::Both || both) && widgets::btn_small(ui, label).on_hover_text(tip).clicked() {
                        asked.iter().for_each(|i| choose(plan, *i, side));
                        view.touched();
                    }
                }
            });
            ui.add_space(6.0);
        }
        // a long list would be slow and nobody reads it: the buttons above and the pieces are for that
        const MOST: usize = 60;
        for i in asked.iter().take(MOST) {
            if let Some(side) = question(ui, plan, &plan.hunks[*i], titles) {
                choose(plan, *i, side);
                view.touched();
            }
            ui.add_space(12.0);
        }
        if asked.iter().any(|i| plan.hunks[*i].new && plan.hunks[*i].lines.iter().any(|l| l.keep == Some(Side::Both))) {
            text(ui, "What is new in their mod gets new numbers here. A save made with their mod would mix things up, so start from one of yours.", theme::TEXT_DIM);
            ui.add_space(12.0);
        }
        if asked.len() > MOST {
            text(ui, format!("There are {} more. Use the buttons above for all of them, or choose piece by piece.", asked.len() - MOST), theme::TEXT_DIM);
        }
        fitting(ui, plan, titles, code_clash);
    });
    ui.add_space(8.0);
    foot(ui, plan, view, left)
}

/// What only the other mod has in it stays as it was chosen, unless the entry comes in a second time.
fn choose(plan: &mut Plan, at: usize, side: Side) {
    let h = &mut plan.hunks[at];
    if h.new || side == Side::Both || h.lines.iter().any(|l| l.keep == Some(Side::Both)) {
        if side != Side::Both || h.both {
            plan.choose(at, side);
        }
        return;
    }
    h.lines.iter_mut().filter(|l| l.clash).for_each(|l| l.choose(side));
}

/// One entry that both mods change. Several values of it are one decision here.
fn question(ui: &mut egui::Ui, plan: &Plan, h: &Hunk, titles: &BTreeMap<String, String>) -> Option<Side> {
    const MOST: usize = 6;
    let lines: Vec<_> = h.lines.iter().filter(|l| l.clash).collect();
    ui.label(egui::RichText::new(thing(h, titles)).color(theme::TEXT).strong());
    let one = lines.len() == 1;
    if let Some(l) = lines.first().filter(|_| one && !h.new) {
        let was = if l.game.is_empty() { String::new() } else { format!("  (original: {})", value(field_of(l), &l.game)) };
        ui.label(theme::dim_label(format!("{}{was}", capital(&l.what))));
    }
    let list = |side: Side| {
        let of = |l: &&dqxi_formats::edits::Line| {
            let t = if side == Side::Mine { &l.mine } else { &l.theirs };
            let t = t.as_ref().unwrap_or(&l.game);
            let v = if side == Side::Mine { value(field_of(l), t) } else { their_value(plan, field_of(l), t) };
            if one { v } else { format!("{}: {v}", capital(&l.what)) }
        };
        let mut out: Vec<String> = lines.iter().take(MOST).map(of).collect();
        if lines.len() > MOST {
            out.push(format!("\u{2026} and {} more", lines.len() - MOST));
        }
        out.join("\n")
    };
    let mut all = vec![(Side::Mine, "Keep mine", list(Side::Mine)), (Side::Theirs, "Use theirs", list(Side::Theirs))];
    let kind = h.space.map_or("entry", dqxi_formats::merge_new::word);
    if h.both {
        let about = if h.new { "All of them are in the game.".to_string() } else { format!("Yours stays, theirs becomes a new {kind}.") };
        all.push((Side::Both, "Keep both", about));
    }
    let keep = lines.first().and_then(|l| l.keep).filter(|k| lines.iter().all(|l| l.keep == Some(*k)));
    let chosen = cards(ui, keep, &all);
    let one_sided = |what: &str| {
        let rest = match h.space {
            Some("map") => "Doors that lead to them go where they lead in the original.",
            Some("chest") => "Chests that used them have what they have in the original, or nothing.",
            _ => "Shops, drops and so on that use them go back to the original.",
        };
        format!("The new {kind}s of {what} are left out. {rest}")
    };
    let note = match (keep, h.new) {
        (Some(Side::Both), false) if h.space == Some("item") => "What their mod puts in shops, drops and chests is theirs. Everywhere else it is yours.".to_string(),
        (Some(Side::Both), false) => "The battles that their mod changes use theirs. Everywhere else it is yours.".to_string(),
        (Some(Side::Mine), true) if h.both => one_sided("the other mod"),
        (Some(Side::Theirs), true) if h.both && h.space == Some("map") => one_sided("your mod") + " A copy of their files is kept.",
        (Some(Side::Theirs), true) if h.both => one_sided("your mod"),
        (None, false) if !lines.is_empty() && lines.iter().all(|l| l.keep.is_some()) => "Some of each, which you chose piece by piece.".to_string(),
        _ => return chosen,
    };
    ui.add_space(2.0);
    text(ui, note, theme::TEXT_DIM);
    chosen
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// What comes in without a question, to be left out one by one.
fn fitting(ui: &mut egui::Ui, plan: &mut Plan, titles: &BTreeMap<String, String>, code_clash: bool) {
    let has_code = !code_clash && plan.hunks.iter().any(|h| h.code);
    let rest: Vec<usize> = (0..plan.hunks.len()).filter(|i| !plan.hunks[*i].code && !repeats(&plan.hunks[*i]) && plan.hunks[*i].lines.iter().any(|l| !l.clash && l.theirs.is_some())).collect();
    let n = rest.len() + usize::from(has_code);
    if n == 0 {
        return;
    }
    let both = has_code && plan.hunks.iter().any(|h| h.code && h.shared());
    egui::CollapsingHeader::new(format!("What it adds to your mod ({n})")).id_salt("merge_fits").default_open(n <= 8).show(ui, |ui| {
        if has_code {
            let mut on = plan.hunks.iter().filter(|h| h.code).any(|h| h.taken().1 > 0);
            if ui.checkbox(&mut on, "Changes to the game's code").changed() {
                for l in plan.hunks.iter_mut().filter(|h| h.code).flat_map(|h| &mut h.lines) {
                    l.choose(if on && l.theirs.is_some() { Side::Theirs } else { Side::Mine });
                }
            }
            if both && on {
                text(ui, "Your mod changes the game's code too, in other places. That can work, but test the game.", theme::WARN);
            }
        }
        for i in rest.iter().take(300) {
            let h = &plan.hunks[*i];
            let mut on = h.lines.iter().any(|l| !l.clash && matches!(l.keep, Some(Side::Theirs | Side::Both)));
            let label = if h.new { format!("{} ({})", thing(h, titles), h.lines[0].theirs.as_deref().unwrap_or("")) } else { thing(h, titles) };
            let r = ui.checkbox(&mut on, label).on_hover_ui(|ui| {
                for l in h.lines.iter().filter(|l| !l.clash && !h.new).take(12) {
                    let now = their_value(plan, field_of(l), l.theirs.as_ref().unwrap_or(&l.game));
                    ui.label(format!("{}: {} \u{2192} {now}", capital(&l.what), value(field_of(l), &l.game)));
                }
            });
            if r.changed() {
                if h.new || h.lines.iter().any(|l| l.keep == Some(Side::Both)) {
                    plan.choose(*i, if on { Side::Theirs } else { Side::Mine });
                    continue;
                }
                plan.hunks[*i].lines.iter_mut().filter(|l| !l.clash).for_each(|l| l.choose(if on { Side::Theirs } else { Side::Mine }));
            }
        }
        if rest.len() > 300 {
            ui.label(theme::faint_label(format!("\u{2026} and {} more", rest.len() - 300)));
        }
    });
}

/// The buttons below both views, and the way to the other one. `left`: what is not decided.
fn foot(ui: &mut egui::Ui, plan: &mut Plan, view: &mut MergeView, left: usize) -> Option<Act> {
    let mut act = None;
    if view.leaving {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Stop the import? Your choices are lost. Your mod stays as it is.").color(theme::TEXT));
            if widgets::btn_danger(ui, "Throw them away").clicked() {
                act = Some(Act::Cancel);
            }
            if widgets::btn(ui, "Keep going").clicked() {
                view.leaving = false;
            }
        });
        return act;
    }
    ui.horizontal(|ui| {
        // their code can also come in by taking mine out
        let nothing = plan.taken().1 == 0 && plan.edited() == 0;
        if ui
            .add_enabled(left == 0 && !nothing, theme::filled_button("Add to my mod", theme::ACCENT))
            .on_hover_text("The files it changes are kept in build/mod_backup")
            .on_disabled_hover_text(if left > 0 { "Choose something everywhere first" } else { "Nothing of the other mod is chosen" })
            .clicked()
        {
            act = Some(Act::Add);
        }
        if widgets::btn(ui, "Cancel import").on_hover_text("Nothing was added yet. Your mod stays as it is").clicked() && view.may_leave() {
            act = Some(Act::Cancel);
        }
        if left > 0 {
            ui.label(egui::RichText::new(format!("{} left", count(left, "decision"))).color(theme::WARN));
        } else if nothing {
            ui.label(theme::dim_label("You keep everything as it is, so there is nothing to add."));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (label, tip) = if view.details { ("Back to the simple view", "Your choices stay") } else { ("Choose piece by piece\u{2026}", "For modders: every changed value and line of code of both mods") };
            if widgets::btn(ui, label).on_hover_text(tip).clicked() {
                view.details = !view.details;
            }
            steps(ui, plan, view);
        });
    });
    act
}

/// Undo and redo. Drawn from the right.
fn steps(ui: &mut egui::Ui, plan: &mut Plan, view: &mut MergeView) {
    if widgets::btn_secondary(ui, "Redo", Some(Icon::Redo), !view.redo.is_empty()).on_hover_text("Ctrl+Y").clicked() {
        view.step(plan, false);
    }
    if widgets::btn_secondary(ui, "Undo", Some(Icon::Undo), !view.undo.is_empty()).on_hover_text("Takes the last choice back (Ctrl+Z)").clicked() {
        view.step(plan, true);
    }
}

/// Name, author and what is wrong with it.
fn title(ui: &mut egui::Ui, plan: &Plan) {
    ui.horizontal(|ui| {
        let name = if plan.name.is_empty() { "This mod" } else { &plan.name };
        ui.label(egui::RichText::new(format!("{name} {}", plan.version).trim()).color(theme::TEXT).size(15.0).strong());
        if !plan.author.is_empty() {
            ui.label(theme::faint_label(format!("by {}", plan.author)));
        }
        if !plan.description.is_empty() {
            ui.add(egui::Label::new(theme::dim_label(plan.description.as_str())).truncate());
        }
    });
    for n in &plan.notes {
        text(ui, n, theme::WARN);
    }
    if !plan.problems.is_empty() {
        text(ui, format!("Left out, because it does not fit: {}", plan.problems.join("; ")), theme::ERR);
    }
}

fn pieces(ui: &mut egui::Ui, plan: &mut Plan, titles: &BTreeMap<String, String>, view: &mut MergeView, project: Option<&Arc<Project>>, root: &Path) -> Option<Act> {
    if view.at >= plan.hunks.len() {
        view.at = 0;
    }
    if !view.begun {
        // what needs a decision comes first
        let first = |f: &dyn Fn(&Hunk) -> bool| plan.hunks.iter().position(|h| f(h) && !repeats(h));
        let at = first(&|h| h.open() > 0).or_else(|| first(&|_| true)).unwrap_or(0);
        view.go(at);
        (view.choices, view.begun) = (1, true);
    }
    let mut act = None;
    let before = view.choices;
    head(ui, plan, view);
    egui::Panel::bottom("merge_foot").show_separator_line(true).frame(egui::Frame::new().inner_margin(egui::Margin { top: 8, ..Default::default() })).show(ui, |ui| {
        let broken = plan.broken_jumps();
        if !broken.is_empty() {
            text(ui, format!("The game will crash like this: {} would jump into code that is left out. Leave the jump out too, or use that code.", list_of(&broken)), theme::ERR);
        } else if plan.hunks.iter().any(|h| h.code && h.taken().0 > h.taken().1 && h.taken().1 > 0 && h.open() == 0) {
            ui.label(theme::faint_label("Some of this mod's code is left out. The rest may need it, so test the game."));
        }
        let left = conflicts(plan).1;
        act = foot(ui, plan, view, left);
    });
    if plan.hunks.is_empty() {
        text(ui, "Your mod has all of it already.", theme::OK);
        return act;
    }
    egui::Panel::left("merge_list").resizable(true).default_size(300.0).size_range(200.0..=520.0).show(ui, |ui| list(ui, plan, titles, view));
    egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(egui::Margin { left: 10, ..Default::default() })).show(ui, |ui| {
        about(ui, plan, titles, view);
        if let Some(project) = project.filter(|_| plan.hunks[view.at].code) {
            if view.hide_c {
                view.changed = None;
                egui::Panel::bottom("merge_c_hidden").show_separator_line(false).show(ui, |ui| c_head(ui, view));
            } else {
                view.poll(ui.ctx(), plan, project, root);
                let high = ui.available_height();
                let frame = egui::Frame::new().inner_margin(egui::Margin { top: 8, ..Default::default() });
                egui::Panel::bottom("merge_c").resizable(true).default_size(high * 0.5).size_range(170.0..=(high - 140.0).max(171.0)).frame(frame).show(ui, |ui| {
                    c_head(ui, view);
                    c_lines(ui, view);
                    // the panel keeps its height, also while there is only one line to show
                    ui.take_available_space();
                });
            }
        }
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(egui::Margin { bottom: 6, ..Default::default() })).show(ui, |ui| table(ui, plan, view));
    });
    if view.choices != before {
        plan.by_piece();
    }
    act
}

/// Places that both mods change, and those that are not decided.
fn conflicts(plan: &Plan) -> (usize, usize) {
    plan.hunks.iter().filter(|h| !repeats(h)).map(Hunk::conflicts).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
}

fn head(ui: &mut egui::Ui, plan: &mut Plan, view: &mut MergeView) {
    title(ui, plan);
    let (all, left) = conflicts(plan);
    ui.horizontal(|ui| {
        if all == 0 {
            ui.label(egui::RichText::new("The mods do not get in each other's way. All of theirs is added unless you leave something out.").color(theme::OK));
            return;
        }
        let said = if left == 0 { format!("Both mods change the same thing in {}. All of them are decided.", count(all, "place")) } else { format!("Both mods change the same thing in {}. {left} to decide.", count(all, "place")) };
        ui.label(egui::RichText::new(said).color(if left == 0 { theme::OK } else { theme::TEXT }));
        if left > 0 && widgets::btn_small(ui, "Next one").on_hover_text("Goes to the next place that is not decided").clicked() {
            let n = plan.hunks.len();
            if let Some(i) = (1..=n).map(|k| (view.at + k) % n).find(|i| plan.hunks[*i].open() > 0 && !repeats(&plan.hunks[*i])) {
                view.go(i);
            }
        }
        ui.separator();
        ui.label(theme::dim_label("For all of them:"));
        for (label, side, tip) in [("Use mine", Side::Mine, "Decides every place for your mod"), ("Use theirs", Side::Theirs, "Decides every place for the other mod")] {
            if widgets::btn_small(ui, label).on_hover_text(tip).clicked() {
                plan.take_all(side);
                view.touched();
            }
        }
        if plan.hunks.iter().any(|h| h.code && h.both && h.clashes() > 0) && widgets::btn_small(ui, "Keep both").on_hover_text("Where the other mod's code can move to a free place. The rest stays as it is").clicked() {
            plan.hunks.iter_mut().filter(|h| h.code && h.both && h.clashes() > 0).for_each(|h| h.take(Side::Both));
            view.touched();
        }
    });
    ui.add_space(4.0);
}

fn list_of(names: &[String]) -> String {
    match names {
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
        [] => String::new(),
    }
}

/// What a function or entry is called here, and what it is. Code that a mod brought along is not the function of the
/// game that was in its place.
fn name_of(h: &Hunk, titles: &BTreeMap<String, String>) -> (String, String) {
    if !h.code {
        return (thing(h, titles), if h.space.is_some() || h.new { String::new() } else { readable(titles, &h.path) });
    }
    let for_what = |side: usize| if h.used_by[side].is_empty() { String::new() } else { format!(" for {}", list_of(&h.used_by[side])) };
    match h.own {
        [false, true] => {
            let mine = if h.lines.iter().any(|l| l.mine.is_some()) { " Your mod changes that function." } else { "" };
            (format!("Their own code{}", for_what(1)), format!("It stands where the game had {}, which their mod gives up.{mine}", h.name))
        }
        [true, false] => (format!("Your own code{}", for_what(0)), format!("It stands where the game had {}. Their mod changes that function.", h.name)),
        [true, true] => (format!("{}: both mods put own code here", h.name), format!("Both mods put code of their own where the game had {}. Yours is{}, theirs is{}.", h.name, or(for_what(0), " there"), or(for_what(1), " there"))),
        [false, false] => {
            let who = if h.shared() { "Both mods change it" } else { "Only their mod changes it" };
            let jump = match h.jumps {
                [_, true] => ". Theirs jumps to its own code from here",
                [true, _] => ". Yours jumps to its own code from here",
                _ => "",
            };
            let tail = if h.used_by[1].is_empty() { String::new() } else { format!(" Their own code{} is in here too.", for_what(1)) };
            (h.name.clone(), format!("{} of the game. {who}{jump}.{tail}", if h.name == "data" { "Data" } else { "A function" }))
        }
    }
}

fn or(s: String, other: &str) -> String {
    if s.is_empty() { other.into() } else { s }
}

/// How far a function or entry is, in words.
fn state(h: &Hunk) -> (String, egui::Color32) {
    let (all, taken) = h.taken();
    let by_hand = if h.edited() > 0 { format!(", {} written by you", count(h.edited(), "line")) } else { String::new() };
    if h.lines.iter().any(|l| l.keep == Some(Side::Both)) {
        return (if h.code { "Both are kept, theirs moves".into() } else { "Both are kept".into() }, theme::OK);
    }
    if h.open() > 0 {
        return (format!("{} to decide", count(h.conflicts().1, "place")), theme::WARN);
    }
    let (what, color) = match (taken, h.shared()) {
        (n, true) if n == all && h.clashes() == 0 => ("Both changes are kept".to_string(), theme::OK),
        (0, true) => ("You keep yours".to_string(), theme::TEXT_DIM),
        (0, false) => ("Left out".to_string(), theme::TEXT_FAINT),
        (n, _) if n == all && h.mixed() => ("Some of each".to_string(), theme::OK),
        (n, true) if n == all => ("You use theirs".to_string(), theme::OK),
        (n, false) if n == all => (format!("Comes in, {}", count(all, if h.code { "line" } else { "value" })), theme::OK),
        (n, _) => (format!("{n} of {} of theirs", count(all, if h.code { "line" } else { "value" })), theme::INFO),
    };
    (what + &by_hand, color)
}

enum Entry {
    Head(&'static str, usize),
    Hunk(usize),
}

fn list(ui: &mut egui::Ui, plan: &Plan, titles: &BTreeMap<String, String>, view: &mut MergeView) {
    const HIGH: f32 = 44.0;
    ui.spacing_mut().item_spacing.y = 2.0;
    // the groups stay as they are while choosing, so that nothing moves away under the mouse
    let (clash, fits): (Vec<usize>, Vec<usize>) = (0..plan.hunks.len()).filter(|i| !repeats(&plan.hunks[*i])).partition(|i| plan.hunks[*i].clashes() > 0);
    let mut entries = Vec::new();
    for (name, of) in [("Both mods change these", clash), ("These fit together", fits)] {
        if !of.is_empty() {
            entries.push(Entry::Head(name, of.len()));
            entries.extend(of.into_iter().map(Entry::Hunk));
        }
    }
    let mut area = egui::ScrollArea::vertical().id_salt("merge_list").auto_shrink([false, false]);
    if std::mem::take(&mut view.reveal)
        && let Some(i) = entries.iter().position(|e| matches!(e, Entry::Hunk(i) if *i == view.at))
    {
        let (row, high) = (HIGH + 2.0, ui.available_height());
        let (y, now) = (i as f32 * row, view.list_at);
        if y < now || y + row > now + high {
            area = area.vertical_scroll_offset((y - high * 0.3).max(0.0));
        }
    }
    let out = area.show_rows(ui, HIGH, entries.len(), |ui, range| {
        // the scroll bar is drawn over the content
        ui.set_max_width(ui.available_width() - 10.0);
        for e in &entries[range] {
            let sense = if matches!(e, Entry::Hunk(_)) { egui::Sense::click() } else { egui::Sense::hover() };
            let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), HIGH), sense);
            let i = match e {
                Entry::Head(name, n) => {
                    ui.painter().text(rect.left_bottom() + egui::vec2(4.0, -7.0), egui::Align2::LEFT_BOTTOM, format!("{name} ({n})"), egui::FontId::proportional(12.5), theme::TEXT_DIM);
                    continue;
                }
                Entry::Hunk(i) => *i,
            };
            let h = &plan.hunks[i];
            let on = i == view.at;
            if on || r.hovered() {
                ui.painter().rect_filled(rect, 4.0, if on { theme::BG_SELECT } else { theme::BG_RAISED });
            }
            if on {
                ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())), 1.0, theme::ACCENT);
            }
            let (name, about) = name_of(h, titles);
            let (state, color) = state(h);
            ui.painter().circle_filled(rect.left_center() + egui::vec2(14.0, 0.0), 4.0, color);
            let inner = egui::Rect::from_min_max(rect.min + egui::vec2(26.0, 4.0), rect.max - egui::vec2(6.0, 4.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.spacing_mut().interact_size.y = 0.0;
                ui.add(egui::Label::new(egui::RichText::new(&name).color(theme::TEXT)).truncate().selectable(false));
                ui.add(egui::Label::new(egui::RichText::new(state).color(color).size(12.0)).truncate().selectable(false));
            });
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, &name));
            if r.on_hover_text(format!("{name}\n{about}").trim()).clicked() && !on {
                view.go(i);
                view.reveal = false;
            }
        }
    });
    view.list_at = out.state.clamped_offset().y;
}

/// Lines of one entry go to a side. What can be in the mod twice goes as a whole.
fn pick(plan: &mut Plan, view: &mut MergeView, lines: impl IntoIterator<Item = usize>, side: Side) {
    let h = &mut plan.hunks[view.at];
    if side == Side::Both || h.new || h.lines.iter().any(|l| l.keep == Some(Side::Both)) {
        plan.choose(view.at, side);
    } else {
        lines.into_iter().for_each(|i| h.lines[i].choose(side));
    }
    view.touched();
}

/// What this function or entry is, and the buttons for all of it or for the selected lines.
fn about(ui: &mut egui::Ui, plan: &mut Plan, titles: &BTreeMap<String, String>, view: &mut MergeView) {
    let h = &plan.hunks[view.at];
    let (name, what) = name_of(h, titles);
    let (shared, code, all, both) = (h.shared(), h.code, h.lines.len(), h.both);
    ui.add(egui::Label::new(theme::heading(name)).truncate());
    // in place of the other text, so that the buttons below do not move
    if h.mixed() {
        text(ui, "You use lines of both mods here. They were not written to work together, so the game may crash.", theme::WARN);
    } else if !what.is_empty() {
        text(ui, what, theme::TEXT_DIM);
    }
    if h.lines.iter().any(|l| l.keep == Some(Side::Both)) {
        text(ui, if code { "Yours stays here. Theirs moves to a free place, and everything that leads to it goes there." } else if h.new { "All new entries of both mods are kept." } else { "Yours stays, and theirs becomes a new entry with these values." }, theme::TEXT_DIM);
    }
    if let Some(why) = &h.stuck {
        text(ui, format!("Only one of the two can stay here. Their code cannot move: {why}."), theme::TEXT_DIM);
    }
    let rows = rows(h);
    let lines = view.sel.filter(|s| s.list == 0 && !s.is_empty()).map(|s| chosen_lines(&rows, &s)).unwrap_or_default();
    ui.horizontal(|ui| {
        let (mine, theirs) = if shared { ("Use mine", "Use theirs") } else { ("Leave out", "Use theirs") };
        let some = !lines.is_empty();
        let n = count(lines.len(), if code { "line" } else { "value" });
        ui.label(if some { egui::RichText::new(format!("{n} selected:")).color(theme::INFO) } else { theme::dim_label(if code { "Whole function:" } else { "All of it:" }) });
        for (label, side) in [(mine, Side::Mine), (theirs, Side::Theirs), ("Keep both", Side::Both)] {
            if (side != Side::Both || (both && !some)) && widgets::btn_small(ui, label).clicked() {
                pick(plan, view, if some { lines.clone() } else { (0..all).collect() }, side);
            }
        }
        if some {
            if widgets::btn_small(ui, "Copy").on_hover_text("Ctrl+C").clicked() {
                copy(ui, plan, view);
            }
            if code && widgets::btn_small(ui, "Edit\u{2026}").on_hover_text("Write these instructions yourself").clicked() {
                edit(plan, view, &lines);
            }
            if widgets::btn_small(ui, "Clear selection").clicked() {
                view.sel = None;
            }
        } else {
            let hint = if code { "Tick a circle to choose a single line. Drag over the code to select and copy it. Double-click a line of the result to edit it." } else { "Click a value to choose it." };
            ui.add(egui::Label::new(theme::faint_label(hint)).truncate());
        }
    });
    edit_box(ui, plan, view);
    ui.add_space(4.0);
}

fn copy(ui: &egui::Ui, plan: &Plan, view: &MergeView) {
    let h = &plan.hunks[view.at];
    let rows = rows(h);
    if let Some(s) = &view.sel {
        ui.ctx().copy_text(s.text(|c, row| cell(plan, h, &rows, c, row)));
    }
}

/// Instructions that are being written by hand.
struct Editing {
    lines: Vec<usize>,
    text: String,
    error: String,
    /// not focused yet
    new: bool,
}

/// Begins to edit these lines, as they are in the result now.
fn edit(plan: &Plan, view: &mut MergeView, lines: &[usize]) {
    let h = &plan.hunks[view.at];
    if h.code && !lines.is_empty() {
        let text = lines.iter().map(|i| h.lines[*i].result().unwrap_or(h.lines[*i].mine.as_ref().unwrap_or(&h.lines[*i].game))).collect::<Vec<_>>().join("\n");
        view.edit = Some(Editing { lines: lines.to_vec(), text, error: String::new(), new: true });
    }
}

/// Puts the written instructions into the plan, all or none.
fn write(plan: &mut Plan, at: usize, e: &Editing) -> Result<(), String> {
    let texts: Vec<&str> = e.text.trim_end().lines().collect();
    if texts.len() != e.lines.len() {
        return Err(format!("There must be {}, one for each line that was selected, because code cannot move. Use \"nop\" for a line that does nothing", count(e.lines.len(), "instruction")));
    }
    let before = plan.choices();
    for (i, t) in e.lines.iter().zip(texts) {
        if let Err(why) = plan.write_line(at, *i, t) {
            plan.restore(&before);
            return Err(format!("\"{}\": {why}", t.trim()));
        }
    }
    Ok(())
}

fn edit_box(ui: &mut egui::Ui, plan: &mut Plan, view: &mut MergeView) {
    let Some(mut e) = view.edit.take() else { return };
    let (mut apply, mut stop) = (false, false);
    egui::Frame::new().fill(theme::BG_RAISED).stroke(egui::Stroke::new(1.0, theme::INFO)).corner_radius(6.0).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        let n = e.lines.len();
        let first = plan.hunks[view.at].lines[e.lines[0]].what.clone();
        ui.label(theme::dim_label(format!("Edit {} from {first} on. One instruction in each line. This goes into the result instead of either mod's.", count(n, "line"))));
        egui::ScrollArea::vertical().id_salt("merge_edit").max_height(200.0).show(ui, |ui| {
            let r = ui.add(egui::TextEdit::multiline(&mut e.text).font(egui::FontId::monospace(12.5)).desired_rows(n.min(10)).desired_width(f32::INFINITY).lock_focus(true));
            if std::mem::take(&mut e.new) {
                r.request_focus();
            }
            if r.changed() {
                e.error.clear();
            }
        });
        if !e.error.is_empty() {
            text(ui, &e.error, theme::ERR);
        }
        ui.horizontal(|ui| {
            apply = ui.add(theme::filled_button("Use this", theme::ACCENT)).on_hover_text("Ctrl+Enter").clicked() || ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
            stop = widgets::btn(ui, "Discard").clicked();
        });
    });
    if apply {
        match write(plan, view.at, &e) {
            Ok(()) => {
                view.sel = None;
                view.touched();
                return;
            }
            Err(why) => e.error = why,
        }
    }
    if !stop {
        view.edit = Some(e);
    }
}

/// One row of the table of lines.
#[derive(Clone, Debug, PartialEq)]
enum TableRow {
    /// above changed lines that belong together
    Block(Range<usize>),
    Line(usize),
}

fn rows(h: &Hunk) -> Vec<TableRow> {
    if !h.code {
        return (0..h.lines.len()).map(TableRow::Line).collect();
    }
    h.blocks().into_iter().flat_map(|b| std::iter::once(TableRow::Block(b.clone())).chain(b.map(TableRow::Line))).collect()
}

fn chosen_lines(rows: &[TableRow], s: &Selection) -> Vec<usize> {
    rows.get(s.rows()).unwrap_or_default().iter().filter_map(|r| if let TableRow::Line(i) = r { Some(*i) } else { None }).collect()
}

/// The text of a cell: mine, theirs or the result.
fn cell<'a>(plan: &'a Plan, h: &'a Hunk, rows: &[TableRow], column: u8, row: usize) -> Option<Cow<'a, str>> {
    let TableRow::Line(i) = rows.get(row)? else { return None };
    let l = &h.lines[*i];
    if h.code {
        return Some(match column {
            0 => l.mine.as_ref().unwrap_or(&l.game).as_str(),
            1 => l.theirs.as_ref().unwrap_or(&l.game).as_str(),
            _ => l.result().unwrap_or("not decided yet"),
        }
        .into());
    }
    let mine = || value(l.field.as_deref(), l.mine.as_ref().unwrap_or(&l.game));
    let theirs = || l.theirs.as_ref().map_or_else(|| value(l.field.as_deref(), &l.game), |t| their_value(plan, l.field.as_deref(), t));
    Some(match (column, l.keep) {
        (0, _) | (2, Some(Side::Mine)) => mine(),
        (1, _) | (2, Some(Side::Theirs)) => theirs(),
        (_, Some(Side::Both)) => "both".into(),
        _ => "not decided yet".into(),
    }
    .into())
}

/// A small button inside of a row; lit when it is what was chosen.
fn chip(ui: &egui::Ui, right: &mut f32, rect: egui::Rect, id: egui::Id, label: &str, on: bool) -> bool {
    let g = ui.fonts_mut(|f| f.layout_no_wrap(label.into(), egui::FontId::proportional(12.0), if on { theme::ON_LIGHT } else { theme::TEXT }));
    let r = egui::Rect::from_min_max(egui::pos2(*right - g.size().x - 16.0, rect.top() + 2.0), egui::pos2(*right, rect.bottom() - 2.0));
    *right = r.left() - 6.0;
    let touch = ui.interact(r, id, egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    touch.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, label));
    let fill = if on { theme::OK } else if touch.hovered() { theme::BG_HOVER } else { theme::BG_SOFT };
    ui.painter().rect(r, 4.0, fill, egui::Stroke::new(1.0, if on { theme::OK } else { theme::CONTROL_EDGE_HOVER }), egui::StrokeKind::Inside);
    ui.painter().galley(r.center() - g.size() / 2.0, g, theme::TEXT);
    touch.clicked()
}

fn table(ui: &mut egui::Ui, plan: &mut Plan, view: &mut MergeView) {
    const HIGH: f32 = 22.0;
    /// room for the circle in front of a text
    const CIRCLE: f32 = 24.0;
    let h = &plan.hunks[view.at];
    let (code, shared) = (h.code, h.shared());
    let rows = rows(h);
    let font = if code { egui::FontId::monospace(12.0) } else { egui::FontId::proportional(13.0) };
    let (mut chosen, mut begin_edit, mut do_copy) = (None, None, false);
    egui::Frame::new().fill(theme::BG_INPUT).stroke(egui::Stroke::new(1.0, theme::BORDER)).corner_radius(4.0).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let first = if code { 78.0 } else { (ui.available_width() * 0.24).clamp(90.0, 260.0) };
        // the three versions next to each other
        let columns = |rect: egui::Rect| {
            let wide = (rect.width() - first - 12.0) / 3.0;
            [0.0, 1.0, 2.0].map(|k| egui::Rect::from_min_size(egui::pos2(rect.left() + first + k * (wide + 4.0), rect.top()), egui::vec2(wide, rect.height())))
        };
        let (top, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), HIGH), egui::Sense::hover());
        let names = [if shared { "Your mod" } else { "Original (your mod leaves it alone)" }, "Their mod", "Result: what your mod gets"];
        for (k, (rect, name)) in columns(top).into_iter().zip(names).enumerate() {
            let x = if k < 2 { CIRCLE } else { 8.0 };
            ui.painter().with_clip_rect(rect).text(rect.left_center() + egui::vec2(x, 0.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(12.5), theme::TEXT);
        }
        ui.painter().hline(top.x_range(), top.bottom(), egui::Stroke::new(1.0, theme::BORDER_LIGHT));
        let mut area = egui::ScrollArea::vertical().id_salt(("merge_lines", view.at)).auto_shrink([false, false]);
        if std::mem::take(&mut view.first) {
            let i = rows.iter().position(|r| matches!(r, TableRow::Line(i) if h.lines[*i].keep.is_none())).unwrap_or(0);
            area = area.vertical_scroll_offset(i.saturating_sub(2) as f32 * HIGH);
        }
        area.show_rows(ui, HIGH, rows.len(), |ui, range| {
            let all = egui::Rect::from_min_size(ui.max_rect().min, egui::vec2(ui.available_width() - 8.0, HIGH));
            let cells = columns(all);
            let text_x = |k: usize| cells[k].left() + if k < 2 { CIRCLE } else { 8.0 };
            let places: Vec<(f32, egui::Rangef)> = (0..3).map(|k| (text_x(k), egui::Rangef::new(text_x(k), cells[k].right()))).collect();
            let sheet = List { id: 0, rows: rows.len(), high: HIGH, top: ui.max_rect().top() - range.start as f32 * HIGH, font: font.clone(), columns: &places };
            let touch = ui.interact(ui.clip_rect(), egui::Id::unique("merge_lines_select"), egui::Sense::click_and_drag());
            let of = |c: u8, row: usize| cell(plan, h, &rows, c, row);
            if code {
                sheet.input(ui, &touch, &mut view.sel, of);
            }
            // where the mouse is
            let over = touch.hover_pos().and_then(|p| Some((rows.get(sheet.row(p.y))?.clone(), cells.iter().position(|c| c.x_range().contains(p.x)), sheet.row(p.y))));
            if code
                && touch.secondary_clicked()
                && let Some((TableRow::Line(_), Some(k), row)) = &over
                && !view.sel.is_some_and(|s| s.list == 0 && !s.is_empty() && s.rows().contains(row))
            {
                let long = of(*k as u8, *row).map_or(0, |t| t.chars().count());
                view.sel = Some(Selection::new(0, *k as u8, (*row, 0), (*row, long)));
            }
            if touch.double_clicked()
                && let Some((TableRow::Line(i), Some(2), _)) = &over
            {
                begin_edit = Some(vec![*i]);
            }
            for row in range {
                let rect = egui::Rect::from_min_size(egui::pos2(all.left(), sheet.top + row as f32 * HIGH), all.size());
                ui.allocate_rect(rect, egui::Sense::hover());
                let p = ui.painter().clone();
                let i = match &rows[row] {
                    TableRow::Block(b) => {
                        p.rect_filled(rect.shrink2(egui::vec2(0.0, 1.0)), 3.0, theme::BG_RAISED);
                        let lines = &h.lines[b.clone()];
                        let clash = lines.iter().any(|l| l.clash);
                        let open = lines.iter().any(|l| l.keep.is_none());
                        let (n, mine) = (b.len(), lines.iter().all(|l| l.theirs.is_none()));
                        let these = if n == 1 { "this line".to_string() } else { format!("these {n} lines") };
                        let said = if clash { format!("Both mods change {these}") } else if mine { format!("Only your mod changes {these}") } else { format!("Only their mod changes {these}") };
                        let mut right = rect.right() - 4.0;
                        let is = |side: Side| lines.iter().all(|l| l.keep == Some(side) && l.own.is_none());
                        for (side, label) in [(Side::Theirs, if mine { "Leave out" } else { "Use theirs" }), (Side::Mine, if clash || mine { "Use mine" } else { "Leave out" })] {
                            if chip(ui, &mut right, rect, touch.id.with((row, label)), label, is(side)) {
                                chosen = Some((b.clone().collect::<Vec<_>>(), side));
                            }
                        }
                        p.text(rect.left_center() + egui::vec2(6.0, 0.0), egui::Align2::LEFT_CENTER, said, egui::FontId::proportional(12.5), if open { theme::WARN } else { theme::TEXT_DIM });
                        continue;
                    }
                    TableRow::Line(i) => *i,
                };
                let l = &h.lines[i];
                let what = egui::Rect::from_min_size(rect.min, egui::vec2(first - 4.0, HIGH));
                let what_font = if code { font.clone() } else { egui::FontId::proportional(13.0) };
                p.with_clip_rect(what.intersect(ui.clip_rect())).text(what.left_center() + egui::vec2(4.0, 0.0), egui::Align2::LEFT_CENTER, if code { l.what.clone() } else { capital(&l.what) }, what_font, if code { theme::TEXT_FAINT } else { theme::TEXT });
                for k in 0..3usize {
                    let r = egui::Rect::from_x_y_ranges(cells[k].x_range(), rect.y_range()).shrink2(egui::vec2(0.0, 1.0));
                    let side = [Side::Mine, Side::Theirs][k.min(1)];
                    let on = l.own.is_none() && (l.keep == Some(side) || l.keep == Some(Side::Both));
                    let t = of(k as u8, row).unwrap_or_default();
                    // a side that leaves the game's value alone is not a change
                    let changed = [l.mine.is_some(), l.theirs.is_some(), true][k];
                    let (fill, color) = match (k, l.keep) {
                        (2, _) if l.own.is_some() => (Some(theme::INFO), Some(theme::INFO)),
                        (_, None) => (Some(theme::WARN), (k == 2).then_some(theme::WARN)),
                        (2, _) => (None, None),
                        _ if on => (Some(theme::OK), None),
                        _ => (None, Some(theme::TEXT_FAINT)),
                    };
                    if let Some(c) = fill {
                        p.rect_filled(r, 3.0, c.gamma_multiply(if k == 2 { 0.10 } else { 0.16 }));
                    }
                    let seen = egui::Rect::from_x_y_ranges(text_x(k)..=r.right() - 2.0, r.y_range());
                    let color = color.or((!changed).then_some(theme::TEXT_DIM));
                    let job = if code { asm(&t, &font, color) } else { egui::text::LayoutJob::simple_singleline(t.to_string(), font.clone(), color.unwrap_or(theme::TEXT)) };
                    let g = ui.fonts_mut(|f| f.layout_job(job));
                    p.with_clip_rect(seen.intersect(ui.clip_rect())).galley(egui::pos2(text_x(k), r.center().y - g.size().y / 2.0), g, theme::TEXT);
                    sheet.paint(ui, view.sel.as_ref(), k as u8, row, seen, &t);
                    if k == 2 {
                        continue;
                    }
                    // the circle that chooses this line; a value has nothing to select, so all of it can be clicked
                    let spot = if code { egui::Rect::from_min_size(r.min, egui::vec2(CIRCLE - 2.0, r.height())) } else { r };
                    let hit = ui.interact(spot, touch.id.with((row, k)), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    hit.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, format!("{} {}", l.what, ["mine", "theirs"][k])));
                    let c = r.left_center() + egui::vec2(12.0, 0.0);
                    p.circle_stroke(c, 5.0, egui::Stroke::new(1.3, if on { theme::OK } else if hit.hovered() { theme::TEXT } else { theme::TEXT_FAINT }));
                    if on {
                        p.circle_filled(c, 2.8, theme::OK);
                    }
                    if hit.clicked() {
                        chosen = Some((vec![i], side));
                    }
                    if !code {
                        hit.on_hover_text(tip(plan, h, l));
                    }
                }
            }
            if code {
                let selected = view.sel.is_some_and(|s| s.list == 0 && !s.is_empty());
                if let Some((TableRow::Line(i), ..)) = over.as_ref().filter(|_| !selected && ui.input(|i| !i.pointer.any_down())) {
                    touch.clone().on_hover_ui_at_pointer(|ui| _ = ui.label(theme::mono(tip(plan, h, &h.lines[*i]))));
                }
                touch.context_menu(|ui| {
                    let lines = view.sel.filter(|s| s.list == 0).map(|s| chosen_lines(&rows, &s)).unwrap_or_default();
                    for (label, side) in [("Use mine", Side::Mine), ("Use theirs", Side::Theirs)] {
                        if ui.add_enabled(!lines.is_empty(), egui::Button::new(label)).clicked() {
                            chosen = Some((lines.clone(), side));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.add_enabled(!lines.is_empty(), egui::Button::new("Copy").shortcut_text("Ctrl+C")).clicked() {
                        do_copy = true;
                        ui.close();
                    }
                    if ui.add_enabled(!lines.is_empty(), egui::Button::new("Edit\u{2026}")).clicked() {
                        begin_edit = Some(lines);
                        ui.close();
                    }
                });
            }
        });
    });
    if do_copy {
        copy(ui, plan, view);
    }
    if let Some(lines) = begin_edit {
        edit(plan, view, &lines);
    }
    if let Some((lines, side)) = chosen {
        pick(plan, view, lines, side);
    }
}

/// All versions of a line, for the ones that are cut off.
fn tip(plan: &Plan, h: &Hunk, l: &dqxi_formats::edits::Line) -> String {
    let show = |t: &str| if h.code { t.to_string() } else { value(l.field.as_deref(), t) };
    let none = || "not changed".to_string();
    let theirs = |t: &String| if h.code { t.clone() } else { their_value(plan, l.field.as_deref(), t) };
    format!("Original: {}\nYour mod: {}\nTheir mod: {}", show(&l.game), l.mine.as_ref().map_or_else(none, |t| show(t)), l.theirs.as_ref().map_or_else(none, theirs))
}

/// An instruction in the colours of the code views, or all in one.
fn asm(t: &str, font: &egui::FontId, color: Option<egui::Color32>) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut add = |s: &str, c: egui::Color32| job.append(s, 0.0, egui::TextFormat { font_id: font.clone(), color: color.unwrap_or(c), ..Default::default() });
    let mut from = 0;
    for token in syntax::tokenize(t, Lang::Asm) {
        add(&t[from..token.start], theme::MONO);
        add(&t[token.start..token.end], syntax::color(token.kind));
        from = token.end;
    }
    add(&t[from..], theme::MONO);
    job
}

fn c_head(ui: &mut egui::Ui, view: &mut MergeView) {
    ui.horizontal(|ui| {
        if widgets::btn_small(ui, if view.hide_c { "Show as C" } else { "Hide C" }).on_hover_text("The same function as readable C code").clicked() {
            view.hide_c = !view.hide_c;
        }
        if view.hide_c {
            return;
        }
        ui.label(egui::RichText::new("The same in C (to read only), compare").color(theme::TEXT));
        for (t, label, tip) in TABS {
            if ui.selectable_label(view.tab == t, label).on_hover_text(tip).clicked() && view.tab != t {
                (view.tab, view.top, view.sel) = (t, true, view.sel.filter(|s| s.list == 0));
            }
        }
        ui.separator();
        let mut short = !view.whole;
        if ui.checkbox(&mut short, "Hide lines that are the same").on_hover_text("Off: the whole function").changed() {
            view.whole = !short;
            view.fold();
        }
        if view.job.as_ref().is_some_and(|j| j.1.elapsed().as_millis() > 250) {
            ui.spinner();
        }
    });
}

fn c_lines(ui: &mut egui::Ui, view: &mut MergeView) {
    let (at, tab) = (view.at, view.tab);
    let (left, right) = if tab == Tab::Both { ("Your mod", "Their mod") } else { ("Original game", "Result: what your mod gets") };
    match &view.c {
        // what belongs to another function would mislead
        Some(Ok(s)) if s.key.0 == at && s.key.1 == tab => {
            let same = s.diff.gone + s.diff.new == 0;
            let red = left.to_lowercase();
            let said = if same { "The C is the same on both sides.".to_string() } else { format!("Red is only on the left ({red}), green only on the right ({}).", if tab == Tab::Both { "their mod" } else { "result" }) };
            ui.label(theme::faint_label(said));
            ui.add_space(2.0);
            code_changes::beside_named(ui, &s.diff, &s.pairs, &s.parts, Lang::C, s.widest, view.top, [left, right], &mut view.sel);
            view.top = false;
        }
        Some(Err((k, e))) if k.0 == at && k.1 == tab => _ = ui.label(theme::dim_label(format!("There is no C: {e}."))),
        _ => _ = ui.label(theme::dim_label("Turning the function into C\u{2026}")),
    }
}
