//! File > "Changes in the mod" (the edit files of `dqxi_formats::edits`, with Undo), "Add a mod" with its conflict view,
//! and "Share the mod". The work runs on threads; while one writes the mod, the app is blocked and then reads it again.

use dqxi_formats::paths::Shown;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use dqxi_formats::drafts::{self, Drafts};
use dqxi_formats::edits::{self, Edit, Installed, Loaded, Plan, Record, Refreshed};
use eframe::egui;

use crate::app::ViewerApp;
use crate::theme;
use crate::ui::change_words::{self, Card, GROUPS, Source};
use crate::ui::code_changes::{self, CodeChanges, Of};
use crate::ui::file_pick::{self, Pick};
use crate::ui::merge_view::{self, MergeView};
use crate::ui::widgets;
use crate::ui::window::AppWindow;

#[derive(Default)]
pub struct Changes {
    pub open: bool,
    pub adding: bool,
    sharing: bool,
    looked: bool,
    carried: Option<Drafts>,
    was_saving: bool,
    /// the edit files may be behind the mod
    stale: bool,
    pub list: Vec<Loaded>,
    /// files whose edit files were changed outside the editor
    pub outside: Vec<String>,
    titles: BTreeMap<String, String>,
    /// the same list by what is changed
    pub cards: Vec<Card>,
    pub plan: Option<Plan>,
    pub merge: MergeView,
    /// a mod was just added: its name, and where the files from before are
    pub added: Option<(String, String)>,
    job: Option<Job>,
    pub error: String,
    pub search: String,
    /// name, version, author and description of the mod
    info: [String; 4],
    shared: Option<PathBuf>,
    /// the window with the changed lines of code
    pub code: CodeChanges,
}

struct Job {
    /// it writes the mod
    writes: bool,
    rx: Receiver<Done>,
}

enum Done {
    Drafts(Result<Drafts, String>),
    Read(Result<(Refreshed, Vec<Loaded>, BTreeMap<String, String>, BTreeSet<String>, Vec<Card>), String>),
    Compared(Box<Result<Plan, String>>, BTreeMap<String, String>),
    Written(&'static str, Result<Installed, String>),
    Shared(Result<(usize, PathBuf), String>),
}

impl Changes {
    /// The mod or the drafts changed as a whole.
    pub fn look_for_drafts(&mut self) {
        self.looked = false;
    }

    pub fn close_windows(&mut self, really: bool) {
        if really {
            (self.open, self.adding, self.sharing, self.carried, self.added) = (false, false, false, None, None);
            self.code.open = false;
        }
    }

    /// The mod is being written, so no page may save.
    pub fn writing(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.writes)
    }

    /// One of its windows is open.
    pub fn asking(&self) -> bool {
        self.open || self.adding || self.sharing || self.carried.is_some() || self.added.is_some() || self.code.open
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    #[cfg(test)]
    pub fn poll_for_test(&mut self) {
        if self.job.as_ref().is_some_and(|j| !matches!(j.rx.try_recv(), Err(TryRecvError::Empty))) {
            self.job = None;
        }
    }

    fn start(&mut self, writes: bool, work: impl FnOnce() -> Done + Send + 'static) {
        if self.job.is_some() {
            return;
        }
        self.error.clear();
        let (tx, rx) = channel();
        std::thread::spawn(move || _ = tx.send(work()));
        self.job = Some(Job { writes, rx });
    }

    fn read(&mut self, root: &Path) {
        let root = root.to_path_buf();
        self.stale = false;
        self.start(false, move || {
            let read = || {
                let state = edits::refresh(&root)?;
                let list = edits::list(&root)?;
                let titles = titles(&root, list.iter().map(|l| l.record.path()));
                let outside = drafts::outside(&root, &list);
                let cards = change_words::cards(&root, &list);
                Ok((state, list, titles, outside, cards))
            };
            Done::Read(read())
        });
    }

    pub fn compare(&mut self, root: &Path, from: &Path) {
        let (root, from) = (root.to_path_buf(), from.to_path_buf());
        self.plan = None;
        self.merge = MergeView::default();
        self.start(false, move || {
            let plan = edits::plan(&root, &from);
            let names = plan.iter().flat_map(|p| &p.hunks).map(|h| h.path.clone()).collect::<BTreeSet<_>>();
            let names = titles(&root, names.into_iter());
            Done::Compared(Box::new(plan), names)
        });
    }

    pub fn write(&mut self, root: &Path, said: &'static str, work: impl FnOnce(&Path) -> Result<Installed, String> + Send + 'static) {
        let root = root.to_path_buf();
        self.start(true, move || Done::Written(said, work(&root)));
    }
}

/// Readable names of the tables among these edit files.
fn titles(root: &Path, paths: impl Iterator<Item = String>) -> BTreeMap<String, String> {
    let Ok(schemas) = dqxi_formats::table::Schemas::load(root) else { return BTreeMap::new() };
    let title = |p: &str| Some(schemas.get(&p.trim_end_matches(".json").replace(".pack/", "/").replace(".bxon", ".json"))?.entry.get("title")?.as_str()?.to_string());
    paths.filter_map(|p| title(&p).map(|t| (p.trim_end_matches(".json").to_string(), t))).collect()
}

/// What a file of the game is, in words. `path`: the path of its edit file without `.json`.
pub(super) fn readable(titles: &BTreeMap<String, String>, path: &str) -> String {
    if let Some(t) = titles.get(path) {
        return t.clone();
    }
    if path == "code.bin" {
        return "Game code".into();
    }
    let (pack, part) = path.split_once(".pack").unwrap_or((path, ""));
    let last = |s: &str| s.rsplit('/').next().unwrap_or(s).to_string();
    let part = last(part.trim_end_matches(".bxon"));
    match edits::level_of(&format!("{pack}.pack")) {
        Some(level) => {
            let name = crate::ui::panels::level_kind::readable_level(level, false);
            let what = if part == "level3d" { "objects".to_string() } else if part.is_empty() { "all files".into() } else { part };
            format!("{name}: {what}")
        }
        None if part.is_empty() => last(pack),
        None if part.contains("npc") => format!("Conversations {} {part}", last(pack)),
        None => part,
    }
}

/// A value with the name of the item or monster it stands for.
pub(super) fn value(field: Option<&str>, shown: &str) -> String {
    let number = shown.parse::<u32>().ok();
    if let (Some(f), Some(n)) = (field, number) {
        let base = f.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches('_');
        let name = match base {
            "item" | "reward_item" | "drop_common" | "drop_rare" => crate::ui::panels::editor::item_name,
            "monster" | "extra_monster" | "enemy" => crate::ui::panels::editor::monster_name,
            "destination map" | "giver_map" | "target_map" => |n: u32| crate::ui::panels::editor::map_name(n.into()).map_or_else(|| format!("level {n}"), |l| crate::ui::panels::level_kind::readable_level(&l, false)),
            _ => return short(shown),
        };
        return if n == 0xFFFF { "none".into() } else { name(n) };
    }
    short(shown)
}

impl ViewerApp {
    /// Opens "Add a mod".
    pub fn add_mod(&mut self) {
        crate::ui::panels::editor::load_entities(&self.dirs.root);
        self.changes.adding = true;
        self.changes.plan = None;
        self.changes.error.clear();
    }

    pub fn show_changes(&mut self) {
        crate::ui::panels::editor::load_entities(&self.dirs.root);
        self.changes.open = true;
        self.changes.stale = true;
    }

    pub fn share_mod(&mut self) {
        let info = std::fs::read(self.dirs.root.join("mod/mod.json")).ok().and_then(|d| serde_json::from_slice::<serde_json::Value>(&d).ok()).unwrap_or_default();
        self.changes.info = INFO.map(|(k, _)| info[k].as_str().unwrap_or("").to_string());
        self.changes.shared = None;
        self.changes.sharing = true;
        self.changes.error.clear();
    }

    /// Why the mod cannot be written now.
    fn mod_waits(&self) -> Option<&'static str> {
        if self.panels.playtest.running() {
            return Some("The mod is being exported. Try again when that is done");
        }
        (!self.not_in_mod().is_empty() || self.saving()).then_some("Save your edits to the mod first")
    }
}

const INFO: [(&str, &str); 4] = [("name", "Name"), ("version", "Version"), ("author", "Author"), ("description", "Description")];

/// Once per frame: picks up finished work, brings the edit files up to date after a save, draws the windows.
pub fn tick(app: &mut ViewerApp, ctx: &egui::Context) {
    let root = app.dirs.root.clone();
    let done = app.changes.job.as_ref().and_then(|j| match j.rx.try_recv() {
        Ok(d) => Some(Some(d)),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(None),
    });
    if let Some(done) = done {
        let wrote = app.changes.writing();
        app.changes.job = None;
        match done {
            Some(Done::Read(Ok((state, list, titles, outside, cards)))) => {
                app.changes.cards = cards;
                app.changes.code.renew(&root);
                app.panels.editor.outside = outside;
                crate::ui::panels::editor::reload_item_names(&root);
                (app.changes.outside, app.changes.list, app.changes.titles) = (state.outside, list, titles);
                if !app.changes.outside.is_empty() && !app.changes.open {
                    app.status = "Edit files of the mod were changed outside the editor: see File > See my changes".into();
                }
            }
            Some(Done::Drafts(Ok(d))) => {
                if !d.adopted.is_empty() {
                    app.reload_all();
                    app.changes.looked = true;
                }
                app.panels.editor.drafts_found(&d);
                let n = app.panels.editor.only_drafts().len();
                if n > 0 {
                    app.status = "Some level edits are not in the mod yet. File > Save everything adds them".into();
                }
                if !d.backup.is_empty() && n + d.adopted.len() > 0 {
                    app.changes.carried = Some(d);
                }
            }
            // looked at again with the next start
            Some(Done::Drafts(Err(e))) => app.status = format!("The saved drafts could not be compared with the mod: {e}"),
            Some(Done::Compared(plan, names)) => match *plan {
                Ok(p) => {
                    app.changes.titles.extend(names);
                    app.changes.plan = Some(p);
                }
                Err(e) => app.changes.error = e,
            },
            Some(Done::Written(said, Ok(done))) => {
                if std::mem::take(&mut app.changes.adding) {
                    let name = app.changes.plan.as_ref().map(|p| p.name.clone()).filter(|n| !n.is_empty());
                    app.changes.added = Some((name.unwrap_or_else(|| "The other mod".into()), done.backup.clone()));
                    merge_view::clean(&root);
                }
                app.changes.plan = None;
                let kept = if done.backup.is_empty() { String::new() } else { format!(". The files from before are in {}", done.backup) };
                app.reload_all();
                app.status = format!("{said}{kept}");
            }
            Some(Done::Shared(Ok((_, path)))) => app.changes.shared = Some(path),
            Some(Done::Read(Err(e)) | Done::Written(_, Err(e)) | Done::Shared(Err(e))) => app.changes.error = e,
            None => app.changes.error = "It stopped with an error".into(),
        }
        app.changes.stale |= wrote;
    }
    let saving = app.saving();
    let saved = std::mem::replace(&mut app.changes.was_saving, saving) && !saving;
    app.changes.stale |= saved;
    if !app.changes.looked && !saving && !app.changes.busy() && !app.panels.playtest.running() {
        app.changes.looked = true;
        app.changes.stale = true;
        let (from, old) = (root.clone(), drafts::is_old(&root));
        app.changes.start(old, move || Done::Drafts(drafts::check(&from)));
    }
    if app.changes.stale && !saving && !app.changes.busy() && !app.panels.playtest.running() {
        app.changes.read(&root);
    }
    if app.changes.busy() {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
    if app.changes.writing() {
        AppWindow::modal("mod_written", "Changing the mod").width(320.0).closable(false).close_on_esc(false).show(ctx, &mut true, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Writing the files of the mod\u{2026}");
            });
        });
        return;
    }
    code_changes::tick(app, ctx);
    if app.changes.carried.is_some() {
        carried_window(app, ctx);
    } else if app.changes.added.is_some() {
        added_window(app, ctx);
    } else if app.changes.adding {
        add_window(app, ctx);
    } else if app.changes.sharing {
        share_window(app, ctx);
    } else if app.changes.open {
        list_window(app, ctx);
    }
}

pub(super) fn text(ui: &mut egui::Ui, s: impl Into<String>, color: egui::Color32) {
    ui.add(egui::Label::new(egui::RichText::new(s.into()).color(color)).wrap());
}

pub(super) fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// A function that is different: what it does and how much changed. A click shows the code before and after.
fn function(ui: &mut egui::Ui, l: &change_words::Line, look: &mut Option<Of>) {
    const HIGH: f32 = 46.0;
    let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width() - 10.0, HIGH), egui::Sense::click());
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Show changes of {}", l.what)));
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    p.rect_filled(rect.shrink2(egui::vec2(0.0, 1.0)), 4.0, if r.hovered() || r.has_focus() { theme::BG_HOVER } else { theme::BG_RAISED });
    let line = |ui: &egui::Ui, t: &str, size: f32, color, wide: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(t.into(), egui::FontId::proportional(size), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(wide);
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let inner = rect.shrink2(egui::vec2(10.0, 5.0));
    let go = line(ui, "Show changes", 12.5, if r.hovered() { theme::ACCENT } else { theme::TEXT_DIM }, 120.0);
    let much = line(ui, &l.much, 12.5, theme::TEXT_DIM, 200.0);
    let side = go.size().x.max(much.size().x) + 16.0;
    let name = line(ui, &l.what, 14.0, theme::TEXT, inner.width() - side);
    let about = line(ui, &l.about, 12.5, theme::TEXT_DIM, inner.width() - side);
    let right = |g: &std::sync::Arc<egui::Galley>, y: f32| egui::pos2(inner.right() - g.size().x, y);
    let low = inner.bottom() - about.size().y;
    p.galley(right(&much, inner.top()), much, theme::TEXT_DIM);
    p.galley(right(&go, low), go, theme::TEXT_DIM);
    p.galley(inner.min, name, theme::TEXT);
    p.galley(egui::pos2(inner.left(), low), about, theme::TEXT_DIM);
    let full = format!("{}\n{}", l.what, l.about);
    if r.on_hover_ui(|ui| { ui.set_max_width(460.0); ui.label(full); }).clicked() {
        look.clone_from(&l.code);
    }
}

/// One changed thing: its name, what is different, and Undo. Gives what to take back; `look`: the code to show.
fn card(ui: &mut egui::Ui, k: &Card, can: bool, waits: Option<&str>, open: bool, look: &mut Option<Of>) -> Option<Vec<Source>> {
    let mut undo = None;
    let button = |ui: &mut egui::Ui, label: &str, why: Option<&str>, hover: &str| {
        let b = ui.add_enabled_ui(can && why.is_none(), |ui| widgets::btn_small(ui, label)).inner;
        let b = if hover.is_empty() { b } else { b.on_hover_text(hover) };
        b.on_disabled_hover_text(why.or(waits).unwrap_or("Please wait")).clicked()
    };
    let files = k.files.iter().take(12).cloned().collect::<Vec<_>>().join("\n");
    let id = ui.make_persistent_id(("change", k.group, &k.name));
    let state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, open);
    let head = state.show_header(ui, |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // much can hang on it, so a second click is asked for
            let sure = id.with("sure");
            let asked = ui.data(|d| d.get_temp::<f64>(sure)).is_some_and(|t| ui.input(|i| i.time) - t < 4.0);
            let (label, hover) = if asked { ("Click again to undo", "") } else { ("Undo", "Makes this like in the original game again") };
            if button(ui, label, k.stuck, hover) {
                if asked {
                    undo = Some(k.undo.iter().copied().collect());
                    ui.data_mut(|d| d.remove::<f64>(sure));
                } else {
                    let now = ui.input(|i| i.time);
                    ui.data_mut(|d| d.insert_temp(sure, now));
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs(4));
                }
            }
            if k.group == change_words::PROGRAM {
                ui.label(theme::faint_label(count(k.lines.len(), "place")));
            } else if let Some(of) = k.lines.iter().find_map(|l| l.code.as_ref()) && widgets::btn_small(ui, "Show changes").on_hover_text("The code before and after, line by line").clicked() {
                *look = Some(of.clone());
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(&k.name).color(theme::TEXT)).on_hover_text(format!("In these files of the mod:\n{files}"));
                ui.add(egui::Label::new(theme::faint_label(k.summary())).truncate());
            });
        });
    });
    head.body(|ui| {
        for l in k.lines.iter().take(200) {
            if k.group == change_words::PROGRAM {
                function(ui, l, look);
                continue;
            }
            ui.horizontal(|ui| {
                let shown = match (&l.was, &l.now) {
                    (Some(a), Some(b)) => format!("{}: {a} \u{2192} {b}", l.what),
                    (None, Some(b)) => format!("{}: {b}", l.what),
                    _ => l.what.clone(),
                };
                if k.lines.len() > 1 && !l.undo.is_empty() && button(ui, "Undo", None, "Takes back only this") {
                    undo = Some(l.undo.clone());
                }
                match &l.code {
                    Some(of) => {
                        if ui.link(shown).on_hover_text("Shows the changed lines").clicked() {
                            *look = Some(of.clone());
                        }
                    }
                    None => text(ui, shown, theme::TEXT_DIM),
                }
            });
        }
        if k.lines.len() > 200 {
            ui.label(theme::faint_label(format!("\u{2026} and {} more", k.lines.len() - 200)));
        }
    });
    undo
}

fn list_window(app: &mut ViewerApp, ctx: &egui::Context) {
    enum Act {
        Undo(Vec<Source>),
        Build,
        Keep,
        SaveAll,
    }
    let waits = app.mod_waits();
    let (mut open, mut act, mut look) = (true, None, None);
    let c = &mut app.changes;
    AppWindow::floating("mod_changes", "My changes").size(720.0, 560.0).show(ctx, &mut open, |ui| {
        if !c.error.is_empty() {
            text(ui, &c.error, theme::ERR);
        }
        if !c.outside.is_empty() {
            text(ui, "Someone or something outside DQXI Studio changed the text files in mod/edits. Which version do you want?", theme::WARN);
            ui.horizontal(|ui| {
                let free = waits.is_none() && !c.busy();
                if ui.add_enabled(free, theme::filled_button("Take the changed text files", theme::ACCENT)).on_hover_text(format!("Puts what they say into your mod, for example after a Git pull:\n{}", c.outside.join("\n"))).on_disabled_hover_text(waits.unwrap_or("Please wait")).clicked() {
                    act = Some(Act::Build);
                }
                if ui.add_enabled_ui(free, |ui| widgets::btn(ui, "Keep my mod as it is")).inner.on_hover_text("Writes the text files again. The changed ones are kept in build/mod_backup").clicked() {
                    act = Some(Act::Keep);
                }
            });
            ui.separator();
        }
        if let Some(why) = waits {
            ui.horizontal(|ui| {
                ui.label(theme::faint_label(format!("{why} to undo something here.")));
                if widgets::btn_small(ui, "Save everything").clicked() {
                    act = Some(Act::SaveAll);
                }
            });
        }
        if c.list.is_empty() {
            text(ui, if c.busy() { "Reading the mod\u{2026}" } else { "Your mod changes nothing yet. What you save shows up here." }, theme::TEXT_DIM);
            return;
        }
        text(ui, format!("Your mod changes {}.", change_words::counted(&c.cards)), theme::TEXT);
        ui.add_space(2.0);
        ui.add(egui::TextEdit::singleline(&mut c.search).hint_text("Search, for example a name").desired_width(260.0));
        ui.add_space(4.0);
        let search = c.search.trim().to_lowercase();
        let can = waits.is_none() && !c.busy() && c.outside.is_empty();
        let hits: Vec<&Card> = c.cards.iter().filter(|k| search.is_empty() || k.matches(&search)).collect();
        if hits.is_empty() {
            text(ui, "Nothing found.", theme::TEXT_DIM);
        }
        egui::ScrollArea::vertical().id_salt("mod_changes").auto_shrink([false, false]).show(ui, |ui| {
            for (g, (title, _)) in GROUPS.iter().enumerate() {
                let of: Vec<&&Card> = hits.iter().filter(|k| k.group == g).collect();
                if of.is_empty() {
                    continue;
                }
                ui.add_space(8.0);
                ui.label(egui::RichText::new(*title).color(theme::ACCENT).strong());
                for k in of {
                    if let Some(undo) = card(ui, k, can, waits, !search.is_empty() || hits.len() <= 3, &mut look) {
                        act = Some(Act::Undo(undo));
                    }
                }
            }
        });
    });
    app.changes.open &= open;
    let root = app.dirs.root.clone();
    if let Some(of) = look {
        app.changes.code.show(&root, of);
    }
    match act {
        Some(Act::Undo(of)) => app.undo_from_list(&of),
        Some(Act::Build) => app.changes.write(&root, "The mod was made from its edit files", edits::build),
        Some(Act::Keep) => app.changes.write(&root, "The edit files were written again", |root| edits::keep_mod(root).map(|()| Installed::default())),
        Some(Act::SaveAll) => app.save_all(),
        None => {}
    }
}

impl ViewerApp {
    /// Takes one change, or all of one file, out of the mod.
    #[cfg(test)]
    pub fn undo_in_mod(&mut self, record: Record, edit: Option<Edit>) {
        self.undo_all_in_mod(vec![(record, edit)]);
    }

    pub fn undo_from_list(&mut self, of: &[Source]) {
        let list = &self.changes.list;
        let find = |(r, e): &Source| {
            let r = &list.get(*r)?.record;
            Some((r.clone(), match e {
                Some(e) => Some(r.edits.get(*e)?.clone()),
                None => None,
            }))
        };
        let what = of.iter().filter_map(find).collect();
        self.undo_all_in_mod(what);
    }

    fn undo_all_in_mod(&mut self, what: Vec<(Record, Option<Edit>)>) {
        if let Some(why) = self.mod_waits() {
            self.changes.error = why.into();
            return;
        }
        let root = self.dirs.root.clone();
        self.changes.write(&root, "The change was taken out of the mod", move |root| edits::revert_all(root, &what));
    }

    /// Writes the compared mod into this one.
    pub fn add_planned_mod(&mut self) {
        if let Some(why) = self.mod_waits() {
            self.changes.error = why.into();
            return;
        }
        let Some(plan) = self.changes.plan.clone() else { return };
        let root = self.dirs.root.clone();
        self.changes.write(&root, "The mod was added", move |root| {
            let done = edits::install(root, &plan)?;
            // the other mod may come from an older version
            if let Err(e) = dqxi_formats::repair::levels_2d(root) {
                eprintln!("the 2D maps of the new levels could not be checked: {e}");
            }
            Ok(done)
        });
        self.forged.look_again();
    }
}

fn short(s: &str) -> String {
    let one = s.replace('\n', " ");
    if one.is_empty() {
        "nothing".into()
    } else if one.chars().count() > 90 {
        format!("{}\u{2026}", one.chars().take(90).collect::<String>())
    } else {
        one
    }
}

fn added_window(app: &mut ViewerApp, ctx: &egui::Context) {
    let Some((name, backup)) = app.changes.added.clone() else { return };
    let (mut open, mut done, mut see) = (true, false, false);
    AppWindow::modal("mod_added", "The mod was added").width(460.0).show(ctx, &mut open, |ui| {
        text(ui, format!("{name} is part of your mod now. Press Play to try it."), theme::TEXT);
        if !backup.is_empty() {
            ui.add_space(4.0);
            text(ui, format!("Your files from before are in {backup}."), theme::TEXT_DIM);
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            done = ui.add(theme::filled_button("Done", theme::ACCENT)).clicked();
            see = widgets::btn(ui, "See my changes").clicked();
        });
    });
    if !open || done || see {
        app.changes.added = None;
    }
    if see {
        app.show_changes();
    }
}

fn add_window(app: &mut ViewerApp, ctx: &egui::Context) {
    let waits = app.mod_waits();
    let root = app.dirs.root.clone();
    for key in ["add_mod_file", "add_mod_folder"] {
        if let Some(path) = file_pick::take(key) {
            app.changes.compare(&root, Path::new(&path));
        }
    }
    if !app.changes.busy() && let Some(path) = ctx.input(|i| i.raw.dropped_files.first().map(|d| d.path().to_path_buf())) {
        app.changes.compare(&root, &path);
    }
    let (mut open, mut act, mut save) = (true, None, false);
    let readable = app.changes.plan.as_ref().is_some_and(|p| p.hunks.iter().any(|h| h.code)).then(|| code_changes::readable(app));
    let c = &mut app.changes;
    let window = AppWindow::modal("add_mod", "Add someone else's mod");
    let window = if c.plan.is_some() && c.merge.details && waits.is_none() {
        let all = ctx.content_rect().size();
        // nearly all of the screen at first; the edges can be dragged
        window.size(all.x, all.y).min_size(940.0, 620.0).resizable(true)
    } else { window.width(680.0) };
    window.show(ctx, &mut open, |ui| {
        if let Some(why) = waits {
            text(ui, format!("{why}, so that they can be compared."), theme::TEXT_DIM);
            save = ui.add(theme::filled_button("Save everything", theme::ACCENT)).clicked();
            return;
        }
        if c.plan.is_none() {
            text(ui, "Choose the other mod: its .zip, its code.ips, or the folder you would copy to a console or emulator (such as luma or exefs). You can also drop it on this window. Nothing is changed before you agree.", theme::TEXT_DIM);
        }
        let details = c.plan.is_some() && c.merge.details;
        if !details {
            ui.horizontal(|ui| {
            ui.add_enabled_ui(!c.busy(), |ui| {
                if widgets::btn(ui, "Choose a file\u{2026}").clicked() {
                    file_pick::open(ui.ctx(), "add_mod_file", "Choose a mod", Pick::File("Mods (*.zip;*.ips)|*.zip;*.ips"));
                }
                if widgets::btn(ui, "Choose a folder\u{2026}").clicked() {
                    file_pick::open(ui.ctx(), "add_mod_folder", "Choose the folder of a mod", Pick::Folder);
                }
            });
            if c.busy() {
                ui.spinner();
                ui.label("Comparing\u{2026}");
            }
            });
        }
        if !c.error.is_empty() {
            text(ui, &c.error, theme::ERR);
        }
        let Some(plan) = &mut c.plan else { return };
        if !details {
            ui.separator();
        }
        act = merge_view::show(ui, plan, &c.titles, &mut c.merge, readable.as_ref(), &root);
    });
    if act == Some(merge_view::Act::Cancel) || (!open && (app.changes.plan.is_none() || app.changes.merge.may_leave())) {
        app.changes.adding = false;
        app.changes.plan = None;
        app.changes.merge = MergeView::default();
        merge_view::clean(&app.dirs.root);
    }
    if save {
        app.save_all();
    }
    if act == Some(merge_view::Act::Add) {
        app.add_planned_mod();
    }
}

/// Once, on the first start with a project of an older version.
fn carried_window(app: &mut ViewerApp, ctx: &egui::Context) {
    let Some(d) = &app.changes.carried else { return };
    let waiting = app.panels.editor.only_drafts();
    let (mut open, mut save, mut done) = (true, false, false);
    let title = if waiting.is_empty() { "Your level edits are back" } else { "Add your earlier level edits to the mod?" };
    AppWindow::modal("carried_over", title).width(460.0).show(ctx, &mut open, |ui| {
        let list = |ui: &mut egui::Ui, items: Vec<String>| {
            let n = items.len();
            ui.add_space(4.0);
            for i in items.into_iter().take(8) {
                ui.label(format!("\u{2022} {i}"));
            }
            if n > 8 {
                ui.label(theme::faint_label(format!("and {} more", n - 8)));
            }
            ui.add_space(10.0);
        };
        if !waiting.is_empty() {
            text(ui, "You made these edits in an older version of DQXI Studio. They are saved, but not in your mod, so the game does not show them:", theme::TEXT);
            list(ui, waiting.clone());
        }
        if !d.adopted.is_empty() {
            text(ui, "The older version stopped showing your edits in these levels. You can see them again, there is nothing to do:", theme::TEXT);
            list(ui, d.adopted.iter().map(|l| crate::ui::panels::level_kind::readable_level(l, false)).collect());
        }
        ui.horizontal(|ui| {
            if waiting.is_empty() {
                done = ui.add(theme::filled_button("OK", theme::ACCENT)).clicked();
            } else {
                save = ui.add(theme::filled_button("Add them", theme::ACCENT)).clicked();
                done = widgets::btn(ui, "Not now").on_hover_text("You are asked again before you play or export").clicked();
            }
        });
        ui.add_space(6.0);
        ui.label(theme::faint_label(format!("There is a backup from before the update in {}", d.backup)));
    });
    if save {
        app.save_all();
    }
    if save || done || !open {
        app.changes.carried = None;
    }
}

fn share_window(app: &mut ViewerApp, ctx: &egui::Context) {
    let waits = app.mod_waits();
    let (mut open, mut share, mut save) = (true, false, false);
    let c = &mut app.changes;
    AppWindow::modal("share_mod", "Share with other modders").width(480.0).show(ctx, &mut open, |ui| {
        text(ui, "Makes one small .zip with your changes, for others to add in DQXI Studio. Files of the game that could only be kept as a whole are in it too. Use Export for the files a console needs.", theme::TEXT_DIM);
        ui.add_space(6.0);
        for ((_, label), value) in INFO.iter().zip(&mut c.info) {
            ui.label(theme::faint_label(*label));
            ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY));
        }
        ui.add_space(8.0);
        if let Some(why) = waits {
            text(ui, format!("{why}."), theme::WARN);
            save = widgets::btn(ui, "Save everything").clicked();
        }
        if !c.error.is_empty() {
            text(ui, &c.error, theme::ERR);
        }
        let ready = waits.is_none() && !c.busy() && !c.info[0].trim().is_empty();
        share = ui.add_enabled(ready, theme::filled_button("Make the .zip", theme::ACCENT)).on_disabled_hover_text("It needs a name").clicked();
        if let Some(p) = &c.shared {
            text(ui, format!("Written: {}", p.shown()), theme::OK);
            if widgets::btn(ui, "Open its folder").clicked()
                && let Some(dir) = p.parent()
            {
                widgets::open_folder(dir);
            }
        }
    });
    app.changes.sharing &= open;
    if save {
        app.save_all();
    }
    if share {
        app.make_package();
    }
}

impl ViewerApp {
    fn make_package(&mut self) {
        let root = self.dirs.root.clone();
        let info = self.changes.info.clone();
        self.changes.shared = None;
        self.changes.start(false, move || Done::Shared(package(&root, &info)));
    }
}

/// Puts name, author and so on into `mod/mod.json` and writes `build/share/<name>.zip`.
pub fn package(root: &Path, info: &[String; 4]) -> Result<(usize, PathBuf), String> {
    let path = root.join("mod/mod.json");
    let mut doc = match std::fs::read(&path) {
        Ok(d) => serde_json::from_slice::<serde_json::Value>(&d).ok().filter(|v| v.is_object()).ok_or("mod/mod.json cannot be read")?,
        Err(_) => serde_json::json!({}),
    };
    for ((k, _), v) in INFO.iter().zip(info) {
        doc[*k] = v.trim().into();
    }
    std::fs::create_dir_all(root.join("mod")).map_err(|e| e.to_string())?;
    std::fs::write(&path, serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?).map_err(|e| format!("mod/mod.json: {e}"))?;
    let name: String = info[0].trim().chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).collect();
    let to = root.join("build/share").join(format!("{name}.zip"));
    Ok((edits::share(root, &to)?, to))
}
