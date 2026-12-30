//! First-run setup wizard. Opens instead of the editor when the project has no game data yet
//! (a fresh clone), and from the command palette ("Setup wizard") at any time.
//!
//! Every check and action is `dqxi setup …` (the Rust tools; `dqxi` is built next to the editor). It
//! prints `@@` lines (status JSON and build progress), so the wizard and the command line can never
//! disagree. This file only draws pages and streams the output.

use dqxi_formats::paths::Shown;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};

use eframe::egui;
use serde_json::Value;

use crate::theme;
use crate::ui::file_pick::{self, Pick};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Welcome,
    Rom,
    Build,
    Language,
    Emulator,
    Done,
}

const PAGES: &[(Page, &str)] = &[
    (Page::Welcome, "Welcome"),
    (Page::Rom, "Your game dump"),
    (Page::Build, "Build the game data"),
    (Page::Language, "Language"),
    (Page::Emulator, "Emulator (optional)"),
    (Page::Done, "Ready"),
];

/// The steps `setup_project run` goes through, for the checklist before it starts (ids match).
const BUILD_STEPS: &[(&str, &str)] = &[
    ("rom", "Unpack the cartridge"),
    ("hashes", "Check the game revision"),
    ("romfs", "Extract the game files"),
    ("arcs", "Open the UI archives"),
    ("spica", "Model material maps"),
    ("assets", "Convert textures, models, layouts, tables, audio"),
    ("pictures", "Item icons, 2D sprites and other pictures"),
    ("scripts", "Decompile the game scripts"),
    ("script_index", "Script function index (Scripts view)"),
    ("maps", "Decode the level maps"),
    ("names", "In-game model and area names"),
    ("faces", "Face expression catalogue"),
    ("audio", "Audio catalogue"),
    ("fonts", "Game font sheets"),
    ("text", "Text banks for the dialogue editor"),
    ("talk", "What NPCs say (Level Editor talk list)"),
    ("map_index", "Level names, encounters, free flags"),
    ("map2d", "2D-mode maps (Level Editor 2D view)"),
    ("editor_data", "Level Editor add menus, item and music names"),
    ("titles", "Readable table names"),
    ("layouts", "Layout catalogue"),
    ("anim_compat", "Which animations fit which model"),
    ("asm", "Disassemble the game code"),
];

#[derive(Clone, Copy)]
enum Mark {
    Tick,
    Cross,
    Dash,
}

/// A round status badge drawn with lines (the UI fonts have no check-mark glyph).
fn mark(p: &egui::Painter, c: egui::Pos2, r: f32, kind: Mark) {
    let (fill, fg) = match kind {
        Mark::Tick => (theme::OK, theme::BG),
        Mark::Cross => (theme::ERR, theme::BG),
        Mark::Dash => (theme::BG_RAISED, theme::TEXT_DIM),
    };
    p.circle_filled(c, r, fill);
    let s = egui::Stroke::new((r * 0.24).max(1.4), fg);
    let k = r * 0.45;
    match kind {
        Mark::Tick => {
            p.line_segment([c + egui::vec2(-k, 0.0), c + egui::vec2(-k * 0.3, k * 0.75)], s);
            p.line_segment([c + egui::vec2(-k * 0.3, k * 0.75), c + egui::vec2(k, -k * 0.7)], s);
        }
        Mark::Cross => {
            p.line_segment([c + egui::vec2(-k, -k), c + egui::vec2(k, k)], s);
            p.line_segment([c + egui::vec2(-k, k), c + egui::vec2(k, -k)], s);
        }
        Mark::Dash => {
            p.line_segment([c + egui::vec2(-k, 0.0), c + egui::vec2(k, 0.0)], s);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StepState {
    Waiting,
    Running,
    Done,
    Skipped,
    Failed,
}

enum Msg {
    Line(String),
    Exit(bool),
}

/// One running `dqxi setup …`, its output arriving line by line.
struct Stream {
    rx: Receiver<Msg>,
    child: Arc<Mutex<Option<Child>>>,
    what: Action,
}

/// Closing the window ends the step too: it must not go on unseen next to the one of the next start.
impl Drop for Stream {
    fn drop(&mut self) {
        if let Some(c) = self.child.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
            && matches!(c.try_wait(), Ok(None)) {
                dqxi_formats::procs::kill_tree(c.id());
            }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    Check,
    Translate,
    SetRom,
    Build,
    Emulator,
}

fn spawn(root: &Path, exe: &Path, args: &[String], what: Action) -> Result<Stream, String> {
    let mut cmd = Command::new(exe);
    // the editor is its own command-line tool
    cmd.arg("--cli")
        .arg("--root")
        .arg(root)
        .arg("setup")
        .args(args)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flashes for tool runs
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let (tx, rx) = channel();
    let out = child.stdout.take();
    let err = child.stderr.take();
    let child = Arc::new(Mutex::new(Some(child)));
    let mut readers = Vec::new();
    if let Some(out) = out {
        let tx = tx.clone();
        readers.push(std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(Msg::Line(line));
            }
        }));
    }
    if let Some(err) = err {
        let tx = tx.clone();
        readers.push(std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                let _ = tx.send(Msg::Line(line));
            }
        }));
    }
    let waiter = child.clone();
    std::thread::spawn(move || {
        for r in readers {
            let _ = r.join();
        }
        let ok = loop {
            let mut guard = waiter.lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_mut() {
                Some(c) => match c.try_wait() {
                    Ok(Some(status)) => break status.success(),
                    Ok(None) => {}
                    Err(_) => break false,
                },
                None => break false,
            }
            drop(guard);
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let _ = tx.send(Msg::Exit(ok));
    });
    Ok(Stream { rx, child, what })
}

pub struct Setup {
    pub open: bool,
    page: Page,
    root: PathBuf,
    status: Option<Value>,
    /// `dqxi` is missing or could not be started, or its check failed
    tool_error: Option<String>,
    /// the `dqxi` tool that runs every step
    native: Option<PathBuf>,
    stream: Option<Stream>,
    log: Vec<String>,
    /// the last action's result line, shown on its page
    note: Option<(bool, String)>,
    rom_field: String,
    /// (done, total, what) of a running download or import
    progress: Option<(f32, f32, String)>,
    azahar_field: String,
    steps: Vec<StepState>,
    current: Option<usize>,
    build_error: Option<String>,
    build_finished: bool,
    /// after the wizard closes: reload every index (new data on disk) and maybe start the tour
    pub reload: bool,
    /// adding what an older setup left out of a finished project; the editor opens by itself afterwards
    repair: bool,
    pub tour: bool,
    /// make the C of all functions when the editor opens; only when the user ticks it
    pub prepare_c: bool,
}

/// A data build was started and has not come to its end.
fn unfinished(root: &Path) -> bool {
    std::fs::read_to_string(root.join("build").join("setup_state.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .is_some_and(|v| v.get("complete").and_then(Value::as_bool) == Some(false))
}

/// A finished project of version 0.2.0, whose setup had no step for the pictures.
fn incomplete_old(root: &Path) -> bool {
    !unfinished(root) && dqxi_formats::pictures::missing(root)
}

/// Whether this project still needs the first-run setup: no extracted game data, or a data
/// build that was started and never finished.
pub fn needed(root: &Path) -> bool {
    if std::env::var("DQXI_SKIP_SETUP").is_ok_and(|v| v == "1") {
        return false;
    }
    let have = root.join("game_data").join("romfs").is_dir() && root.join("game_assets").join("maps").is_dir();
    !have || unfinished(root) || dqxi_formats::pictures::missing(root)
}

impl Setup {
    pub fn new(root: &Path) -> Self {
        let open = needed(root) || std::env::var("DQXI_SETUP").is_ok_and(|v| v == "1");
        let mut s = Self {
            open,
            page: Page::Welcome,
            root: root.to_path_buf(),
            status: None,
            tool_error: None,
            native: std::env::current_exe().ok(),
            stream: None,
            log: Vec::new(),
            note: None,
            rom_field: String::new(),
            progress: None,
            azahar_field: String::new(),
            steps: vec![StepState::Waiting; BUILD_STEPS.len()],
            current: None,
            build_error: None,
            build_finished: false,
            reload: false,
            repair: false,
            tour: false,
            prepare_c: false,
        };
        if open && incomplete_old(root) {
            s.repair = true;
            s.page = Page::Build;
            s.run(vec!["run".into()], Action::Build);
        } else if open {
            s.check();
        }
        s
    }

    /// Opens the wizard on the first page (command palette).
    pub fn start(&mut self) {
        self.open = true;
        self.page = Page::Welcome;
        self.check();
    }

    /// Opens the wizard on the page that gets the emulator.
    pub fn start_at_emulator(&mut self) {
        self.start();
        self.page = Page::Emulator;
    }

    pub fn busy(&self) -> bool {
        self.stream.is_some()
    }

    fn run(&mut self, args: Vec<String>, what: Action) {
        if self.busy() {
            return;
        }
        if what != Action::Check {
            self.note = None;
        }
        let Some(exe) = self.native.clone() else {
            self.tool_error = Some("DQXI Studio could not find its own program file.".into());
            self.status = None;
            return;
        };
        match spawn(&self.root, &exe, &args, what) {
            Ok(s) => {
                self.tool_error = None;
                if what != Action::Check {
                    self.log.push(format!("> dqxi setup {}", args.join(" ")));
                }
                self.stream = Some(s);
            }
            Err(e) => {
                self.tool_error = Some(format!("{} could not be started ({e}).", exe.shown()));
                self.status = None;
            }
        }
    }

    fn check(&mut self) {
        self.run(vec!["check".into()], Action::Check);
    }

    fn st(&self, path: &[&str]) -> Option<&Value> {
        let mut v = self.status.as_ref()?;
        for key in path {
            v = v.get(*key)?;
        }
        Some(v)
    }

    fn ok(&self, key: &str) -> bool {
        self.st(&[key, "ok"]).and_then(Value::as_bool).unwrap_or(false)
    }

    fn str_of(&self, path: &[&str]) -> String {
        self.st(path).and_then(Value::as_str).unwrap_or("").to_string()
    }

    fn pages(&self) -> Vec<(Page, &'static str)> {
        PAGES.to_vec()
    }

    fn page_done(&self, page: Page) -> bool {
        match page {
            Page::Welcome => true,
            Page::Rom => self.ok("rom"),
            Page::Build | Page::Language => self.ok("data"),
            Page::Emulator => self.ok("emulator"),
            Page::Done => false,
        }
    }

    /// The first page whose requirement is not met yet.
    fn first_open_page(&self) -> Page {
        for (page, _) in &self.pages()[1..] {
            if *page == Page::Emulator {
                break;
            }
            if !self.page_done(*page) {
                return *page;
            }
        }
        Page::Emulator
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(stream) = &self.stream else { return };
        let what = stream.what;
        let mut exit = None;
        let mut lines = Vec::new();
        while let Ok(msg) = stream.rx.try_recv() {
            match msg {
                Msg::Line(l) => lines.push(l),
                Msg::Exit(ok) => exit = Some(ok),
            }
        }
        let had_status = self.status.is_some();
        for line in lines {
            if let Some(json) = line.strip_prefix("@@status ") {
                self.status = serde_json::from_str(json).ok();
                if !had_status
                    && let Some(p) = self.st(&["rom", "path"]).and_then(Value::as_str) {
                        self.rom_field = p.to_string();
                    }
            } else if let Some(rest) = line.strip_prefix("@@step ") {
                let id = rest.split_whitespace().nth(2).unwrap_or("");
                self.current = BUILD_STEPS.iter().position(|(sid, _)| *sid == id);
                if let Some(i) = self.current {
                    self.steps[i] = StepState::Running;
                }
            } else if let Some(rest) = line.strip_prefix("@@done ") {
                self.mark(rest, StepState::Done);
            } else if let Some(rest) = line.strip_prefix("@@skip ") {
                self.mark(rest, StepState::Skipped);
                self.log.push(format!("skipped: {rest}"));
            } else if let Some(rest) = line.strip_prefix("@@fail ") {
                self.mark(rest, StepState::Failed);
                let why = rest.split_once(' ').map(|(_, w)| w).unwrap_or(rest).to_string();
                self.build_error = Some(why);
            } else if let Some(rest) = line.strip_prefix("@@progress ") {
                let mut p = rest.splitn(3, ' ');
                let mut n = || p.next().and_then(|x| x.parse().ok()).unwrap_or(0.0);
                let (done, total) = (n(), n());
                self.progress = Some((done, total, p.next().unwrap_or_default().to_string()));
            } else if line == "@@finished" {
                self.build_finished = true;
            } else if what != Action::Check {
                self.log.push(line);
            } else if !line.trim().is_empty() && self.tool_error.is_none() && self.status.is_none() {
                // the check printed something else: an error message
                self.log.push(line);
            }
        }
        if self.log.len() > 4000 {
            self.log.drain(..self.log.len() - 3000);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
        let Some(ok) = exit else { return };
        self.stream = None;
        self.progress = None;
        match what {
            Action::Check => {
                if self.status.is_none() {
                    let tail = self.log.iter().rev().take(3).cloned().collect::<Vec<_>>();
                    self.tool_error = Some(if tail.is_empty() {
                        "dqxi started but its setup check did not answer.".into()
                    } else {
                        format!("The setup check failed: {}", tail.into_iter().rev().collect::<Vec<_>>().join(" / "))
                    });
                }
            }
            Action::Build => {
                for s in self.steps.iter_mut().filter(|s| **s == StepState::Running) {
                    *s = StepState::Waiting;
                }
                self.current = None;
                if ok && self.build_finished {
                    self.reload = true;
                    self.page = Page::Language;
                    self.open = !std::mem::take(&mut self.repair);
                } else if self.build_error.is_none() {
                    self.build_error = Some("The build stopped. Start it again to continue where it left off.".into());
                }
                self.check();
            }
            _ => {
                self.reload |= what == Action::Translate;
                let last = self.log.iter().rev().find(|l| !l.trim().is_empty()).cloned().unwrap_or_default();
                self.note = Some((ok, last));
                self.check();
            }
        }
    }

    fn mark(&mut self, rest: &str, state: StepState) {
        let id = rest.split_whitespace().next().unwrap_or("");
        if let Some(i) = BUILD_STEPS.iter().position(|(sid, _)| *sid == id) {
            self.steps[i] = state;
        }
    }

    fn cancel(&mut self) {
        if let Some(stream) = &self.stream
            && let Some(child) = stream.child.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                // the build runs the tools as grandchildren: end the whole tree
                dqxi_formats::procs::kill_tree(child.id());
            }
    }

    /// Draws the wizard over the whole window. Returns true while it is open.
    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        if !self.open {
            return false;
        }
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::same(24)))
            .show(ui, |ui| {
                let width = ui.available_width().min(1040.0);
                let pad = ((ui.available_width() - width) / 2.0).max(0.0);
                ui.horizontal_top(|ui| {
                    ui.add_space(pad);
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        ui.horizontal(|ui| {
                            let (logo, _) = ui.allocate_exact_size(egui::Vec2::splat(28.0), egui::Sense::hover());
                            crate::ui::widgets::paint_app_logo(ui.painter(), logo);
                            ui.add_space(4.0);
                            ui.label(egui::RichText::new("DQXI Studio setup").size(22.0).color(theme::TEXT).strong());
                        });
                        ui.add_space(14.0);
                        ui.horizontal_top(|ui| {
                            self.sidebar(ui);
                            ui.add_space(18.0);
                            ui.vertical(|ui| {
                                egui::Frame::new()
                                    .fill(theme::BG_PANEL)
                                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                                    .corner_radius(8.0)
                                    .inner_margin(egui::Margin::same(20))
                                    .show(ui, |ui| {
                                        let height = (ui.available_height() - 20.0).max(360.0);
                                        ui.set_min_height(height);
                                        ui.set_width(ui.available_width());
                                        // long pages (the build step list, the tool output) scroll inside the panel
                                        egui::ScrollArea::vertical()
                                            .id_salt(("setup_page", self.page as u8))
                                            .max_height(height)
                                            .auto_shrink([false, false])
                                            .show(ui, |ui| self.page_ui(ui));
                                    });
                            });
                        });
                    });
                });
            });
        self.open
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.vertical(|ui| {
            ui.set_width(220.0);
            for (n, (page, title)) in self.pages().iter().enumerate() {
                let here = *page == self.page;
                let done = self.page_done(*page) && *page != Page::Welcome;
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(220.0, 34.0), egui::Sense::click());
                let p = ui.painter_at(rect);
                if here {
                    p.rect_filled(rect, 6.0, theme::BG_SELECT);
                } else if resp.hovered() {
                    p.rect_filled(rect, 6.0, theme::BG_HOVER);
                }
                let dot = egui::pos2(rect.left() + 18.0, rect.center().y);
                let fill = if done { theme::OK } else if here { theme::ACCENT } else { theme::BG_RAISED };
                if done {
                    mark(&p, dot, 10.0, Mark::Tick);
                } else {
                    p.circle_filled(dot, 10.0, fill);
                    p.text(dot, egui::Align2::CENTER_CENTER, format!("{}", n + 1), egui::FontId::proportional(11.0),
                           if here { theme::BG } else { theme::TEXT_DIM });
                }
                p.text(egui::pos2(rect.left() + 38.0, rect.center().y), egui::Align2::LEFT_CENTER, *title,
                       egui::FontId::proportional(13.5), if here { theme::TEXT } else { theme::TEXT_DIM });
                if resp.clicked() && !self.busy() {
                    self.page = *page;
                }
                ui.add_space(2.0);
            }
        });
    }

    fn nav(&mut self, ui: &mut egui::Ui, next_enabled: bool, next_label: &str) {
        ui.add_space(16.0);
        ui.separator();
        ui.horizontal(|ui| {
            let pages = self.pages();
            let index = pages.iter().position(|(p, _)| *p == self.page).unwrap_or(0);
            if index > 0 && ui.add_enabled(!self.busy(), egui::Button::new("Back")).clicked() {
                self.page = pages[index - 1].0;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let next = ui.add_enabled(next_enabled && !self.busy(), theme::filled_button(next_label, theme::ACCENT));
                if next.clicked() && index + 1 < pages.len() {
                    self.page = pages[index + 1].0;
                }
            });
        });
    }

    fn status_line(ui: &mut egui::Ui, ok: bool, text: impl Into<String>) {
        ui.horizontal_top(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
            mark(ui.painter(), rect.center(), 7.0, if ok { Mark::Tick } else { Mark::Cross });
            ui.add(egui::Label::new(egui::RichText::new(text.into()).color(theme::TEXT)).wrap());
        });
    }

    /// Something optional that is not there: no error.
    fn left_out(ui: &mut egui::Ui, text: &str) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
            mark(ui.painter(), rect.center(), 7.0, Mark::Dash);
            ui.label(theme::dim_label(text));
        });
    }

    fn body(ui: &mut egui::Ui, text: &str) {
        ui.label(egui::RichText::new(text).color(theme::TEXT_DIM).size(13.0));
        ui.add_space(6.0);
    }

    fn note_ui(&self, ui: &mut egui::Ui) {
        // successes show up in the page's own status lines; only failures need the tool's words
        if let Some((false, text)) = &self.note
            && !text.is_empty() {
                ui.add_space(6.0);
                Self::status_line(ui, false, text.clone());
            }
        if self.busy() {
            ui.add_space(6.0);
            if let Some((done, total, what)) = self.progress.as_ref().filter(|p| p.1 > 0.0) {
                ui.add(egui::ProgressBar::new(done / total).text(format!("{what}  {done:.0} / {total:.0}")));
                return;
            }
            let what = self.progress.as_ref().map_or("Working\u{2026}", |p| &p.2);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(theme::dim_label(what));
            });
        }
    }

    fn log_ui(&self, ui: &mut egui::Ui, height: f32) {
        egui::Frame::new()
            .fill(theme::BG_INPUT)
            .corner_radius(4.0)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical()
                    .id_salt("setup_log")
                    .max_height(height)
                    .auto_shrink([false, true])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        let start = self.log.len().saturating_sub(400);
                        for line in &self.log[start..] {
                            ui.label(egui::RichText::new(line).monospace().size(11.0).color(theme::MONO));
                        }
                    });
            });
    }

    fn page_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(err) = self.tool_error.clone()
            && self.page != Page::Welcome {
                self.tool_missing_ui(ui, &err);
                return;
            }
        match self.page {
            Page::Welcome => self.welcome(ui),
            Page::Rom => self.rom(ui),
            Page::Build => self.build(ui),
            Page::Language => self.language(ui),
            Page::Emulator => self.emulator(ui),
            Page::Done => self.done(ui),
        }
    }

    fn welcome(&mut self, ui: &mut egui::Ui) {
        ui.label(theme::heading("Welcome! Let's get your project ready."));
        ui.add_space(8.0);
        Self::body(ui, "DQXI Studio edits Dragon Quest XI for the 3DS: levels, characters, monsters, items, \
                        dialogue, music and more. It comes without the game. Before the \
                        editor can show anything, it builds its own copy of the game data from your cartridge. \
                        This page walks you through that once; after that the editor opens straight away.");
        ui.add_space(6.0);
        ui.label(theme::accent("You will need"));
        ui.add_space(4.0);
        let needs = [
            ("Your own game dump", "a decrypted .3ds image of Dragon Quest XI (Japanese 3DS cartridge, CTR-P-BTZJ), made from a cartridge you own. The setup only reads it."),
            ("About 25 GB of free disk space", "for the extracted game files and the editable copies."),
            ("5 to 15 minutes, once", "the data build runs on its own; you can leave it and come back."),
        ];
        for (title, text) in needs {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("\u{2022}").color(theme::ACCENT));
                ui.label(egui::RichText::new(format!("{title}:")).color(theme::TEXT).strong());
                ui.label(egui::RichText::new(text).color(theme::TEXT_DIM));
            });
        }
        ui.add_space(8.0);
        Self::body(ui, "Nothing else has to be installed, and nothing is uploaded anywhere. An English translation and an \
                        emulator are optional downloads, only made when you click their buttons.");
        if let Some(free) = self.st(&["disk", "free_gb"]).and_then(Value::as_f64) {
            let ok = self.ok("disk");
            Self::status_line(ui, ok, format!("{free:.0} GB free on this drive"));
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.busy(), theme::filled_button("Get started", theme::ACCENT)).clicked() {
                self.page = self.first_open_page();
            }
            if self.busy() {
                ui.spinner();
            }
            ui.add_space(12.0);
            if crate::ui::widgets::btn(ui, "Skip setup for now").on_hover_text("Opens the editor without game data. The wizard comes back on the next start until the data is built; it is also under Help \u{2192} Setup wizard").clicked() {
                self.open = false;
            }
        });
    }

    fn tool_missing_ui(&mut self, ui: &mut egui::Ui, err: &str) {
        ui.label(theme::heading("The setup tool is not ready"));
        ui.add_space(8.0);
        Self::status_line(ui, false, err);
        ui.add_space(6.0);
        Self::body(ui, "DQXI Studio starts itself a second time for each setup step. If that is blocked, a virus \
                        scanner may be holding it back: allow DQXI Studio there, or download it again.");
        if !self.log.is_empty() {
            self.log_ui(ui, 120.0);
        }
        ui.add_space(8.0);
        if ui.add_enabled(!self.busy(), egui::Button::new("Check again")).clicked() {
            self.log.clear();
            self.native = std::env::current_exe().ok();
            self.check();
        }
    }

    /// Japanese, or one of the two English patches: who made which has to be plain before choosing.
    fn language(&mut self, ui: &mut egui::Ui) {
        use dqxi_formats::{game_version, wtt};
        ui.label(theme::heading("Which game do you want to edit?"));
        ui.add_space(8.0);
        Self::body(ui, "The 3DS game only came out in Japanese. The editor can work on it as it is, or on one of two separate \
                        English fan translations. You can switch any time in the Game menu at the top right.");
        let built = self.ok("data");
        let active = self.str_of(&["version", "active"]);
        let choices = [
            (wtt::NAME, wtt::LABEL, "Download and use"),
            ("en", game_version::EN_LABEL, "Download and use"),
            ("original", "Original (Japanese)", "Use this"),
        ];
        for (name, label, action) in choices {
            egui::Frame::new().fill(theme::BG_RAISED).corner_radius(6.0).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(label).color(theme::TEXT).size(14.0).strong());
                    if let Some(kind) = game_version::made_by(name) {
                        ui.label(egui::RichText::new(kind).size(11.0).color(if name == wtt::NAME { theme::OK } else { theme::ACCENT }));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if active == name {
                            ui.label(egui::RichText::new("In use").color(theme::OK));
                        } else if ui.add_enabled(built && !self.busy(), egui::Button::new(action)).clicked() {
                            self.log.clear();
                            self.run(vec!["translate".into(), name.into()], Action::Translate);
                        }
                    });
                });
                ui.label(theme::dim_label(game_version::origin(name).unwrap_or("The retail game, untouched")));
                if name == wtt::NAME {
                    ui.label(theme::faint_label(format!("Translated by {}. Comes from their own page and stays their work.", wtt::TEAM)));
                    if ui.link("Their GitHub page").clicked() {
                        crate::ui::widgets::open_in_browser(wtt::PAGE);
                    }
                }
            });
            ui.add_space(6.0);
        }
        if !built {
            ui.label(theme::dim_label("Build the game data first."));
        }
        self.note_ui(ui);
        if matches!(self.note, Some((false, _))) {
            self.log_ui(ui, 140.0);
        }
        self.nav(ui, true, "Next");
    }

    fn rom(&mut self, ui: &mut egui::Ui) {
        ui.label(theme::heading("Your game dump"));
        ui.add_space(8.0);
        Self::body(ui, "Choose the decrypted cartridge image of Dragon Quest XI (Japanese 3DS release, \
                        CTR-P-BTZJ). No game files come with this project, so you need a dump of a cartridge \
                        you own.");
        egui::CollapsingHeader::new(theme::dim_label("How do I make one?"))
            .id_salt("setup_dump_help")
            .default_open(!self.ok("rom"))
            .show(ui, |ui| {
                for line in [
                    "1. On a 3DS with custom firmware, start GodMode9 (hold Start while powering on).",
                    "2. Insert the cartridge and open [C:] GAMECART.",
                    "3. Select the .3ds file (the full one, not .trim.3ds) and copy it to 0:/gm9/out.",
                    "4. If this page then says the image is encrypted: in GodMode9, select the copied file \u{2192} \
                     NCSD image options \u{2192} Decrypt file (SD output).",
                    "5. Copy the file from the SD card's gm9/out folder to this PC (about 4 GB).",
                ] {
                    ui.label(egui::RichText::new(line).color(theme::TEXT_DIM));
                }
            });
        ui.add_space(8.0);
        let mut field = std::mem::take(&mut self.rom_field);
        let changed = file_pick::path_field(ui, "setup_rom", &mut field, r"D:\dumps\DQXI.3ds", "Choose your Dragon Quest XI dump",
                                            Pick::File("3DS cartridge image (*.3ds;*.cci)|*.3ds;*.cci|All files (*.*)|*.*"), f32::INFINITY);
        // a file picked with Browse… is checked at once; a typed path on the button
        let picked = changed && !ui.ctx().memory(|m| m.focused().is_some());
        ui.horizontal(|ui| {
            let check = ui.add_enabled(!field.trim().is_empty() && !self.busy(), egui::Button::new("Check and use this file"));
            if (check.clicked() || picked) && !field.trim().is_empty() {
                self.run(vec!["set-rom".into(), field.trim().into()], Action::SetRom);
            }
        });
        self.rom_field = field;
        ui.add_space(6.0);
        if self.ok("rom") {
            let product = self.str_of(&["rom", "product"]);
            Self::status_line(ui, true, format!("{product}: decrypted Dragon Quest XI image, {}", self.str_of(&["rom", "path"])));
        } else if let Some((false, why)) = &self.note {
            Self::status_line(ui, false, why.clone());
        } else {
            let problem = self.str_of(&["rom", "problem"]);
            if !problem.is_empty() {
                ui.label(theme::dim_label(problem));
            }
        }
        if self.busy() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(theme::dim_label("Checking the file\u{2026}"));
            });
        }
        let done = self.page_done(Page::Rom);
        self.nav(ui, done, "Next");
    }

    fn build(&mut self, ui: &mut egui::Ui) {
        ui.label(theme::heading("Build the game data"));
        ui.add_space(8.0);
        let running = self.stream.as_ref().is_some_and(|s| s.what == Action::Build);
        let done_ids: Vec<String> = self
            .st(&["data", "steps_done"])
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
            .unwrap_or_default();
        if !running {
            for (i, (id, _)) in BUILD_STEPS.iter().enumerate() {
                if done_ids.iter().any(|d| d == id) {
                    self.steps[i] = StepState::Done;
                }
            }
        }
        let all_done = self.ok("data");
        if all_done && !running {
            Self::status_line(ui, true, "The game data is built.");
        } else if self.repair {
            Self::body(ui, "The setup of version 0.2.0 left out the item icons, monster pictures and other 2D pictures. \
                            They are added to your project now, which takes a minute or two. Your edits are not touched, \
                            and the editor opens when it is done.");
        } else {
            Self::body(ui, &format!("This unpacks your dump into game_data/ and converts everything into the formats the \
                            editor reads (game_assets/). It takes roughly {} depending on the PC \
                            and needs no input. You can close the window at any time: the next start continues \
                            where it stopped.", "5 to 15 minutes"));
            let free = self.st(&["disk", "free_gb"]).and_then(Value::as_f64).unwrap_or(0.0);
            if !self.ok("disk") {
                Self::status_line(ui, false, format!("Only {free:.0} GB free; about 25 GB are needed."));
            }
        }
        ui.add_space(6.0);
        let finished = self.steps.iter().filter(|s| matches!(s, StepState::Done | StepState::Skipped)).count();
        let frac = finished as f32 / BUILD_STEPS.len() as f32;
        let label = match self.current.filter(|_| running) {
            Some(i) => format!("{} / {}   {}", finished + 1, BUILD_STEPS.len(), BUILD_STEPS[i].1),
            None => format!("{finished} / {} steps", BUILD_STEPS.len()),
        };
        ui.add(egui::ProgressBar::new(frac).corner_radius(4.0).text(label));
        if let Some(err) = &self.build_error {
            ui.add_space(6.0);
            Self::status_line(ui, false, err.clone());
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if running {
                if crate::ui::widgets::btn(ui, "Stop").on_hover_text("Stops after killing the current tool; start again to continue").clicked() {
                    self.cancel();
                }
                ui.spinner();
            } else if !all_done {
                let any = !done_ids.is_empty() || self.build_error.is_some();
                let text = if any { "Continue the build" } else { "Start the build" };
                let ready = self.ok("rom");
                if ui.add_enabled(!self.busy() && ready, theme::filled_button(text, theme::ACCENT)).clicked() {
                    self.build_error = None;
                    self.build_finished = false;
                    self.log.clear();
                    self.run(vec!["run".into()], Action::Build);
                }
                if !ready {
                    ui.label(theme::dim_label("finish the earlier pages first"));
                }
            } else if ui.add_enabled(!self.busy(), egui::Button::new("Rebuild everything")).on_hover_text("Runs every step again from your dump").clicked() {
                self.steps = vec![StepState::Waiting; BUILD_STEPS.len()];
                self.log.clear();
                self.run(vec!["run".into(), "--redo".into()], Action::Build);
            }
        });
        if !self.log.is_empty() {
            ui.add_space(8.0);
            egui::CollapsingHeader::new(theme::dim_label("Details (tool output)"))
                .id_salt("setup_build_log")
                .default_open(self.build_error.is_some())
                .show(ui, |ui| self.log_ui(ui, 220.0));
        }
        ui.add_space(10.0);
        egui::Grid::new("setup_steps").num_columns(2).min_col_width(16.0).spacing([8.0, 3.0]).show(ui, |ui| {
            for (i, (_, title)) in BUILD_STEPS.iter().enumerate() {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                let c = rect.center();
                match self.steps[i] {
                    StepState::Waiting => {
                        ui.painter().circle_stroke(c, 5.5, egui::Stroke::new(1.2, theme::TEXT_FAINT));
                    }
                    StepState::Running => {
                        ui.painter().circle_filled(c, 6.0, theme::ACCENT);
                    }
                    StepState::Done => mark(ui.painter(), c, 7.0, Mark::Tick),
                    StepState::Skipped => mark(ui.painter(), c, 7.0, Mark::Dash),
                    StepState::Failed => mark(ui.painter(), c, 7.0, Mark::Cross),
                }
                ui.label(egui::RichText::new(*title).color(if self.steps[i] == StepState::Running { theme::TEXT } else { theme::TEXT_DIM }));
                ui.end_row();
            }
        });
        let done = self.page_done(Page::Build) && !running;
        self.nav(ui, done, "Next");
    }

    fn emulator(&mut self, ui: &mut egui::Ui) {
        ui.label(theme::heading("Emulator (optional)"));
        ui.add_space(8.0);
        Self::body(ui, "Play starts your mod in Azahar, a 3DS emulator, with the project's own settings \
                        and saves. Editing works without it. You can skip this now: Play asks for it, and it is \
                        under Help > Setup wizard.");
        let ok = self.ok("emulator");
        if ok {
            Self::status_line(ui, true, "Azahar is set up for this project.");
        } else {
            Self::left_out(ui, "Not set up yet");
        }
        if !ok {
            ui.add_space(8.0);
            if self.azahar_field.is_empty() {
                self.azahar_field = self.str_of(&["emulator", "source"]);
            }
            if ui.add_enabled(!self.busy(), theme::filled_button("Download and set up Azahar", theme::ACCENT)).on_hover_text("Azahar 2126.2 from github.com/azahar-emu/azahar").clicked() {
                self.run(vec!["emulator".into(), "--download".into()], Action::Emulator);
            }
            ui.add_space(8.0);
            ui.label(theme::dim_label("Or use an Azahar you already have (the folder that contains azahar.exe):"));
            let mut field = std::mem::take(&mut self.azahar_field);
            file_pick::path_field(ui, "setup_azahar", &mut field, r"C:\azahar", "Choose the Azahar folder", Pick::Folder, 460.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!field.trim().is_empty() && !self.busy(), egui::Button::new("Use this folder")).clicked() {
                    self.run(vec!["emulator".into(), "--source".into(), field.trim().into()], Action::Emulator);
                }
            });
            self.azahar_field = field;
        }
        self.note_ui(ui);
        if self.busy() || matches!(self.note, Some((false, _))) {
            self.log_ui(ui, 140.0);
        }
        self.nav(ui, true, if ok { "Next" } else { "Skip for now" });
    }

    fn done(&mut self, ui: &mut egui::Ui) {
        let ready = self.page_done(Page::Build);
        ui.label(theme::heading(if ready { "You're all set" } else { "Almost there" }));
        ui.add_space(8.0);
        if ready {
            Self::body(ui, "The editor opens on the home page. Pick what you want to change. Saving puts your edits \
                            into your mod; the original game files are never touched. \
                            The two-minute tour shows where everything is.");
        } else {
            Self::status_line(ui, false, "The game data is not built yet, so most of the editor will be empty.");
        }
        let pages = self.pages();
        for (page, title) in &pages[1..pages.len() - 1] {
            if *page == Page::Emulator && !self.page_done(*page) {
                Self::left_out(ui, "Emulator: not set up. Play asks for it when you need it.");
            } else {
                Self::status_line(ui, self.page_done(*page), *title);
            }
        }
        if ready {
            ui.add_space(10.0);
            let e = dqxi_decomp::engine::typical(crate::ui::panels::code_prepare::free_memory());
            ui.checkbox(&mut self.prepare_c, "Prepare the C of all functions of the game (optional)");
            Self::body(ui, &format!(
                "Only for searching the game's code. It takes {} on this computer while you work, and about {} on the disk. \
                 Without it, each function is turned into C when you open it. You can also start it later in Engine Code.",
                crate::ui::panels::code_prepare::about(e.time), crate::utils::human_size(e.bytes)));
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.add(theme::filled_button("Open the editor and take the tour", theme::ACCENT)).clicked() {
                self.open = false;
                self.tour = true;
                self.reload = true;
            }
            if crate::ui::widgets::btn(ui, "Just open the editor").clicked() {
                self.open = false;
                self.reload = true;
            }
        });
        ui.add_space(14.0);
        ui.label(theme::faint_label(
            "Run this wizard again any time: Help \u{2192} Setup wizard. Paths are kept in local_paths.json; \
             the command-line version is DQXI-Studio.exe --cli setup.",
        ));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_build_the_user_stopped_is_no_old_project() {
        let root = std::env::temp_dir().join(format!("dqxi_setup_{}", std::process::id()));
        for d in ["game_data/romfs/ui/item", "game_assets/maps", "build"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let state = |s: &str| std::fs::write(root.join("build/setup_state.json"), s).unwrap();
        // stopped after the files were unpacked: the wizard goes on, with all its pages
        state(r#"{"complete": false}"#);
        assert!(super::unfinished(&root) && !super::incomplete_old(&root));
        state(r#"{"complete": true}"#);
        assert!(!super::unfinished(&root) && super::incomplete_old(&root));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
