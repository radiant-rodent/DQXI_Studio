//! Unsaved edits survive a crash. About once a minute they go into `build/recovery/edits-<n>.json.gz`; saving
//! everything or closing the window normally deletes the file, so one that is there at the start is from a crash. The
//! mod and the level drafts are only touched when the user restores the edits.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::app::{Section, ViewerApp};
use crate::data::table_save::Rescue;
use crate::theme;

const EVERY: Duration = Duration::from_secs(60);
const SLOTS: usize = 16;

/// An edited line: bank, entry, text.
pub type Line = (String, usize, String);

/// The open script: its area, and the edited texts.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Script {
    pub area: String,
    pub source: Option<String>,
    pub asm: Option<String>,
}

/// Edits of a level that are not part of its project file.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Details {
    pub level: String,
    pub name: Option<String>,
    /// map type, region, area
    pub kind: Option<[i64; 3]>,
    /// day, night
    pub music: Option<[i64; 2]>,
    /// stage, 2D backdrop
    pub battle: Option<[i64; 2]>,
    pub map: Option<crate::ui::panels::editor::level_map::MapDraft>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Snapshot {
    version: String,
    /// seconds since 1970
    time: u64,
    /// the same words as the unsaved-changes dialog
    what: Vec<String>,
    levels: BTreeMap<String, serde_json::Value>,
    day_cycle: Option<serde_json::Value>,
    details: Option<Details>,
    /// (page, table)
    tables: Vec<(Section, Rescue)>,
    /// the open bank comes last
    lines: Vec<Line>,
    /// (file, document)
    layout: Option<(String, serde_json::Value)>,
    script: Option<Script>,
}

#[derive(Default)]
pub struct Recovery {
    started: bool,
    /// this window's file; the lock on it goes with the process
    slot: Option<(usize, std::fs::File)>,
    found: Option<Box<Snapshot>>,
    choice: Option<bool>,
    /// what still waits for its page's data
    rest: Option<Box<Snapshot>>,
    errors: Vec<String>,
    show_errors: bool,
    due: Option<Instant>,
    was_saving: bool,
    /// there may be a file of this window
    written: bool,
    /// hash of the edits in it
    last: Arc<Mutex<u64>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

fn dir(root: &Path) -> PathBuf {
    root.join("build").join("recovery")
}

fn file(root: &Path, slot: usize) -> PathBuf {
    dir(root).join(format!("edits-{slot}.json.gz"))
}

fn previous(root: &Path) -> PathBuf {
    dir(root).join("previous.json.gz")
}

fn read(path: &Path) -> Result<Snapshot, String> {
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).map_err(|e| e.to_string())?).read_to_string(&mut text).map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// `path` either keeps its old content or gets all of the new one.
fn write(path: &Path, json: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    let tmp = path.with_extension("tmp");
    let mut gz = flate2::write::GzEncoder::new(std::fs::File::create(&tmp)?, flate2::Compression::fast());
    gz.write_all(json)?;
    gz.finish()?.sync_all()?;
    std::fs::rename(&tmp, path)
}

fn hash(bytes: &[u8]) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

impl Recovery {
    /// The user is asked what to do with the edits of a crash.
    pub fn asking(&self) -> bool {
        self.found.is_some()
    }

    /// Edits still wait for their page to load.
    pub fn restoring(&self) -> bool {
        self.rest.is_some() || self.choice.is_some()
    }

    #[cfg(test)]
    pub fn choose(&mut self, restore: bool) {
        self.choice = Some(restore);
    }

    /// Until the file is written.
    pub fn wait(&mut self) {
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }

    /// Takes a file no other window uses, and looks for one that a crash left.
    fn start(&mut self, root: &Path, version: &str) {
        self.started = true;
        if std::fs::create_dir_all(dir(root)).is_err() {
            return;
        }
        for n in 0..SLOTS {
            let Ok(lock) = std::fs::File::create(dir(root).join(format!("open-{n}.lock"))) else { continue };
            if lock.try_lock().is_err() {
                continue; // another window
            }
            let path = file(root, n);
            if path.is_file() {
                match read(&path) {
                    // made with another game version: it has to wait until that one is active again
                    Ok(s) if s.version != version => continue,
                    Ok(s) => {
                        self.found = Some(Box::new(s));
                        self.written = true;
                        self.slot = Some((n, lock));
                        return;
                    }
                    Err(_) => {
                        let _ = std::fs::rename(&path, dir(root).join("unreadable.json.gz"));
                    }
                }
            }
            if self.slot.is_none() {
                self.slot = Some((n, lock));
            }
        }
    }

    fn clear(&mut self, root: &Path) {
        self.wait();
        if std::mem::take(&mut self.written) && let Some((n, _)) = &self.slot {
            let _ = std::fs::remove_file(file(root, *n));
        }
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = 0;
    }
}

impl ViewerApp {
    /// Writes the unsaved edits to the recovery file; without any, the file goes.
    pub fn autosave(&mut self) {
        let root = self.dirs.root.clone();
        if !self.recovery.started {
            self.recovery.start(&root, &self.versions.active);
        }
        if self.recovery.asking() || self.recovery.restoring() {
            return;
        }
        if self.recovery.worker.as_ref().is_some_and(|w| !w.is_finished()) {
            return;
        }
        let what = self.unsaved();
        if what.is_empty() {
            self.recovery.clear(&root);
            return;
        }
        let Some((n, _)) = &self.recovery.slot else { return };
        let path = file(&root, *n);
        let mut s = self.snapshot(&root);
        s.what = what;
        self.recovery.written = true;
        let last = self.recovery.last.clone();
        self.recovery.worker = Some(std::thread::spawn(move || {
            let Ok(json) = serde_json::to_vec(&s) else { return };
            let now = hash(&json);
            let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
            if *last == now {
                return;
            }
            s.time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
            if serde_json::to_vec(&s).is_ok_and(|json| write(&path, &json).is_ok()) {
                *last = now;
            }
        }));
    }

    /// The window closes the normal way: nothing is left to restore.
    pub fn leave(&mut self) {
        let r = &mut self.recovery;
        r.wait();
        if !r.asking() && !r.restoring() {
            r.clear(&self.dirs.root);
        }
        r.slot = None;
    }

    fn snapshot(&mut self, root: &Path) -> Snapshot {
        let p = &mut self.panels;
        let (levels, day_cycle, details) = p.editor.rescue(root);
        let mut tables = Vec::new();
        for (page, list) in [
            (Section::Items, p.items.rescue()),
            (Section::Monsters, p.monsters.rescue()),
            (Section::Tables, p.tables.rescue()),
            (Section::Quests, p.quests.rescue()),
            (Section::Recipes, p.recipes.rescue()),
            (Section::Titles, p.titles.rescue()),
            (Section::Shops, p.shops.rescue()),
            (Section::Skills, p.skills.rescue()),
        ] {
            tables.extend(list.into_iter().map(|t| (page, t)));
        }
        Snapshot {
            version: self.versions.active.clone(),
            levels,
            day_cycle,
            details,
            tables,
            lines: p.dialogues.rescue(),
            layout: p.layouts.rescue(),
            script: crate::ui::panels::scripts::rescue(self),
            ..Default::default()
        }
    }

    /// Puts back what has its data loaded; false while something still waits.
    fn put_back(&mut self, s: &mut Snapshot, ctx: &egui::Context) -> bool {
        let root = self.dirs.root.clone();
        let mut errors = Vec::new();
        for (level, project) in std::mem::take(&mut s.levels) {
            if let Err(e) = self.panels.editor.put_back(&root, &dir(&root).join("replaced"), &level, &project) {
                errors.push(format!("{level}: {e}"));
            }
        }
        if let Some(v) = s.day_cycle.take() {
            let path = root.join("editor_projects/day_cycle.json");
            keep(&path, &dir(&root).join("replaced"));
            if let Err(e) = std::fs::write(&path, serde_json::to_string_pretty(&v).unwrap_or_default()) {
                errors.push(format!("Day and night colours: {e}"));
            }
        }
        if let Some(d) = s.details.take() {
            self.panels.editor.request(&root, &d.level);
            self.panels.editor.rescued = Some(d);
            self.set_section(Section::Editor);
        }
        let booted = self.booted();
        for (page, table) in std::mem::take(&mut s.tables) {
            // the Items page fills its lists from the index
            if page == Section::Items && !booted {
                s.tables.push((page, table));
                continue;
            }
            let dirs = self.dirs.clone();
            let p = &mut self.panels;
            let done = match page {
                Section::Items => match self.data.as_deref_mut() {
                    Some(data) => p.items.put_back(&dirs, data, &table),
                    None => Err("no data".into()),
                },
                Section::Monsters => p.monsters.put_back(&dirs, &table),
                Section::Quests => p.quests.put_back(&dirs, &table),
                Section::Recipes => p.recipes.put_back(&dirs, &table),
                Section::Titles => p.titles.put_back(&dirs, &table),
                Section::Shops => p.shops.put_back(&dirs, &table),
                Section::Skills => p.skills.put_back(&dirs, &table),
                _ => p.tables.put_back(&dirs, &table),
            };
            if let Err(e) = done {
                errors.push(format!("{} ({}): {e}", page.title(), table.rel));
            }
        }
        if !s.lines.is_empty() {
            crate::ui::panels::dialogues::DialoguesPanel::prepare(self, ctx);
            let d = &mut self.panels.dialogues;
            if let Some(e) = d.load_error() {
                errors.push(format!("Dialogues: {e}"));
                s.lines.clear();
            } else if d.ready() {
                let lost = d.put_back(std::mem::take(&mut s.lines));
                if lost > 0 {
                    errors.push(format!("Dialogues: {lost} line(s) are no longer in the game text"));
                }
            }
        }
        if booted {
            if let Some((rel, doc)) = s.layout.take()
                && !crate::ui::panels::layouts::put_back(self, &rel, doc)
            {
                errors.push(format!("Layout {rel}: not found"));
            }
            if let Some(script) = s.script.take() {
                let area = script.area.clone();
                if !crate::ui::panels::scripts::put_back(self, script) {
                    errors.push(format!("Script {area}: not found"));
                }
            }
        }
        self.recovery.errors.extend(errors);
        s.tables.is_empty() && s.lines.is_empty() && s.layout.is_none() && s.script.is_none()
    }
}

/// Copies a file that is about to be replaced into `to`.
pub fn keep(path: &Path, to: &Path) {
    if let Some(name) = path.file_name().filter(|_| path.is_file())
        && std::fs::create_dir_all(to).is_ok()
    {
        let _ = std::fs::copy(path, to.join(name));
    }
}

/// Each frame, once the setup wizard is through.
pub fn tick(app: &mut ViewerApp, ctx: &egui::Context) {
    let root = app.dirs.root.clone();
    if !app.recovery.started {
        app.recovery.start(&root, &app.versions.active);
    }
    if app.recovery.asking() {
        question(app, ctx);
    }
    if let Some(restore) = app.recovery.choice.take()
        && let Some(found) = app.recovery.found.take()
    {
        // one copy stays, whatever the user chose
        if let Some((n, _)) = &app.recovery.slot {
            let _ = std::fs::copy(file(&root, *n), previous(&root));
        }
        if restore {
            // the level in front may have loaded without its edits already
            app.panels = crate::ui::panels::Panels::new();
            app.recovery.rest = Some(found);
        } else {
            app.recovery.clear(&root);
        }
    }
    if let Some(mut rest) = app.recovery.rest.take() {
        if app.put_back(&mut rest, ctx) {
            app.recovery.show_errors = !app.recovery.errors.is_empty();
            app.recovery.due = None;
            app.status = "Your unsaved edits are back. Save them to put them into the mod".into();
        } else {
            app.recovery.rest = Some(rest);
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
    if app.recovery.show_errors {
        problems(app, ctx);
    }
    let saving = app.saving();
    let saved = std::mem::replace(&mut app.recovery.was_saving, saving) && !saving;
    let now = Instant::now();
    if saved || app.recovery.due.is_none_or(|t| now >= t) {
        app.recovery.due = Some(now + EVERY);
        app.autosave();
    }
    // the last edits before a break are kept too
    ctx.request_repaint_after(EVERY);
}

fn ago(time: u64) -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()).saturating_sub(time);
    match secs {
        0..120 => "a moment ago".into(),
        120..7200 => format!("{} minutes ago", secs / 60),
        7200..172_800 => format!("{} hours ago", secs / 3600),
        _ => format!("{} days ago", secs / 86400),
    }
}

fn question(app: &mut ViewerApp, ctx: &egui::Context) {
    let Some(s) = &app.recovery.found else { return };
    let mut choice = None;
    let mut open = true;
    crate::ui::window::AppWindow::modal("recovery", "Unsaved edits from last time").width(460.0).closable(false).close_on_esc(false).show(ctx, &mut open, |ui| {
        ui.label(format!("DQXI Studio stopped before these edits were saved. They were kept {}:", ago(s.time)));
        for line in s.what.iter().take(10) {
            ui.label(theme::faint_label(line.clone()));
        }
        if s.what.len() > 10 {
            ui.label(theme::faint_label(format!("... and {} more", s.what.len() - 10)));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.add(theme::filled_button("Restore", theme::ACCENT)).on_hover_text("They come back as unsaved edits; the mod does not change until you save").clicked() {
                choice = Some(true);
            }
            if crate::ui::widgets::btn(ui, "Throw away").on_hover_text("One copy stays in build/recovery until the next time this happens").clicked() {
                choice = Some(false);
            }
        });
    });
    if choice.is_some() {
        app.recovery.choice = choice;
    }
}

fn problems(app: &mut ViewerApp, ctx: &egui::Context) {
    let mut open = true;
    crate::ui::window::AppWindow::modal("recovery_problems", "Some edits could not be put back").width(460.0).show(ctx, &mut open, |ui| {
        for e in app.recovery.errors.iter().take(12) {
            ui.label(egui::RichText::new(e).color(theme::ERR));
        }
        ui.label(theme::faint_label("The file with all of them is kept as build/recovery/previous.json.gz."));
    });
    if !open {
        app.recovery.errors.clear();
        app.recovery.show_errors = false;
    }
}
