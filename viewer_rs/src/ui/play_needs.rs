//! Play needs the game file and the emulator. When one is not there, it is asked for before anything is exported, and
//! the run goes on once it is.

use dqxi_formats::paths::Shown;
use std::path::{Path, PathBuf};

use dqxi_formats::{emu, paths};
use eframe::egui;

use crate::app::ViewerApp;
use crate::theme;
use crate::ui::file_pick::{self, Pick};
use crate::ui::panels::editor::play_spot::PlaySpot;
use crate::ui::widgets;
use crate::ui::window::AppWindow;

const KEY: &str = "play_game_file";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    GameFile,
    Emulator,
}

/// What Play waits for, and the run to go on with.
pub struct Needs {
    pub what: Missing,
    /// where a game file was expected
    was: Option<PathBuf>,
    run: Run,
    pub error: String,
}

pub enum Run {
    Play(Option<PlaySpot>),
    /// the build of the Test Shortcuts
    Test(Option<PlaySpot>),
}

pub fn missing(root: &Path) -> Option<Missing> {
    if !paths::boot_rom(root).is_file() {
        Some(Missing::GameFile)
    } else if !emu::Paths::new(root).exe.is_file() {
        Some(Missing::Emulator)
    } else {
        None
    }
}

impl ViewerApp {
    /// Something Play needs is not there: asks for it and keeps the run for later.
    pub fn play_waits(&mut self, run: Run) -> Option<Run> {
        let root = &self.dirs.root;
        let Some(what) = missing(root) else { return Some(run) };
        self.play_needs = Some(Needs { what, was: paths::chosen_rom(root), run, error: String::new() });
        None
    }

    /// The user chose a game file: checks and remembers it, then goes on with the run.
    pub fn game_file_chosen(&mut self, file: &Path) {
        let Some(mut needs) = self.play_needs.take() else { return };
        let found = dqxi_cli::setup::check_rom(file);
        let result = if found["ok"] == true { paths::set_rom(&self.dirs.root, file) } else { Err(found["problem"].as_str().unwrap_or("This file cannot be used").to_string()) };
        match result {
            Ok(()) => match needs.run {
                Run::Play(at) => self.start_run_at(true, at),
                Run::Test(at) => self.start_test_build(at),
            },
            Err(e) => {
                needs.error = e;
                self.play_needs = Some(needs);
            }
        }
    }

    pub fn start_test_build(&mut self, at: Option<PlaySpot>) {
        if let Some(Run::Test(at)) = self.play_waits(Run::Test(at)) {
            self.panels.playtest.start_at = at;
            self.panels.playtest.start_play_test_build(&self.dirs.root.clone());
        }
    }
}

pub fn show(app: &mut ViewerApp, ctx: &egui::Context) {
    if let Some(file) = file_pick::take(KEY) {
        app.game_file_chosen(Path::new(&file));
    }
    let Some(needs) = &app.play_needs else { return };
    let (mut open, mut go, mut cancel) = (true, false, false);
    let title = match needs.what {
        Missing::GameFile => "Where is your game file?",
        Missing::Emulator => "Play needs the emulator",
    };
    AppWindow::modal("play_needs", title).width(460.0).show(ctx, &mut open, |ui| {
        let text = |ui: &mut egui::Ui, s: &str, color| ui.add(egui::Label::new(egui::RichText::new(s).color(color)).wrap());
        match (needs.what, &needs.was) {
            (Missing::GameFile, Some(was)) => {
                text(ui, "To play, DQXI Studio needs your Dragon Quest XI game file (.3ds). It is not where it was before:", theme::TEXT);
                text(ui, &was.shown(), theme::TEXT_DIM);
                text(ui, "If you moved it, choose it again. If you deleted it, copy it back to your PC first.", theme::TEXT);
            }
            (Missing::GameFile, None) => {
                text(ui, "To play, DQXI Studio needs your Dragon Quest XI game file (.3ds), the one you made from your cartridge. It is only read, never changed.", theme::TEXT);
            }
            (Missing::Emulator, _) => {
                text(ui, "Mods are tested in the Azahar emulator, which is not set up yet. The setup can download it for you. Press Play again when it is done.", theme::TEXT);
            }
        }
        if !needs.error.is_empty() {
            ui.add_space(4.0);
            text(ui, &needs.error, theme::ERR);
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let label = if needs.what == Missing::GameFile { "Choose the game file\u{2026}" } else { "Set up the emulator" };
            go = ui.add_enabled(!file_pick::is_open(KEY), theme::filled_button(label, theme::ACCENT)).clicked();
            cancel = widgets::btn(ui, "Cancel").clicked();
        });
    });
    if go && needs.what == Missing::GameFile {
        file_pick::open(ctx, KEY, "Choose your Dragon Quest XI game file", Pick::File("3DS game (*.3ds;*.cci)|*.3ds;*.cci"));
    } else if go {
        app.play_needs = None;
        app.setup.start_at_emulator();
    } else if cancel || !open {
        app.play_needs = None;
    }
}
