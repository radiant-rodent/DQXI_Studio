//! Export & Play: turn the `mod/` workspace into something a real 3DS can run,
//! boot it in this project's own Azahar, and undo individual files.
//!
//! Everything runs in-process: the exporter is `dqxi_formats::export_mod` (RomFS IVFC hashes, ExeFS
//! superblock, NCSD partition table, Luma folder, `code.ips`), interactive Play is
//! `dqxi_formats::azahar::launch_project_azahar`, and the title-screen smoke test is
//! `dqxi_formats::emu::boot`: it installs the LayeredFS overlay, presses START at the end of the opening
//! movie and reports title / crash / hang with a screenshot, as `docs/agents/TESTING_EMULATOR.md` documents.
//! This panel is the driver, the pre-flight check and the human-readable log.

use dqxi_formats::paths::Shown;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui;
use serde::{Deserialize, Serialize};

use dqxi_formats::start_here;
use super::editor::play_spot::PlaySpot;
use crate::app::ViewerApp;
use crate::theme;
use crate::utils::{human_size, project_root};

/// Program ID of the retail cartridge (`original/ncch0_header.bin` at 0x118).
/// Used only as a fallback; the exporter's own report is preferred.
const TITLE_ID_FALLBACK: &str = "0004000000199200";
/// Uncompressed `.text+.rodata+.data` size; the ExHeader declares it, so a
/// different size would produce a cartridge whose code region no longer fits.
const CODE_SIZE: u64 = 7_090_176;

// ---------------------------------------------------------------------------
// persisted settings
// ---------------------------------------------------------------------------
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `luma`, `3ds` or `cia` (fakesigned, installs on custom firmware via FBI).
    pub target: String,
    /// Relative to the project root unless absolute.
    pub out_dir: String,
    /// SD card root, e.g. `E:\`. Used by "Copy to SD".
    pub sd_card: String,
    /// Stop as soon as the title screen is live and show the screenshot. Named anew on disk: up to 0.2.5 it was on
    /// unless switched off, so Play closed the game again.
    #[serde(rename = "only_boot")]
    pub smoke: bool,
    /// A name from `third_party/emutest/saves/`, "" for the test save, or `NO_SAVE`.
    pub save: String,
    /// Real seconds to wait for the title screen (the game runs 10-20x).
    pub seconds: f64,
    /// `vulkan`, `opengl` or `software`; Vulkan is fastest but has known
    /// Azahar-side bugs in this game, so OpenGL is offered as a fallback.
    pub gpu: String,
    /// Play on an Old 3DS or 2DS, which has no C-stick, ZL and ZR.
    pub old_3ds: bool,
    /// Also run the slow whole-tree asset validators (~85 s on this machine).
    pub deep_assets: bool,
    /// Play always starts at the title screen instead of in the open level.
    pub title: bool,
    /// the save such a run starts with (`start_here::Slot::id`), or "" for the test save
    pub here_save: String,
    /// For the `.3ds` target: build/validate `romfs.bin` only (fast check).
    pub no_rom: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            target: "luma".into(),
            out_dir: "out".into(),
            sd_card: String::new(),
            smoke: false,
            save: String::new(),
            seconds: 120.0,
            gpu: "opengl".into(), // Vulkan crashes Azahar at boot on some drivers
            old_3ds: false,
            deep_assets: false,
            no_rom: false,
            title: false,
            here_save: String::new(),
        }
    }
}

/// `Settings::save` for a start without any save
const NO_SAVE: &str = "-";

impl Settings {
    /// The save a start from the title screen has on its card.
    fn boot_save(&self) -> Option<String> {
        match self.save.as_str() {
            NO_SAVE => None,
            "" => Some(start_here::TEST_SAVE.into()),
            name => Some(name.into()),
        }
    }

    fn path(root: &Path) -> PathBuf {
        root.join("editor_projects").join("playtest_settings.json")
    }

    fn load(root: &Path) -> Self {
        std::fs::read_to_string(Self::path(root))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self, root: &Path) {
        let path = Self::path(root);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, text);
        }
    }

    fn out_path(&self, root: &Path) -> PathBuf {
        let p = PathBuf::from(self.out_dir.trim());
        dqxi_formats::projects::tidy(&if p.is_absolute() { p } else { root.join(p) })
    }
}

// ---------------------------------------------------------------------------
// background jobs
// ---------------------------------------------------------------------------
pub enum JobMsg {
    Line(String),
    Checks(Vec<CheckRow>),
    Screenshot(PathBuf),
    Verdict(serde_json::Value),
    Finished { ok: bool, summary: String },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Export,
    Play,
    Checks,
    CopyToSd,
    StopEmulator,
}

impl JobKind {
    fn label(self) -> &'static str {
        match self {
            JobKind::Export => "Export",
            JobKind::Play => "Play",
            JobKind::Checks => "Pre-flight checks",
            JobKind::CopyToSd => "Copy to SD",
            JobKind::StopEmulator => "Stop emulator",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CheckLevel {
    Ok,
    Warn,
    Error,
}

pub struct CheckRow {
    pub level: CheckLevel,
    pub label: String,
    pub detail: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChangeKind {
    Modified,
    Added,
    Unchanged,
    Code,
}

pub struct ChangeRow {
    pub rel: String,
    pub kind: ChangeKind,
    pub mod_path: PathBuf,
    pub mod_size: u64,
    pub original_size: Option<u64>,
    pub original: Option<PathBuf>,
    pub note: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    ExportPlay,
    Changes,
    Settings,
}

/// A button in the panel that needs `&mut ViewerApp` (filesystem + settings),
/// collected while the panel itself is mutably borrowed, then applied after the
/// draw. This keeps every egui closure's borrow short and obvious.
enum Action {
    Export,
    Play,
    Checks,
    CopyToSd,
    StopEmulator,
    StopAndRescan,
    /// show what is different in this file
    Look(usize),
    Revert(usize),
}

pub struct PlaytestPanel {
    tab: Tab,
    settings: Settings,
    last_save_error: Option<String>,
    log: Vec<String>,
    job: Option<Receiver<JobMsg>>,
    job_kind: Option<JobKind>,
    job_started: Option<Instant>,
    running: bool,
    summary: String,
    summary_bad: bool,
    checks: Vec<CheckRow>,
    changes: Vec<ChangeRow>,
    changes_scanned: bool,
    changes_filter: String,
    pending_revert: Option<usize>,
    saves: Vec<String>,
    saves_scanned: bool,
    screenshot: Option<PathBuf>,
    verdict: Option<serde_json::Value>,
    screenshot_note: Option<String>,
    pub tools: crate::ui::panels::playtest_tools::PlaytestTools,
    /// the last run started in a level
    in_level: bool,
    here_saves: Option<Vec<dqxi_formats::start_here::Slot>>,
    /// where the next Play starts; none for the title screen
    pub start_at: Option<super::editor::play_spot::PlaySpot>,
    /// tests: the runs that would have started (true = Play); nothing is exported or booted
    #[cfg(test)]
    pub started: Vec<bool>,
    #[cfg(test)]
    pub started_at: Option<dqxi_formats::start_here::Spot>,
}

impl Default for PlaytestPanel {
    fn default() -> Self {
        let root = project_root();
        Self {
            tab: Tab::ExportPlay,
            settings: Settings::load(&root),
            last_save_error: None,
            log: vec!["Nothing run yet. Press Play to try your changes, or Export to build them for a 3DS.".into()],
            job: None,
            job_kind: None,
            job_started: None,
            running: false,
            summary: String::new(),
            summary_bad: false,
            checks: Vec::new(),
            changes: Vec::new(),
            changes_scanned: false,
            changes_filter: String::new(),
            pending_revert: None,
            saves: Vec::new(),
            saves_scanned: false,
            screenshot: None,
            verdict: None,
            screenshot_note: None,
            tools: Default::default(),
            in_level: false,
            here_saves: None,
            start_at: None,
            #[cfg(test)]
            started: Vec::new(),
            #[cfg(test)]
            started_at: None,
        }
    }
}

impl PlaytestPanel {
    /// F5: forget transient results; the user's settings stay put.
    pub fn reset(&mut self) {
        if self.running {
            return;
        }
        self.log.clear();
        self.log.push("Refreshed.".into());
        self.checks.clear();
        self.changes.clear();
        self.changes_scanned = false;
        self.pending_revert = None;
        self.saves.clear();
        self.saves_scanned = false;
        self.screenshot = None;
        self.verdict = None;
        self.screenshot_note = None;
        self.summary.clear();
        self.summary_bad = false;
    }

    pub fn summary(&self) -> String {
        if self.running {
            return match self.job_kind {
                Some(kind) => format!("{} running\u{2026}", kind.label()),
                None => "working\u{2026}".into(),
            };
        }
        if self.changes_scanned {
            let changed = self
                .changes
                .iter()
                .filter(|r| matches!(r.kind, ChangeKind::Modified | ChangeKind::Added | ChangeKind::Code))
                .count();
            return format!("{changed} changed file(s) in the mod workspace");
        }
        "export & play".into()
    }

    /// Shows the page an export or Play reports on.
    pub fn show_run(&mut self) {
        self.tab = Tab::ExportPlay;
    }

    pub fn starts_in_level(&self) -> bool {
        !self.settings.title
    }

    pub fn running(&self) -> bool {
        self.running
    }

    fn begin_job(&mut self, kind: JobKind, first: String) -> Option<Sender<JobMsg>> {
        if self.running || self.job.is_some() {
            return None;
        }
        let (tx, rx) = channel();
        self.job = Some(rx);
        self.job_kind = Some(kind);
        self.job_started = Some(Instant::now());
        self.running = true;
        self.summary.clear();
        self.summary_bad = false;
        // Never leave the previous run's title screenshot next to a new export.
        if matches!(kind, JobKind::Export | JobKind::Play) {
            self.screenshot = None;
            self.verdict = None;
            self.screenshot_note = None;
        }
        self.log.clear();
        self.log.push(first);
        Some(tx)
    }

    pub fn start_export(&mut self, root: &Path, play_after: bool) {
        self.start_export_dir(root, root.join("mod"), play_after, None);
    }

    pub fn start_play_test_build(&mut self, root: &Path) {
        self.start_export_dir(
            root,
            root.join("build").join("test_mod"),
            true,
            Some("Play test build (exports build/test_mod, then boots Azahar)\u{2026}"),
        );
    }

    fn start_export_dir(&mut self, root: &Path, mod_dir: PathBuf, play_after: bool, custom_banner: Option<&str>) {
        #[cfg(test)]
        if true {
            self.started_at = self.start_at.take().filter(|_| play_after).map(|s| s.spot);
            self.started.push(play_after);
            return;
        }
        let kind = if play_after { JobKind::Play } else { JobKind::Export };
        let target = if play_after {
            "luma".to_string()
        } else {
            self.settings.target.clone()
        };
        let banner = custom_banner.map(str::to_string).unwrap_or_else(|| {
            format!(
                "{}{} \u{2014} validating the mod workspace\u{2026}",
                kind.label(),
                if play_after { " (exports Luma, then boots Azahar)" } else { "" }
            )
        });
        let Some(tx) = self.begin_job(kind, banner) else {
            return;
        };
        let root = root.to_path_buf();
        let settings = self.settings.clone();
        let here = self.start_at.take().filter(|_| play_after);
        self.in_level = here.is_some();
        std::thread::spawn(move || {
            run_export_job(root, mod_dir, settings, target, play_after, here, tx);
        });
    }

    pub fn start_checks(&mut self, root: &Path) {
        let Some(tx) = self.begin_job(JobKind::Checks, "Running the pre-flight checks\u{2026}".into())
        else {
            return;
        };
        let root = root.to_path_buf();
        let settings = self.settings.clone();
        std::thread::spawn(move || {
            let _ = tx.send(JobMsg::Line("Checking the mod workspace against the retail RomFS\u{2026}".into()));
            let rows = validate_workspace(&root, &settings, &tx);
            let errors = rows.iter().filter(|r| r.level == CheckLevel::Error).count();
            let _ = tx.send(JobMsg::Checks(rows));
            let _ = tx.send(JobMsg::Finished {
                ok: errors == 0,
                summary: if errors == 0 {
                    "Checks passed. Export would not be blocked.".into()
                } else {
                    format!("{errors} error(s) would block an export.")
                },
            });
        });
    }

    pub fn start_copy_to_sd(&mut self, root: &Path) {
        let sd = self.settings.sd_card.trim().to_string();
        if sd.is_empty() {
            self.summary = "Set the SD card path in Settings first.".into();
            self.summary_bad = true;
            return;
        }
        let Some(tx) = self.begin_job(JobKind::CopyToSd, format!("Copying the Luma folder to {sd}\u{2026}"))
        else {
            return;
        };
        let root = root.to_path_buf();
        let settings = self.settings.clone();
        std::thread::spawn(move || copy_to_sd_job(root, settings, sd, tx));
    }

    pub fn start_stop_emulator(&mut self, root: &Path) {
        let Some(tx) = self.begin_job(JobKind::StopEmulator, "Asking the emulator session to stop\u{2026}".into())
        else {
            return;
        };
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            let paths = dqxi_formats::emu::Paths::new(&root);
            if let Some(msg) = dqxi_formats::emu::stop_ctl_session(&paths) {
                let _ = tx.send(JobMsg::Line(msg));
            }
            // The session file only knows the run that wrote it. A boot the harness lost track of (or a crashed
            // run) leaves a real azahar.exe holding the user dir and the fixed RPC port, and the next Play then
            // fails with "emulator exited during boot": stop every instance of this project's emulator binary.
            dqxi_formats::emu::kill_test_emulators(&paths);
            let _ = tx.send(JobMsg::Finished {
                ok: true,
                summary: "Stopped the project's Azahar (the step-by-step session and any leftover boot).".into(),
            });
        });
    }

    /// Each frame. How a run that started in a level went, once it is through.
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<Result<String, String>> {
        let mut finished: Option<(bool, String)> = None;
        if let Some(rx) = &self.job {
            loop {
                match rx.try_recv() {
                    Ok(JobMsg::Line(line)) => {
                        self.log.push(line);
                        if self.log.len() > 1500 {
                            self.log.remove(0);
                        }
                    }
                    Ok(JobMsg::Checks(rows)) => self.checks = rows,
                    Ok(JobMsg::Screenshot(path)) => self.screenshot = Some(path),
                    Ok(JobMsg::Verdict(value)) => self.verdict = Some(value),
                    Ok(JobMsg::Finished { ok, summary }) => {
                        finished = Some((ok, summary));
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        finished = Some((false, "the background job stopped without a result".into()));
                        break;
                    }
                }
            }
        }
        if let Some((ok, summary)) = finished {
            self.running = false;
            self.job = None;
            self.job_kind = None;
            self.summary = summary;
            self.summary_bad = !ok;
            // A finished job usually changed the mod workspace or the log files.
            self.changes_scanned = false;
            let text = self.summary.clone();
            return std::mem::take(&mut self.in_level).then_some(if ok { Ok(text) } else { Err(text) });
        }
        if self.running {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        None
    }

    fn save_settings(&mut self, root: &Path) {
        self.settings.save(root);
        self.last_save_error = None;
    }

    fn revert(&mut self, root: &Path, index: usize) {
        let Some(row) = self.changes.get(index) else { return };
        let path = row.mod_path.clone();
        let rel = row.rel.clone();
        match std::fs::remove_file(&path) {
            Ok(()) => {
                prune_empty_dirs(root, path.parent());
                self.log.push(format!("Reverted {rel}: the override was deleted, the retail file applies again."));
                self.summary = format!("Reverted {rel}");
                self.summary_bad = false;
            }
            Err(err) => {
                self.log.push(format!("ERROR: could not revert {}: {err}", path.shown()));
                self.summary = format!("Could not revert {rel}: {err}");
                self.summary_bad = true;
            }
        }
        self.pending_revert = None;
        self.changes = scan_changes(root);
        self.changes_scanned = true;
    }

    // -- drawing ---------------------------------------------------------
    fn draw_header(&mut self, ui: &mut egui::Ui, root: &Path) {
        ui.horizontal(|ui| {
            ui.label(theme::heading("Export & Play"));
            ui.add_space(10.0);
            let changes_label = if self.changes_scanned {
                let dirty = self
                    .changes
                    .iter()
                    .filter(|r| !matches!(r.kind, ChangeKind::Unchanged))
                    .count();
                format!("Changes ({dirty})")
            } else {
                "Changes".to_string()
            };
            if let Some(idx) = crate::ui::icons::segmented(
                ui,
                &[
                    ("Export & Play", self.tab == Tab::ExportPlay, true, "Build, playtest in Azahar, or export for 3DS"),
                    (&changes_label, self.tab == Tab::Changes, true, "Review or revert modified files in mod/"),
                    ("Settings", self.tab == Tab::Settings, true, "Emulator options and 3DS SD card path"),
                ],
            ) {
                self.tab = match idx {
                    0 => Tab::ExportPlay,
                    1 => Tab::Changes,
                    _ => Tab::Settings,
                };
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::ui::widgets::btn_secondary(ui, "Mod folder", Some(crate::ui::icons::Icon::Folder), true)
                    .on_hover_text(root.join("mod").shown())
                    .clicked()
                {
                    crate::ui::widgets::open_folder(&root.join("mod"));
                }
                if crate::ui::widgets::btn_secondary(ui, "Output folder", Some(crate::ui::icons::Icon::Folder), true)
                    .on_hover_text(self.settings.out_path(root).shown())
                    .clicked()
                {
                    crate::ui::widgets::open_folder(&self.settings.out_path(root));
                }
            });
        });
    }

    fn card_frame() -> egui::Frame {
        egui::Frame::new()
            .fill(theme::BG_PANEL)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::same(14))
    }

    fn draw_play_and_export_cards(&mut self, ui: &mut egui::Ui, root: &Path, action: &mut Option<Action>) {
        let busy = self.running;

        // ---- Card 1: Play in emulator
        Self::card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Play in Emulator").size(13.5).strong().color(theme::TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let gpu_tag = match self.settings.gpu.as_str() {
                        "vulkan" => "Vulkan",
                        "software" => "Software",
                        _ => "OpenGL",
                    };
                    crate::ui::panels::asset_chrome::pill_badge(ui, gpu_tag, theme::INFO);
                });
            });
            ui.add_space(6.0);
            egui::Grid::new("play_card_grid")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label(theme::dim_label("Play starts"));
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut self.settings.title, false, "Where I am editing")
                            .on_hover_text("In the level that is open in the Level Editor: next to the selected object, or where the view points");
                        ui.radio_value(&mut self.settings.title, true, "At the title screen");
                    });
                    ui.end_row();
                    if !self.settings.title {
                        let saves = self.here_saves.get_or_insert_with(|| {
                            dqxi_formats::start_here::saves(root, std::env::var_os("APPDATA").map(PathBuf::from).as_deref())
                        });
                        ui.label(theme::dim_label("Party and story of"));
                        ui.horizontal(|ui| {
                            let chosen = saves.iter().find(|s| s.id() == self.settings.here_save);
                            let text = chosen.map_or("Test save".into(), |s| s.label());
                            egui::ComboBox::from_id_salt("playtest_here_save").selected_text(text).width(330.0).show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.settings.here_save, String::new(), "Test save");
                                for s in saves.iter().filter(|s| s.source != start_here::TEST_SAVE) {
                                    ui.selectable_value(&mut self.settings.here_save, s.id(), s.label());
                                }
                            });
                        });
                        ui.end_row();
                    }
                    ui.label(theme::dim_label(if self.settings.title { "Start from" } else { "Without a level" }));
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt("playtest_save")
                            .selected_text(match self.settings.save.as_str() {
                                "" => "Title screen, with the test save".to_string(),
                                NO_SAVE => "Title screen, without a save".to_string(),
                                name => name.to_string(),
                            })
                            .width(240.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.settings.save, String::new(), "Title screen, with the test save");
                                ui.selectable_value(&mut self.settings.save, NO_SAVE.into(), "Title screen, without a save");
                                for name in &self.saves {
                                    ui.selectable_value(&mut self.settings.save, name.clone(), name);
                                }
                            });
                        if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Secondary, "Rescan", None, None, false, true, true)
                            .on_hover_text("Re-scan third_party/emutest/saves for test saves")
                            .clicked()
                        {
                            self.saves_scanned = false;
                        }
                    });
                    ui.end_row();
                });
            ui.add_space(4.0);
            crate::ui::widgets::toggle_switch(
                ui,
                if self.settings.title { "Only check that the game boots" } else { "Without a level: only check that the game boots" },
                &mut self.settings.smoke,
                true,
            )
            .on_hover_text("On: the game closes again at the title screen and you get a picture. Off: it stays open so you can play.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if crate::ui::widgets::btn_primary(ui, "Play", Some(crate::ui::icons::Icon::Play), None, !busy)
                    .on_hover_text("Build your mod and start the game with it")
                    .clicked()
                {
                    *action = Some(Action::Play);
                }
                if crate::ui::widgets::btn_secondary(ui, "Stop", Some(crate::ui::icons::Icon::Stop), !busy)
                    .on_hover_text("Close the emulator started from here")
                    .clicked()
                {
                    *action = Some(Action::StopEmulator);
                }
                if crate::ui::widgets::btn_secondary(ui, "Run checks", None, !busy)
                    .on_hover_text("Check your mod without building or starting it")
                    .clicked()
                {
                    *action = Some(Action::Checks);
                }
                if self.settings.title && self.settings.smoke && !busy {
                    ui.label(egui::RichText::new("The game will close at the title screen").color(theme::WARN).size(12.0))
                        .on_hover_text("Turn off \"Only check that the game boots\" above to keep playing.");
                }
                if busy {
                    let elapsed = self.job_started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                    ui.spinner();
                    ui.label(theme::dim_label(format!(
                        "{}\u{2026} {elapsed} s",
                        self.job_kind.map(JobKind::label).unwrap_or("Working")
                    )));
                }
            });
        });

        ui.add_space(8.0);

        // ---- Card 2: Export for 3DS or sharing
        Self::card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(egui::RichText::new("Export for 3DS / Sharing").size(13.5).strong().color(theme::TEXT));
            ui.add_space(6.0);
            egui::Grid::new("export_card_grid")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label(theme::dim_label("Format"));
                    let target_words = |t: &str| match t {
                        "3ds" => "Full ROM image (.3ds)",
                        "cia" => "Installable CIA (.cia)",
                        _ => "Luma folder (recommended)",
                    }
                    .to_string();
                    egui::ComboBox::from_id_salt("playtest_target")
                        .selected_text(target_words(&self.settings.target))
                        .width(230.0)
                        .show_ui(ui, |ui| {
                            for id in ["luma", "3ds", "cia"] {
                                ui.selectable_value(&mut self.settings.target, id.to_string(), target_words(id));
                            }
                        });
                    ui.end_row();

                    ui.label(theme::dim_label("Output"));
                    crate::ui::file_pick::path_field(
                        ui,
                        "playtest_out_dir",
                        &mut self.settings.out_dir,
                        "out",
                        "Choose where the export goes",
                        crate::ui::file_pick::Pick::Folder,
                        210.0,
                    );
                    ui.end_row();
                });
            ui.add_space(2.0);
            ui.label(theme::faint_label(match self.settings.target.as_str() {
                "3ds" => "Full cartridge rebuild (~4 GB) for emulators and flash carts.",
                "cia" => "Installable package (~2.7 GB) for 3DS custom firmware via FBI.",
                _ => "Only what you changed. For a 3DS or 2DS with Luma3DS: set its SD card in Settings, then Copy to SD.",
            }))
            .on_hover_text(format!("Writes to {}", self.settings.out_path(root).shown()));
            if self.settings.target == "3ds" {
                ui.add_space(2.0);
                crate::ui::widgets::toggle_switch(ui, "Build romfs.bin only (skip full 4 GB image)", &mut self.settings.no_rom, true);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let lbl = format!("Export {}", target_short(&self.settings.target));
                if crate::ui::widgets::btn_secondary(ui, &lbl, None, !busy)
                    .on_hover_text("Check your mod, then build it")
                    .clicked()
                {
                    *action = Some(Action::Export);
                }
                if !self.settings.sd_card.trim().is_empty()
                    && crate::ui::widgets::btn_secondary(ui, "Copy to SD", None, !busy)
                        .on_hover_text(format!("Copy out/luma to {}", self.settings.sd_card.trim()))
                        .clicked()
                {
                    *action = Some(Action::CopyToSd);
                }
            });
        });
    }

    fn draw_output_column(&mut self, ui: &mut egui::Ui) {
        let busy = self.running;

        if !self.summary.is_empty() {
            let accent = if self.summary_bad { theme::ERR } else { theme::OK };
            egui::Frame::new()
                .fill(egui::Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 26))
                .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 90)))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    // `vertical`: the column's own layout stretches the words of a wrapped line
                    ui.vertical(|ui| ui.label(egui::RichText::new(&self.summary).color(accent).size(12.5).strong()));
                });
            ui.add_space(8.0);
        }

        // Verdict (boot report JSON)
        if let Some(value) = &self.verdict {
            let outcome = value.get("outcome").and_then(|v| v.as_str()).unwrap_or("(no verdict)");
            let game = value.get("game_seconds").and_then(|v| v.as_f64());
            let real = value.get("real_seconds").and_then(|v| v.as_f64());
            let basis = value.get("basis").and_then(|v| v.as_str()).unwrap_or("");
            let color = if outcome == "title" { theme::OK } else { theme::ERR };
            Self::card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(theme::dock_title("Last Boot"));
                    let words = if outcome == "title" {
                        "Reached title screen".to_string()
                    } else {
                        format!("Did not reach title ({outcome})")
                    };
                    let r = ui.label(egui::RichText::new(words).color(color).strong());
                    if let Some(game) = game {
                        ui.label(theme::faint_label(format!(
                            "{game:.0}s game{}",
                            real.map(|r| format!(" / {r:.0}s real")).unwrap_or_default()
                        )));
                    }
                    if !basis.is_empty() {
                        r.on_hover_text(format!("How it was judged: {basis}"));
                    }
                });
                if let Some(note) = &self.screenshot_note {
                    ui.label(egui::RichText::new(note).color(theme::WARN).size(11.5));
                }
            });
            ui.add_space(8.0);
        }

        // Pre-flight checks
        if !self.checks.is_empty() {
            Self::card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(theme::dock_title("Pre-flight Checks"));
                ui.add_space(4.0);
                egui::Grid::new("playtest_checks")
                    .num_columns(3)
                    .spacing([10.0, 3.0])
                    .striped(true)
                    .show(ui, |ui| {
                        for row in &self.checks {
                            let (tag, color) = match row.level {
                                CheckLevel::Ok => ("OK", theme::OK),
                                CheckLevel::Warn => ("WARN", theme::WARN),
                                CheckLevel::Error => ("ERR", theme::ERR),
                            };
                            ui.label(egui::RichText::new(tag).color(color).monospace().size(11.0));
                            ui.label(theme::dim_label(&row.label));
                            ui.label(theme::faint_label(&row.detail));
                            ui.end_row();
                        }
                    });
            });
            ui.add_space(8.0);
        }

        // Live log card
        Self::card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(theme::dock_title("Build & Emulator Log"));
                if !busy {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Secondary, "Copy all", Some(crate::ui::icons::Icon::Copy), None, false, true, true).clicked() {
                            ui.ctx().copy_text(self.log.join("\n"));
                        }
                    });
                }
            });
            ui.add_space(6.0);
            // the log takes the rest of the visible column instead of a fixed 260-460 px box
            let log_h = (ui.clip_rect().bottom() - ui.cursor().top() - 44.0).clamp(260.0, 2000.0);
            egui::Frame::new()
                .fill(theme::BG_INPUT)
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .id_salt("playtest_log")
                        .stick_to_bottom(true)
                        .auto_shrink([false, false])
                        .min_scrolled_height(log_h)
                        .max_height(log_h)
                        .show(ui, |ui| {
                            if self.log.is_empty() {
                                ui.label(theme::faint_label("(nothing yet)"));
                            } else {
                                let lines: Vec<(String, egui::Color32)> = self.log.iter().skip(self.log.len().saturating_sub(crate::ui::log_view::LAST)).map(|l| (l.clone(), log_color(l))).collect();
                                crate::ui::log_view::show(ui, "playtest_log_text", egui::FontId::monospace(11.5), &lines);
                            }
                        });
                });
        });
    }

    fn draw_changes_tab(&mut self, ui: &mut egui::Ui, root: &Path, action: &mut Option<Action>) {
        if !self.changes_scanned {
            self.changes = scan_changes(root);
            self.changes_scanned = true;
            self.pending_revert = None;
        }
        let changed = self
            .changes
            .iter()
            .filter(|r| !matches!(r.kind, ChangeKind::Unchanged))
            .count();
        let total: u64 = self
            .changes
            .iter()
            .filter(|r| !matches!(r.kind, ChangeKind::Unchanged))
            .map(|r| r.mod_size)
            .sum();

        // Top filter & summary toolbar
        ui.horizontal(|ui| {
            crate::ui::panels::asset_chrome::pill_badge(
                ui,
                &format!("{changed} changed"),
                if changed > 0 { theme::WARN } else { theme::OK },
            );
            ui.label(theme::faint_label(format!(
                "{} total in mod/  \u{b7}  {}",
                self.changes.len(),
                human_size(total)
            )));
            ui.add_space(8.0);
            ui.allocate_ui(egui::vec2(240.0, 26.0), |ui| {
                crate::ui::panels::asset_chrome::search_bar(ui, &mut self.changes_filter, "Filter files\u{2026}");
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::ui::widgets::btn_secondary(ui, "Rescan", None, true).clicked() {
                    *action = Some(Action::StopAndRescan);
                }
            });
        });
        ui.add_space(6.0);

        if self.changes.is_empty() {
            Self::card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.add_space(16.0);
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new("No mod overrides yet").size(13.5).strong().color(theme::TEXT));
                    ui.add_space(4.0);
                    ui.label(theme::faint_label(
                        "With no changes in mod/, the exporter reproduces the retail cartridge byte for byte.",
                    ));
                });
                ui.add_space(16.0);
            });
            return;
        }

        let q = self.changes_filter.trim().to_lowercase();
        let visible: Vec<usize> = self
            .changes
            .iter()
            .enumerate()
            .filter(|(_, item)| q.is_empty() || item.rel.to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect();

        let pending = self.pending_revert;
        let mut revert_clicked: Option<usize> = None;
        let mut cancel_clicked = false;
        let mut look = None;
        let row_count = visible.len();

        egui::Frame::new()
            .fill(theme::BG_PANEL)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                use egui_extras::{Column, TableBuilder};
                TableBuilder::new(ui)
                    .id_salt("playtest_changes_table")
                    .striped(true)
                    .resizable(true)
                    .auto_shrink([false, false])
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(Column::exact(92.0))
                    .column(Column::remainder().at_least(260.0).clip(true))
                    .column(Column::exact(84.0))
                    .column(Column::exact(84.0))
                    .column(Column::exact(200.0))
                    .header(26.0, |mut header| {
                        for title in ["STATE", "FILE", "SIZE", "RETAIL", "ACTION"] {
                            header.col(|ui| {
                                ui.label(theme::section_label(title));
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(30.0, row_count, |mut row| {
                            let index = visible[row.index()];
                            let item = &self.changes[index];
                            row.col(|ui| {
                                let (tag, color) = match item.kind {
                                    ChangeKind::Modified => ("MODIFIED", theme::WARN),
                                    ChangeKind::Added => ("ADDED", theme::ERR),
                                    ChangeKind::Unchanged => ("IDENTICAL", theme::TEXT_FAINT),
                                    ChangeKind::Code => ("CODE", theme::INFO),
                                };
                                crate::ui::panels::asset_chrome::pill_badge(ui, tag, color);
                            });
                            row.col(|ui| {
                                let name = ui.label(theme::mono(&item.rel));
                                if !item.note.is_empty() {
                                    name.on_hover_text(&item.note);
                                }
                            });
                            row.col(|ui| {
                                ui.label(egui::RichText::new(human_size(item.mod_size)).monospace().size(11.5).color(theme::TEXT_DIM));
                            });
                            row.col(|ui| {
                                let retail = ui.label(
                                    egui::RichText::new(
                                        item.original_size
                                            .map(human_size)
                                            .unwrap_or_else(|| "\u{2014}".into()),
                                    )
                                    .monospace()
                                    .size(11.5)
                                    .color(theme::TEXT_FAINT),
                                );
                                if let Some(original) = &item.original {
                                    retail.on_hover_text(original.shown());
                                }
                            });
                            row.col(|ui| {
                                if matches!(item.kind, ChangeKind::Unchanged) {
                                    ui.label(theme::faint_label("no override"));
                                } else if pending == Some(index) {
                                    if crate::ui::widgets::button(
                                        ui,
                                        crate::ui::widgets::BtnKind::Destructive,
                                        "Delete",
                                        None,
                                        None,
                                        false,
                                        true,
                                        true,
                                    )
                                    .clicked()
                                    {
                                        revert_clicked = Some(index);
                                    }
                                    if crate::ui::widgets::button(
                                        ui,
                                        crate::ui::widgets::BtnKind::Ghost,
                                        "Cancel",
                                        None,
                                        None,
                                        false,
                                        true,
                                        true,
                                    )
                                    .clicked()
                                    {
                                        cancel_clicked = true;
                                    }
                                } else {
                                    if crate::ui::widgets::btn_small(ui, "Show changes").on_hover_text("What is different from the game").clicked() {
                                        look = Some(index);
                                    }
                                    if crate::ui::widgets::button(
                                        ui,
                                        crate::ui::widgets::BtnKind::Secondary,
                                        "Revert",
                                        None,
                                        None,
                                        false,
                                        true,
                                        true,
                                    )
                                    .on_hover_text("Delete this override from mod/ so the retail file applies again")
                                    .clicked()
                                    {
                                        revert_clicked = Some(index);
                                    }
                                }
                            });
                        });
                    });
            });
        if cancel_clicked {
            self.pending_revert = None;
        }
        if let Some(index) = look {
            *action = Some(Action::Look(index));
        }
        if let Some(index) = revert_clicked {
            if pending == Some(index) {
                *action = Some(Action::Revert(index));
            } else {
                self.pending_revert = Some(index);
            }
        }
    }

    fn draw_settings_tab(&mut self, ui: &mut egui::Ui, root: &Path, action: &mut Option<Action>) {
        let max_w = ui.available_width().min(680.0);
        ui.allocate_ui(egui::vec2(max_w, ui.available_height()), |ui| {
            // Card 1: Emulator Settings (all editable!)
            Self::card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(egui::RichText::new("Emulator Options").size(13.5).strong().color(theme::TEXT));
                ui.add_space(6.0);
                egui::Grid::new("playtest_emu_settings")
                    .num_columns(2)
                    .spacing([14.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(theme::dim_label("Graphics renderer"));
                        let gpu_label = |g: &str| match g {
                            "vulkan" => "Vulkan (fastest)",
                            "opengl" => "OpenGL (recommended for battles/shops)",
                            "software" => "Software (slow, most accurate)",
                            other => other,
                        }
                        .to_string();
                        egui::ComboBox::from_id_salt("playtest_gpu")
                            .selected_text(gpu_label(&self.settings.gpu))
                            .width(280.0)
                            .show_ui(ui, |ui| {
                                for gpu in ["opengl", "vulkan", "software"] {
                                    ui.selectable_value(&mut self.settings.gpu, gpu.to_string(), gpu_label(gpu));
                                }
                            })
                            .response
                            .on_hover_text("Use OpenGL if Vulkan crashes or glitches in battles/shops.");
                        ui.end_row();

                        ui.label(theme::dim_label("Console"));
                        let console = |old: bool| if old { "Old 3DS or 2DS" } else { "New 3DS" };
                        egui::ComboBox::from_id_salt("playtest_console")
                            .selected_text(console(self.settings.old_3ds))
                            .width(280.0)
                            .show_ui(ui, |ui| {
                                for old in [false, true] {
                                    ui.selectable_value(&mut self.settings.old_3ds, old, console(old));
                                }
                            })
                            .response
                            .on_hover_text("Only the New 3DS has the C-stick and the ZL and ZR buttons, which some mods use. On the keyboard they are I, J, K, L and 1, 2, unless you changed them in the emulator.");
                        ui.end_row();

                        ui.label(theme::dim_label("Boot timeout"));
                        ui.add(
                            egui::DragValue::new(&mut self.settings.seconds)
                                .range(30.0..=900.0)
                                .speed(5.0)
                                .suffix(" seconds"),
                        )
                        .on_hover_text("Max real seconds to wait for the title screen during smoke tests.");
                        ui.end_row();
                    });
                ui.add_space(6.0);
                crate::ui::widgets::toggle_switch(
                    ui,
                    "Verify every model's textures during pre-flight (~1.5 min slower)",
                    &mut self.settings.deep_assets,
                    true,
                )
                .on_hover_text("Checks every exported model's texture references. A quick sample always runs.");
            });

            ui.add_space(10.0);

            // Card 2: Real 3DS / SD Card
            Self::card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(egui::RichText::new("Real 3DS / SD Card").size(13.5).strong().color(theme::TEXT));
                ui.label(theme::faint_label(
                    "Enable \u{201c}Enable game patching\u{201d} in Luma3DS (hold SELECT at boot), then copy out/luma to your SD card.",
                ));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(theme::dim_label("SD card root"));
                    crate::ui::file_pick::path_field(
                        ui,
                        "playtest_sd_card",
                        &mut self.settings.sd_card,
                        r"E:\ (contains Nintendo 3DS / luma)",
                        "Choose your 3DS SD card root folder",
                        crate::ui::file_pick::Pick::Folder,
                        280.0,
                    );
                    if crate::ui::widgets::btn_secondary(ui, "Open", None, !self.settings.sd_card.trim().is_empty()).clicked() {
                        crate::ui::widgets::open_folder(self.settings.sd_card.trim().as_ref());
                    }
                    if crate::ui::widgets::btn_primary(ui, "Copy to SD", None, None, !self.running && !self.settings.sd_card.trim().is_empty())
                        .on_hover_text("Copy out/luma/titles/<TitleID> to <SD>/luma/titles/<TitleID>")
                        .clicked()
                    {
                        *action = Some(Action::CopyToSd);
                    }
                });
                let sd = self.settings.sd_card.trim();
                if !sd.is_empty() {
                    let dest = PathBuf::from(sd).join("luma").join("titles").join(title_id(root));
                    ui.add_space(2.0);
                    ui.label(theme::faint_label(format!("Target: {}", dest.shown())));
                    if !Path::new(sd).is_dir() {
                        ui.label(egui::RichText::new("That folder is not currently mounted.").color(theme::WARN).size(11.5));
                    }
                }
            });

            if let Some(err) = &self.last_save_error {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(err).color(theme::ERR).size(11.5));
            }
        });
    }
}

// ---------------------------------------------------------------------------
// entry point
// ---------------------------------------------------------------------------
pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {

    let root = app.dirs.root.clone();
    // The save picker has to be filled before the combo is drawn; scanning is
    // one directory listing, so it is cheap enough to do on the UI thread.
    if app.panels.playtest.tab == Tab::ExportPlay && !app.panels.playtest.saves_scanned {
        app.panels.playtest.saves = scan_saves(&root);
        app.panels.playtest.saves_scanned = true;
    }

    let before = serde_json::to_string(&app.panels.playtest.settings).unwrap_or_default();
    let mut action: Option<Action> = None;
    let mut show_screenshot = false;

    app.panels.playtest.draw_header(ui, &root);
    ui.add_space(4.0);
    ui.separator();
    ui.add_space(4.0);

    match app.panels.playtest.tab {
        Tab::ExportPlay => {
            let wide = ui.available_width() >= 960.0;
            if wide {
                ui.columns(2, |cols| {
                    egui::ScrollArea::vertical()
                        .id_salt("playtest_left_col")
                        .auto_shrink([false, false])
                        .show(&mut cols[0], |ui| {
                            app.panels.playtest.draw_play_and_export_cards(ui, &root, &mut action);
                            crate::ui::panels::playtest_tools::section(app, ui);
                        });
                    egui::ScrollArea::vertical()
                        .id_salt("playtest_right_col")
                        .auto_shrink([false, false])
                        .show(&mut cols[1], |ui| {
                            app.panels.playtest.draw_output_column(ui);
                            if app.panels.playtest.screenshot.is_some() {
                                draw_screenshot(app, ui);
                            }
                        });
                });
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("playtest_single_col")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        app.panels.playtest.draw_play_and_export_cards(ui, &root, &mut action);
                        ui.add_space(8.0);
                        app.panels.playtest.draw_output_column(ui);
                        crate::ui::panels::playtest_tools::section(app, ui);
                        show_screenshot = app.panels.playtest.screenshot.is_some();
                    });
            }
        }
        Tab::Changes => app.panels.playtest.draw_changes_tab(ui, &root, &mut action),
        Tab::Settings => {
            egui::ScrollArea::vertical()
                .id_salt("playtest_settings_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    app.panels.playtest.draw_settings_tab(ui, &root, &mut action);
                });
        }
    }

    // Settings are persisted only when something actually changed, so typing in
    // the output folder does not write a file on every frame.
    let after = serde_json::to_string(&app.panels.playtest.settings).unwrap_or_default();
    if before != after {
        app.panels.playtest.save_settings(&root);
    }

    match action {
        Some(Action::Export) => app.start_run(false),
        Some(Action::Play) => app.start_run(true),
        Some(Action::Checks) => app.panels.playtest.start_checks(&root),
        Some(Action::CopyToSd) => app.panels.playtest.start_copy_to_sd(&root),
        Some(Action::StopEmulator) => app.panels.playtest.start_stop_emulator(&root),
        Some(Action::StopAndRescan) => {
            app.panels.playtest.changes = scan_changes(&root);
            app.panels.playtest.changes_scanned = true;
            app.panels.playtest.pending_revert = None;
        }
        Some(Action::Look(index)) => {
            if let Some((kind, rel)) = app.panels.playtest.changes.get(index).map(|r| (r.kind, r.rel.clone())) {
                if kind == ChangeKind::Code {
                    app.changes.code.show(&root, crate::ui::code_changes::Of::Program(None));
                } else {
                    app.show_changes();
                    app.changes.search = rel.trim_start_matches("romfs/").to_string();
                }
            }
        }
        Some(Action::Revert(index)) => app.panels.playtest.revert(&root, index),
        None => {}
    }

    if show_screenshot {
        draw_screenshot(app, ui);
    }
}

fn draw_screenshot(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let Some(path) = app.panels.playtest.screenshot.clone() else { return };
    ui.add_space(6.0);
    ui.label(theme::heading("Title-screen screenshot"));
    ui.label(theme::faint_label(path.shown()));
    if !path.is_file() {
        ui.label(
            egui::RichText::new("The run did not produce a screenshot (see the log above).")
                .color(theme::WARN)
                .size(11.5),
        );
        return;
    }
    let ctx = ui.ctx().clone();
    let texture = app.preview.get(&ctx, &app.pool, &path);
    match texture {
        Some(handle) => {
            let native = handle.size_vec2();
            let scale = (640.0 / native.x.max(1.0)).min(1.0);
            ui.add(crate::ui::image_widget(&handle, native * scale));
            ui.label(theme::faint_label(
                "Captured by the title-screen smoke test. The JSON report is next to the PNG.",
            ));
        }
        None => {
            ui.label(theme::faint_label("loading the screenshot\u{2026}"));
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }
}

// ---------------------------------------------------------------------------
// jobs
// ---------------------------------------------------------------------------
/// What an export left, and what to do with it.
fn exported(target: &str, out: &Path) -> String {
    match target {
        "3ds" => format!("Your mod is ready: a full game image in {}", out.join("3ds").shown()),
        "cia" => format!("Your mod is ready: an installable package in {}", out.join("cia").shown()),
        _ => format!("Your mod is ready: {}. For a console, put it on the SD card with Copy to SD.", out.join("luma").shown()),
    }
}

fn run_export_job(root: PathBuf, mod_dir: PathBuf, settings: Settings, target: String, play_after: bool, here: Option<PlaySpot>, tx: Sender<JobMsg>) {
    // 1. Pre-flight validation. Errors stop everything before a single byte is
    //    written; warnings (e.g. a missing mod.json) do not.
    let rows = validate_workspace_dir(&root, &mod_dir, &settings, &tx);
    let errors = rows.iter().filter(|r| r.level == CheckLevel::Error).count();
    let _ = tx.send(JobMsg::Checks(rows));
    if errors > 0 {
        let _ = tx.send(JobMsg::Finished {
            ok: false,
            summary: format!(
                "Export blocked: {errors} pre-flight error(s). Nothing was written; fix them and try again."
            ),
        });
        return;
    }

    // 2. Export in-process via dqxi_formats::export_mod (streams progress lines live).
    let out = settings.out_path(&root);
    let no_rom = settings.no_rom && matches!(target.as_str(), "3ds" | "all");
    let code_mode = if play_after { "bin" } else { "ips" };
    let allow_new = play_after;
    let _ = tx.send(JobMsg::Line(format!(
        "Exporting {} -> {} (target={target}, code={code_mode}{})",
        mod_dir.strip_prefix(&root).unwrap_or(&mod_dir).shown(),
        out.shown(),
        if no_rom { ", --no-rom" } else { "" }
    )));
    let export_res = dqxi_formats::export_mod::export(
        &root,
        &mod_dir,
        &out,
        &target,
        code_mode,
        no_rom,
        allow_new,
        &|line| {
            let _ = tx.send(JobMsg::Line(line));
        },
    );
    let export_code = match export_res {
        Ok(_) => 0,
        Err(err) => {
            let _ = tx.send(JobMsg::Line(format!("ERROR: {err}")));
            2
        }
    };
    let report = read_json(&out.join("EXPORT_REPORT.json"));
    let report_ok = report
        .as_ref()
        .and_then(|v| v.get("ok"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    if !play_after {
        let ok = export_code == 0 && report_ok;
        let summary = if ok {
            exported(&target, &out)
        } else {
            format!(
                "Export failed (exit {export_code}). The log above and {} say why; nothing else was changed.",
                out.join("EXPORT_REPORT.json").shown()
            )
        };
        let _ = tx.send(JobMsg::Finished { ok, summary });
        return;
    }

    if export_code != 0 || !report_ok {
        let _ = tx.send(JobMsg::Finished {
            ok: false,
            summary: format!(
                "Play stopped: the Luma export failed (exit {export_code}), so booting would test the \
                 wrong files."
            ),
        });
        return;
    }

    // 3. Boot the project's Azahar with the overlay that was just written.
    let rom = dqxi_formats::paths::boot_rom(&root);
    if !rom.is_file() {
        let _ = tx.send(JobMsg::Finished {
            ok: false,
            summary: format!(
                "Play stopped: the game file is not there: {}. Press Play again to choose it.",
                rom.shown()
            ),
        });
        return;
    }
    if let Some(here) = here {
        let done = play_here(&root, &rom, &out.join("luma"), &settings, &here, &|line| {
            let _ = tx.send(JobMsg::Line(line));
        });
        let ok = done.is_ok();
        let _ = tx.send(JobMsg::Finished { ok, summary: done.unwrap_or_else(|e| format!("Play stopped: {e}")) });
        return;
    }
    if let Err(e) = start_here::ensure_test_save(&root) {
        let _ = tx.send(JobMsg::Line(format!("The test save could not be written: {e}")));
    }
    let save = settings.boot_save();
    if save.as_ref().is_some_and(|s| !dqxi_formats::emu::Paths::new(&root).saves.join(s).is_dir()) {
        let _ = tx.send(JobMsg::Finished {
            ok: false,
            summary: format!(
                "Play stopped: save state '{}' is not in third_party/emutest/saves. Pick another one.",
                settings.save
            ),
        });
        return;
    }
    if !settings.smoke {
        // Interactive Play: start the project's portable Azahar and leave it running.
        match dqxi_formats::azahar::launch_project_azahar(
            &root,
            &rom,
            Some(&out.join("luma")),
            save.as_deref(),
            &settings.gpu,
            settings.old_3ds,
            &|line| {
                let _ = tx.send(JobMsg::Line(line));
            },
        ) {
            Ok(_) => {
                let _ = tx.send(JobMsg::Finished {
                    ok: true,
                    summary: "The game is running. Close its window or press Stop when you are done.".into(),
                });
            }
            Err(err) => {
                let _ = tx.send(JobMsg::Finished { ok: false, summary: err });
            }
        }
        return;
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let shot = dqxi_formats::emu::Paths::new(&root)
        .runs
        .join("playtest")
        .join(format!("play-{stamp}.png"));
    if let Some(parent) = shot.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut boot = dqxi_formats::emu::BootOptions::new(rom.clone());
    boot.mod_dir = Some(out.join("luma"));
    boot.seconds = settings.seconds.max(30.0);
    boot.shot = Some(shot.clone());
    boot.gpu = settings.gpu.clone();
    boot.save = save;
    let boot_code = dqxi_formats::emu::boot(&root, &boot, &|line| {
        let _ = tx.send(JobMsg::Line(line));
    })
    .code;

    if shot.is_file() {
        let _ = tx.send(JobMsg::Screenshot(shot.clone()));
        if let Some(report) = read_json(&shot.with_extension("json")) {
            let _ = tx.send(JobMsg::Verdict(report));
        }
    } else {
        let _ = tx.send(JobMsg::Line(format!(
            "no screenshot at {} (the emulator stopped before it could take one)",
            shot.shown()
        )));
    }

    let (ok, what) = match boot_code {
        0 => (true, "title screen reached"),
        1 => (false, "CRASH \u{2014} see the screenshot and the log"),
        2 => (false, "HANG \u{2014} no title within the time limit"),
        3 => (false, "ERROR \u{2014} emulator/ROM/save missing"),
        _ => (false, "emulator finished with an unexpected status"),
    };
    let summary = if ok && settings.smoke {
        "The game boots: it reached the title screen and was closed again. Picture below.".to_string()
    } else if ok {
        "The game is running. Close its window or press Stop when you are done.".to_string()
    } else {
        format!("{what} (exit {boot_code}).")
    };
    let _ = tx.send(JobMsg::Finished { ok, summary });
}

/// Starts the test copy of the mod at the spot and presses the keys that lead there.
fn play_here(root: &Path, rom: &Path, export: &Path, settings: &Settings, here: &PlaySpot, log: &dyn Fn(String)) -> Result<String, String> {
    use dqxi_formats::emu;
    start_here::ensure_test_save(root)?;
    let app_data = std::env::var_os("APPDATA").map(PathBuf::from);
    let save = start_here::pick(&start_here::saves(root, app_data.as_deref()), &settings.here_save).ok_or("there is no save to start with")?;
    log(format!("Starting in {} with {}", here.label, save.label()));
    emu::kill_test_emulators(&emu::Paths::new(root)); // the last test run
    let ready = start_here::prepare(root, Some(export), &here.spot, &save)?;
    let mut rpc = emu::Rpc::new(Duration::from_secs(1), 1)?;
    let other = rpc.process_list().is_ok_and(|l| !l.is_empty());
    let mut game = dqxi_formats::azahar::start_project_azahar(root, rom, Some(&ready.dir), Some(start_here::NAME), &settings.gpu, settings.old_3ds, log)?;
    let by_hand = |why: &str| Ok(format!("The game is starting. {why}: choose Continue and the first save to get to {}.", here.label));
    if other {
        return by_hand("Another emulator is open, so the keys are yours to press");
    }
    if let Some(why) = &ready.no_keys {
        return by_hand(&format!("The keys cannot be pressed for you ({why})"));
    }
    let mut alive = || matches!(game.try_wait(), Ok(None));
    rpc.wait_for_game(Duration::from_secs(40), &mut alive)?;
    match start_here::press_to_level(&mut rpc, ready.map, Duration::from_secs(120), alive)? {
        id if id == ready.map => Ok(format!("Playing in {}.", here.label)),
        _ => Ok(format!("The game's story moved the hero away from {}. Another save may help.", here.label)),
    }
}

fn copy_to_sd_job(root: PathBuf, settings: Settings, sd: String, tx: Sender<JobMsg>) {
    let sd_root = PathBuf::from(sd.trim());
    if !sd_root.is_dir() {
        let _ = tx.send(JobMsg::Finished {
            ok: false,
            summary: format!("SD path {} does not exist.", sd_root.shown()),
        });
        return;
    }
    if same_path(&sd_root, &root) {
        let _ = tx.send(JobMsg::Finished {
            ok: false,
            summary: "The SD path is the project folder; refusing to copy into the project.".into(),
        });
        return;
    }
    let title = title_id(&root);
    let out = settings.out_path(&root);
    let src = out.join("luma").join("titles").join(&title);
    if !src.is_dir() {
        let _ = tx.send(JobMsg::Finished {
            ok: false,
            summary: format!("{} does not exist. Run Export (Luma) first.", src.shown()),
        });
        return;
    }
    let dest = sd_root.join("luma").join("titles").join(&title);
    let _ = tx.send(JobMsg::Line(format!("source:      {}", src.shown())));
    let _ = tx.send(JobMsg::Line(format!("destination: {}", dest.shown())));
    if dest.exists() {
        let _ = tx.send(JobMsg::Line(
            "removing the previous copy so no stale override survives".into(),
        ));
        if let Err(err) = std::fs::remove_dir_all(&dest) {
            let _ = tx.send(JobMsg::Finished {
                ok: false,
                summary: format!("could not clear {}: {err}", dest.shown()),
            });
            return;
        }
    }
    let mut files = Vec::new();
    collect_files(&src, &mut files);
    let mut copied = 0usize;
    let mut bytes = 0u64;
    for path in &files {
        let Some(rel) = path.strip_prefix(&src).ok() else { continue };
        let target = dest.join(rel);
        if let Some(parent) = target.parent()
            && let Err(err) = std::fs::create_dir_all(parent) {
                let _ = tx.send(JobMsg::Finished {
                    ok: false,
                    summary: format!("could not create {}: {err}", parent.shown()),
                });
                return;
            }
        match std::fs::copy(path, &target) {
            Ok(size) => {
                copied += 1;
                bytes += size;
                if copied <= 20 || copied % 50 == 0 {
                    let _ = tx.send(JobMsg::Line(format!(
                        "  {} ({})",
                        relative_slash(&src, path),
                        human_size(size)
                    )));
                }
            }
            Err(err) => {
                let _ = tx.send(JobMsg::Finished {
                    ok: false,
                    summary: format!("copy failed at {}: {err}", path.shown()),
                });
                return;
            }
        }
    }
    let _ = tx.send(JobMsg::Finished {
        ok: true,
        summary: format!(
            "Copied {copied} file(s), {} to {}. Enable \u{201c}Enable game patching\u{201d} in Luma3DS.",
            human_size(bytes),
            dest.shown()
        ),
    });
}

// ---------------------------------------------------------------------------
// validation
// ---------------------------------------------------------------------------
fn validate_workspace(root: &Path, settings: &Settings, tx: &Sender<JobMsg>) -> Vec<CheckRow> {
    validate_workspace_dir(root, &root.join("mod"), settings, tx)
}

fn validate_workspace_dir(root: &Path, mod_dir: &Path, settings: &Settings, tx: &Sender<JobMsg>) -> Vec<CheckRow> {
    let mut rows: Vec<CheckRow> = Vec::new();
    let mut add = |level: CheckLevel, label: &str, detail: String| {
        let _ = tx.send(JobMsg::Line(format!(
            "  [{}] {label}: {detail}",
            match level {
                CheckLevel::Ok => "ok",
                CheckLevel::Warn => "warn",
                CheckLevel::Error => "error",
            }
        )));
        rows.push(CheckRow {
            level,
            label: label.to_string(),
            detail,
        });
    };

    if !mod_dir.is_dir() {
        add(
            CheckLevel::Warn,
            "mod workspace",
            format!("{} is missing; an export reproduces the retail cartridge", mod_dir.shown()),
        );
        return rows;
    }

    // --- mod.json (metadata; its absence is not an error) -----------------
    let meta_path = mod_dir.join("mod.json");
    if meta_path.is_file() {
        match std::fs::read_to_string(&meta_path)
            .map_err(|e| e.to_string())
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).map_err(|e| e.to_string()))
        {
            Ok(value) => {
                let name = value.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let version = value.get("version").and_then(|v| v.as_str()).unwrap_or("");
                add(
                    CheckLevel::Ok,
                    "mod.json",
                    if name.is_empty() {
                        "valid JSON (no name yet)".into()
                    } else {
                        format!("{name} {version}")
                    },
                );
            }
            Err(err) => add(CheckLevel::Error, "mod.json", format!("invalid JSON: {err}")),
        }
    }

    // --- RomFS overrides ---------------------------------------------------
    let romfs = mod_dir.join("romfs");
    let retail = root.join("game_data").join("romfs");
    let mut files = Vec::new();
    collect_files(&romfs, &mut files);
    files.sort();
    if files.is_empty() {
        if mod_dir.join("code/code.bin").is_file() {
            add(CheckLevel::Ok, "romfs overrides", "none; the mod changes only the game's code".into());
        } else {
            add(CheckLevel::Warn, "romfs overrides", "none; the export is the retail game".into());
        }
    }
    let mut pack_files: Vec<PathBuf> = Vec::new();
    let mut changed = 0usize;
    for path in &files {
        let rel = relative_slash(&romfs, path);
        let original = retail.join(&rel);
        let size = path.metadata().map(|m| m.len()).unwrap_or(0);
        if !original.is_file() {
            add(
                CheckLevel::Warn,
                &format!("romfs/{rel}"),
                format!(
                    "{} is a new RomFS path. The 3ds/cia targets rebuild the directory tables \
                     and add it; Luma LayeredFS cannot mount new paths, so a Luma export skips it.",
                    human_size(size)
                ),
            );
            continue;
        }
        let original_size = original.metadata().map(|m| m.len()).unwrap_or(0);
        if files_equal(path, &original) {
            add(
                CheckLevel::Warn,
                &format!("romfs/{rel}"),
                format!("identical to retail ({}); the override changes nothing", human_size(size)),
            );
            continue;
        }
        changed += 1;
        add(
            CheckLevel::Ok,
            &format!("romfs/{rel}"),
            format!("{} (retail {})", human_size(size), human_size(original_size)),
        );
        let magic = read_magic(path);
        let is_pack = magic
            .as_deref()
            .map(|m| m == b"PACK" || m == b"PACA")
            .unwrap_or(false);
        if is_pack {
            pack_files.push(path.clone());
        } else {
            add(
                CheckLevel::Warn,
                &format!("romfs/{rel}"),
                "not a PACK/PACA file; the RomFS usually holds packs, so double-check the path".into(),
            );
        }
    }
    if !files.is_empty() {
        add(
            CheckLevel::Ok,
            "romfs changes",
            format!("{changed} of {} file(s) differ from retail", files.len()),
        );
    }

    // --- PACK structure of every changed pack ------------------------------
    if !pack_files.is_empty() {
        let _ = tx.send(JobMsg::Line("  parsing the changed PACK archives\u{2026}".into()));
        let problems = dqxi_formats::verify::packs(&pack_files);
        for problem in &problems {
            let _ = tx.send(JobMsg::Line(format!("  {problem}")));
        }
        match problems.first() {
            None => add(CheckLevel::Ok, "PACK structure", format!("{} PACK file(s) parsed", pack_files.len())),
            Some(first) => add(
                CheckLevel::Error,
                "PACK structure",
                format!("{} of {} PACK file(s) broken; first: {first}", problems.len(), pack_files.len()),
            ),
        }
    }

    // --- native code -------------------------------------------------------
    let code = mod_dir.join("code").join("code.bin");
    if code.is_file() {
        let size = code.metadata().map(|m| m.len()).unwrap_or(0);
        if size != CODE_SIZE {
            add(
                CheckLevel::Error,
                "code/code.bin",
                format!(
                    "{size} bytes, expected {CODE_SIZE}. The ExHeader code-set size is not rewritten, \
                     so a different size cannot be shipped."
                ),
            );
        } else {
            add(CheckLevel::Ok, "code/code.bin", format!("{} bytes", human_size(size)));
            let _ = tx.send(JobMsg::Line(
                "  checking changed instructions for ARMv6K/VFPv2 compatibility\u{2026}".into(),
            ));
            let o = dqxi_formats::tools::run(root, "check_armv6k", &[], None);
            let combined = format!("{}{}", o.stdout, o.stderr);
            if o.code == 0 {
                add(CheckLevel::Ok, "ARMv6K/VFPv2", last_line(&combined));
            } else if o.code == 1 {
                let places = forbidden(root, &combined);
                let more = places.len().saturating_sub(5);
                add(
                    CheckLevel::Error,
                    "ARMv6K/VFPv2",
                    format!(
                        "the changed code has {} instruction(s) that a real 3DS/2DS cannot run (Azahar can): {}{}",
                        places.len(),
                        places.iter().take(5).cloned().collect::<Vec<_>>().join("; "),
                        if more > 0 { format!(" and {more} more") } else { String::new() }
                    ),
                );
            } else {
                add(CheckLevel::Error, "ARMv6K/VFPv2", last_line(&combined));
            }
        }
    }

    // --- optional whole-tree asset validators ------------------------------
    if settings.deep_assets {
        let _ = tx.send(JobMsg::Line("  checking a sample of every converted asset family\u{2026}".into()));
        let assets = dqxi_formats::verify::assets(root, 20);
        let _ = tx.send(JobMsg::Line("  checking every model's texture references\u{2026}".into()));
        let textures = dqxi_formats::verify::model_textures(root, 200);
        for (label, result) in [("Asset validators", assets), ("Model textures", textures)] {
            match result {
                Ok(o) => {
                    for line in &o.lines {
                        let _ = tx.send(JobMsg::Line(format!("  {line}")));
                    }
                    let level = if o.ok { CheckLevel::Ok } else { CheckLevel::Error };
                    add(level, label, o.lines.last().cloned().unwrap_or_default());
                }
                Err(err) => add(CheckLevel::Error, label, err),
            }
        }
    }

    rows
}

// ---------------------------------------------------------------------------
// changes vs. the retail files
// ---------------------------------------------------------------------------
pub fn scan_changes(root: &Path) -> Vec<ChangeRow> {
    let mod_dir = root.join("mod");
    let romfs = mod_dir.join("romfs");
    let retail = root.join("game_data").join("romfs");
    let mut files = Vec::new();
    collect_files(&romfs, &mut files);
    files.sort();

    let mut rows = Vec::new();
    for path in files {
        let rel = relative_slash(&romfs, &path);
        let original = retail.join(&rel);
        let mod_size = path.metadata().map(|m| m.len()).unwrap_or(0);
        let (kind, original_size, note) = if !original.is_file() {
            (
                ChangeKind::Added,
                None,
                "new RomFS path; added by the 3ds/cia targets, not mounted by Luma LayeredFS"
                    .to_string(),
            )
        } else {
            let original_size = original.metadata().map(|m| m.len()).unwrap_or(0);
            if files_equal(&path, &original) {
                (ChangeKind::Unchanged, Some(original_size), "same bytes as retail".to_string())
            } else {
                (
                    ChangeKind::Modified,
                    Some(original_size),
                    "replaces the retail file in the LayeredFS folder".to_string(),
                )
            }
        };
        rows.push(ChangeRow {
            rel: format!("romfs/{rel}"),
            kind,
            mod_path: path,
            mod_size,
            original_size,
            original: original.is_file().then_some(original),
            note,
        });
    }

    let code = mod_dir.join("code").join("code.bin");
    if code.is_file() {
        let original = root.join("original/exefs/code.decompressed.bin");
        let mod_size = code.metadata().map(|m| m.len()).unwrap_or(0);
        let original_size = original.metadata().ok().map(|m| m.len());
        let kind = if original.is_file() && files_equal(&code, &original) {
            ChangeKind::Unchanged
        } else {
            ChangeKind::Code
        };
        rows.push(ChangeRow {
            rel: "code/code.bin".into(),
            kind,
            mod_path: code,
            mod_size,
            original_size,
            original: original.is_file().then_some(original),
            note: "native executable; Luma gets a small code.ips diff of this file".into(),
        });
    }

    rows
}

// ---------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------
fn title_id(root: &Path) -> String {
    read_json(&root.join("out/EXPORT_REPORT.json"))
        .and_then(|v| v.get("title_id").and_then(|x| x.as_str()).map(str::to_string))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| TITLE_ID_FALLBACK.to_string())
}

fn target_short(id: &str) -> &'static str {
    match id {
        "3ds" => ".3ds",
        "cia" => "CIA",
        _ => "Luma",
    }
}
fn scan_saves(root: &Path) -> Vec<String> {
    let dir = dqxi_formats::emu::Paths::new(root).saves;
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.retain(|n| n != start_here::NAME && n != start_here::TEST_SAVE);
    names.sort();
    names
}

fn read_json(path: &Path) -> Option<serde_json::Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => collect_files(&path, out),
            Ok(kind) if kind.is_file() => out.push(path),
            _ => {}
        }
    }
}

fn relative_slash(base: &Path, path: &Path) -> String {
    path.strip_prefix(base)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

/// Streaming comparison: a modded movie or pack can be tens of MB, and the
/// Changes tab must not allocate two copies of it.
fn files_equal(a: &Path, b: &Path) -> bool {
    let (Ok(mut fa), Ok(mut fb)) = (std::fs::File::open(a), std::fs::File::open(b)) else {
        return false;
    };
    let (Ok(ma), Ok(mb)) = (fa.metadata(), fb.metadata()) else { return false };
    if ma.len() != mb.len() {
        return false;
    }
    let mut ba = vec![0u8; 1024 * 1024];
    let mut bb = vec![0u8; 1024 * 1024];
    loop {
        let na = match fa.read(&mut ba) {
            Ok(n) => n,
            Err(_) => return false,
        };
        if na == 0 {
            return true;
        }
        let mut read_b = 0usize;
        while read_b < na {
            match fb.read(&mut bb[read_b..na]) {
                Ok(0) => return false,
                Ok(n) => read_b += n,
                Err(_) => return false,
            }
        }
        if ba[..na] != bb[..na] {
            return false;
        }
    }
}

fn read_magic(path: &Path) -> Option<Vec<u8>> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).ok()?;
    Some(magic.to_vec())
}

fn prune_empty_dirs(root: &Path, start: Option<&Path>) {
    let stop = root.join("mod").join("romfs");
    let mut current = start.map(|p| p.to_path_buf());
    while let Some(dir) = current {
        if dir == stop || !dir.starts_with(&stop) {
            break;
        }
        if std::fs::remove_dir(&dir).is_err() {
            break;
        }
        current = dir.parent().map(|p| p.to_path_buf());
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// "0x006F3220 movt (ARMv6T2) in Gfx_Draw" for each instruction that `check_armv6k` refuses.
fn forbidden(root: &Path, report: &str) -> Vec<String> {
    let functions = dqxi_formats::mod_diff::Places::load(root);
    let one = |l: &str| {
        let mut words = l.strip_suffix("(FORBIDDEN)")?.split_whitespace();
        let (at, _word) = (words.next()?, words.next()?);
        let what = words.collect::<Vec<_>>().join(" ");
        let function = u32::from_str_radix(at.trim_start_matches("0x"), 16).ok().and_then(|a| functions.at(a));
        Some(format!("{at} {what}{}", function.map_or(String::new(), |f| format!(" in {}", functions.name(f)))))
    };
    report.lines().filter_map(|l| one(l.trim())).collect()
}

fn last_line(text: &str) -> String {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("(no output)")
        .to_string()
}

fn log_color(line: &str) -> egui::Color32 {
    let upper = line.to_ascii_uppercase();
    if upper.contains("ERROR") || upper.contains("CRASH:") || upper.contains("FAILED") {
        theme::ERR
    } else if upper.contains("HANG:") || upper.contains("BLOCKED") || upper.contains("WARN") {
        theme::WARN
    } else if upper.contains("EXPORT OK") || upper.contains("TITLE-SCREEN REACHED") {
        theme::OK
    } else {
        theme::MONO
    }
}

// ---------------------------------------------------------------------------
// tests (pure filesystem helpers; no UI or emulator needed)
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_instruction_is_named() {
        let root = std::env::temp_dir().join(format!("dqxi_forbidden_{}", std::process::id()));
        std::fs::create_dir_all(root.join("decomp/ghidra")).unwrap();
        std::fs::write(root.join("decomp/ghidra/functions_merged.jsonl"), "{\"address\": \"0x00100000\", \"size\": 32, \"name\": \"First\", \"mode\": \"arm\"}\n").unwrap();
        let got = forbidden(&root, "check\n  0x00100008  43480000  movt (ARMv6T2)  (FORBIDDEN)\n  0x0010000C  43480000  literal pool (data)  (data, skipped)\n");
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(got, ["0x00100008 movt (ARMv6T2) in First"]);
    }


    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "dqxi_playtest_{name}_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create scratch");
        path
    }

    #[test]
    fn files_equal_streams_and_detects_a_difference() {
        let dir = scratch("equal");
        let a = dir.join("a.bin");
        let b = dir.join("b.bin");
        let big: Vec<u8> = (0..(3 * 1024 * 1024 + 7)).map(|i| (i % 251) as u8).collect();
        std::fs::write(&a, &big).unwrap();
        std::fs::write(&b, &big).unwrap();
        assert!(files_equal(&a, &b));
        let mut changed = big.clone();
        changed[2 * 1024 * 1024 + 3] ^= 0xFF;
        std::fs::write(&b, &changed).unwrap();
        assert!(!files_equal(&a, &b));
        std::fs::write(&b, b"short").unwrap();
        assert!(!files_equal(&a, &b));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_changes_classifies_modified_identical_and_added() {
        let root = scratch("changes");
        let retail = root.join("game_data/romfs");
        let romfs = root.join("mod/romfs");
        std::fs::create_dir_all(retail.join("level3d")).unwrap();
        std::fs::create_dir_all(romfs.join("level3d")).unwrap();
        std::fs::write(retail.join("level3d/b001.pack"), b"retail-pack").unwrap();
        std::fs::write(romfs.join("level3d/b001.pack"), b"modded-pack").unwrap();
        std::fs::write(retail.join("same.pack"), b"same").unwrap();
        std::fs::write(romfs.join("same.pack"), b"same").unwrap();
        std::fs::write(romfs.join("level3d/new.pack"), b"new").unwrap();

        let rows = scan_changes(&root);
        let find = |rel: &str| rows.iter().find(|r| r.rel == rel).expect(rel);
        assert_eq!(find("romfs/level3d/b001.pack").kind, ChangeKind::Modified);
        assert_eq!(find("romfs/same.pack").kind, ChangeKind::Unchanged);
        assert_eq!(find("romfs/level3d/new.pack").kind, ChangeKind::Added);
        assert_eq!(find("romfs/level3d/b001.pack").original_size, Some(11));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_changes_marks_native_code() {
        let root = scratch("code");
        std::fs::create_dir_all(root.join("mod/code")).unwrap();
        std::fs::create_dir_all(root.join("original/exefs")).unwrap();
        std::fs::write(root.join("original/exefs/code.decompressed.bin"), b"retail").unwrap();
        std::fs::write(root.join("mod/code/code.bin"), b"patched").unwrap();
        let rows = scan_changes(&root);
        let row = rows.iter().find(|r| r.rel == "code/code.bin").expect("code row");
        assert_eq!(row.kind, ChangeKind::Code);
        assert_eq!(row.mod_size, 7);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn title_id_comes_from_the_export_report() {
        let root = scratch("title");
        std::fs::create_dir_all(root.join("out")).unwrap();
        assert_eq!(title_id(&root), TITLE_ID_FALLBACK);
        std::fs::write(
            root.join("out/EXPORT_REPORT.json"),
            r#"{"title_id":"0004000000123400","ok":true}"#,
        )
        .unwrap();
        assert_eq!(title_id(&root), "0004000000123400");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn settings_round_trip_and_defaults() {
        let root = scratch("settings");
        let mut settings = Settings::load(&root);
        assert_eq!(settings.target, "luma");
        assert!(!settings.smoke, "Play leaves the game running");
        let path = Settings::path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"smoke":true,"target":"luma"}"#).unwrap();
        assert!(!Settings::load(&root).smoke, "the old default does not count");
        settings.target = "3ds".into();
        settings.sd_card = r"E:\".into();
        settings.deep_assets = true;
        settings.save(&root);
        let again = Settings::load(&root);
        assert_eq!(again.target, "3ds");
        assert_eq!(again.sd_card, r"E:\");
        assert!(again.deep_assets);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn relative_paths_use_forward_slashes_and_are_stable() {
        let base = Path::new(r"C:\project\mod\romfs");
        let file = Path::new(r"C:\project\mod\romfs\level3d\b001.pack");
        assert_eq!(relative_slash(base, file), "level3d/b001.pack");
    }

    #[test]
    fn last_line_skips_trailing_blank_lines() {
        assert_eq!(last_line("first\n\nsecond\n\n"), "second");
        assert_eq!(last_line(""), "(no output)");
    }

    #[test]
    fn labels_are_human_readable() {
        assert_eq!(target_short("luma"), "Luma");
        assert_eq!(target_short("3ds"), ".3ds");
        assert_eq!(target_short("cia"), "CIA");
    }

    #[test]
    fn validation_flags_an_added_romfs_path_and_accepts_a_replacement() {
        let root = scratch("validate");
        std::fs::create_dir_all(root.join("game_data/romfs")).unwrap();
        std::fs::create_dir_all(root.join("mod/romfs")).unwrap();
        std::fs::write(root.join("game_data/romfs/there.bxon"), b"retail").unwrap();
        std::fs::write(root.join("mod/romfs/there.bxon"), b"modded").unwrap();
        std::fs::write(root.join("mod/romfs/not_there.bxon"), b"new").unwrap();
        std::fs::write(root.join("mod/mod.json"), b"{ not json").unwrap();

        let (tx, _rx) = channel();
        let settings = Settings::default();
        let rows = validate_workspace(&root, &settings, &tx);
        let added = rows
            .iter()
            .find(|r| r.label == "romfs/not_there.bxon")
            .expect("added path row");
        // A new path is legal for the 3ds/cia targets (the RomFS tables are rebuilt);
        // it is only the Luma target that cannot mount it.
        assert_eq!(added.level, CheckLevel::Warn);
        assert!(added.detail.contains("new RomFS path"));
        let ok = rows
            .iter()
            .find(|r| r.label == "romfs/there.bxon")
            .expect("replacement row");
        assert_eq!(ok.level, CheckLevel::Ok);
        let meta = rows.iter().find(|r| r.label == "mod.json").expect("meta row");
        assert_eq!(meta.level, CheckLevel::Error);
        assert!(rows.iter().any(|r| r.level == CheckLevel::Error));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn revert_deletes_the_override_and_updates_the_list() {
        let root = scratch("revert");
        std::fs::create_dir_all(root.join("game_data/romfs/level3d")).unwrap();
        std::fs::create_dir_all(root.join("mod/romfs/level3d")).unwrap();
        std::fs::write(root.join("game_data/romfs/level3d/b001.pack"), b"retail").unwrap();
        std::fs::write(root.join("mod/romfs/level3d/b001.pack"), b"modded").unwrap();

        let mut panel = PlaytestPanel::default();
        panel.changes = scan_changes(&root);
        assert_eq!(panel.changes.len(), 1);
        panel.revert(&root, 0);
        assert!(!root.join("mod/romfs/level3d/b001.pack").exists());
        assert!(panel.changes.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_to_sd_copies_the_title_folder_and_replaces_an_old_copy() {
        let root = scratch("copy_root");
        let sd = scratch("copy_sd");
        let title = TITLE_ID_FALLBACK;
        let luma = root.join("out/luma/titles").join(title);
        std::fs::create_dir_all(luma.join("romfs")).unwrap();
        std::fs::write(luma.join("romfs/thing.pack"), b"payload").unwrap();
        let old = sd.join("luma/titles").join(title).join("stale.pack");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, b"old").unwrap();

        let settings = Settings::default();
        let (tx, rx) = channel();
        copy_to_sd_job(root.clone(), settings, sd.shown(), tx);
        let mut ok = false;
        while let Ok(message) = rx.try_recv() {
            if let JobMsg::Finished { ok: finished, .. } = message {
                ok = finished;
            }
        }
        assert!(ok, "copy reported success");
        assert!(sd.join("luma/titles").join(title).join("romfs/thing.pack").is_file());
        assert!(!old.exists(), "the previous copy was cleared");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&sd);
    }
}


#[cfg(test)]
mod save_choice_tests {
    use super::*;

    #[test]
    fn the_title_screen_has_the_test_save_unless_told_otherwise() {
        let with = |save: &str| Settings { save: save.into(), ..Default::default() }.boot_save();
        assert_eq!(Settings::default().boot_save().as_deref(), Some("test_save"));
        assert_eq!((with("mine").as_deref(), with(NO_SAVE)), (Some("mine"), None));
    }
}
