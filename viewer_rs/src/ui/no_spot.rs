//! Play in a level the hero cannot be put into: says what is missing and how to add it. Nothing is started instead.

use eframe::egui;

use crate::app::ViewerApp;
use crate::theme;
use crate::ui::panels::editor::play_spot::Lacks;
use crate::ui::widgets;
use crate::ui::window::AppWindow;

pub struct NoSpot {
    pub place: String,
    pub lacks: Lacks,
    /// a 3D room that goes with the level's 2D map: name and id of its level
    pub fits: Option<(String, String)>,
    /// the level's other version (2D for 3D) can be played
    pub other: bool,
}

impl NoSpot {
    pub fn title(&self) -> &'static str {
        match self.lacks {
            Lacks::Room => "No 3D room in this level",
            Lacks::SpawnPoint => "No spawn point in this level",
            Lacks::Collision => "No collision in this level",
            Lacks::Map2d => "No 2D map in this level",
        }
    }

    pub fn why(&self) -> String {
        let p = &self.place;
        match self.lacks {
            Lacks::Room => format!("{p} exists only in 2D. In 3D it has no walls, no floor and no collision, so the hero has nothing to stand on."),
            Lacks::SpawnPoint => format!("{p} has a 3D room, but no spawn point, so the game has nowhere to put the hero."),
            Lacks::Collision => format!("{p} has no collision in 3D, so there is no floor the hero could stand on."),
            Lacks::Map2d => format!("{p} has nothing in its 2D version, so there is no place for the hero."),
        }
    }

    pub fn steps(&self) -> Vec<String> {
        let steps: &[&str] = match (self.lacks, &self.fits) {
            (Lacks::Room, Some((room, _))) => {
                return vec![
                    format!("Give it a 3D room. Its 2D map is the one of {room}, so that level's 3D room fits: use the button below. Collision comes with it."),
                    "Add a spawn point: Add > Spawn point in the toolbar.".into(),
                    "Save with Ctrl+S, then press Play again.".into(),
                ];
            }
            (Lacks::SpawnPoint, _) => &[
                "Add a spawn point with the button below. It is also in the toolbar: Add > Spawn point.",
                "Move it to where the hero should appear.",
                "Save with Ctrl+S, then press Play again.",
            ],
            (Lacks::Room | Lacks::Collision, _) => &[
                "Open a level that has the kind of 3D room you want.",
                "In the toolbar, open the \u{2026} menu and choose \"New level from this one\". The copy has the room, its collision and its spawn points.",
                "Change the copy as you like, save it and press Play.",
            ],
            (Lacks::Map2d, _) => &[],
        };
        steps.iter().map(|s| s.to_string()).collect()
    }
}

impl ViewerApp {
    /// Play where the open level is being edited, or say what the level lacks for that.
    pub fn play_here(&mut self) {
        if !self.level_cannot_play() {
            let at = self.panels.editor.play_spot(&self.dirs.root);
            self.start_run_at(true, at);
        }
    }

    pub fn level_cannot_play(&mut self) -> bool {
        if self.panels.playtest.running() {
            return false;
        }
        self.no_spot = self.panels.editor.no_spot(&self.dirs.root);
        let Some(n) = &self.no_spot else { return false };
        self.status = n.why();
        true
    }

    /// Gives the level the 3D room that goes with its 2D map, then says what is missing next.
    pub fn use_fitting_room(&mut self) {
        let Some((name, id)) = self.no_spot.take().and_then(|n| n.fits) else { return };
        self.go(crate::app::Section::Editor);
        self.status = match self.panels.editor.use_room(&self.dirs.root.clone(), &id) {
            Ok(()) => {
                self.level_cannot_play();
                format!("The level now shows the 3D room of {name}. This is saved in the mod.")
            }
            Err(e) => format!("The room could not be set: {e}"),
        };
    }

    pub fn add_spawn_point(&mut self) {
        self.no_spot = None;
        self.go(crate::app::Section::Editor);
        self.status = match self.panels.editor.add_spawn_point(&self.dirs.root) {
            Ok(()) => "Added a spawn point. Move it to where the hero should appear, save with Ctrl+S, then press Play.".into(),
            Err(e) => e,
        };
    }
}

pub fn show(app: &mut ViewerApp, ctx: &egui::Context) {
    let Some(n) = &app.no_spot else { return };
    let (mut open, mut add, mut switch, mut close) = (true, false, false, false);
    let mut room = false;
    AppWindow::modal("no_spot", n.title()).width(480.0).show(ctx, &mut open, |ui| {
        let text = |ui: &mut egui::Ui, s: &str| ui.add(egui::Label::new(egui::RichText::new(s).color(theme::TEXT)).wrap());
        text(ui, &n.why());
        let steps = n.steps();
        if !steps.is_empty() {
            ui.add_space(8.0);
            ui.label(egui::RichText::new("To play it").strong());
            for (i, s) in steps.iter().enumerate() {
                text(ui, &format!("{}.  {s}", i + 1));
            }
        }
        if n.other {
            ui.add_space(8.0);
            text(ui, if n.lacks == Lacks::Map2d { "Its 3D version can be played: switch to 3D, then press Play." } else { "Its 2D version can be played as it is: switch to 2D, then press Play." });
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if n.fits.is_some() {
                room = ui.add(theme::filled_button("Use that 3D room", theme::ACCENT)).on_hover_text("Both levels then share the room: a change to its walls or floor shows in both").clicked();
            }
            if n.lacks == Lacks::SpawnPoint {
                add = ui.add(theme::filled_button("Add a spawn point", theme::ACCENT)).clicked();
            }
            if n.other {
                switch = widgets::btn(ui, if n.lacks == Lacks::Map2d { "Switch to 3D" } else { "Switch to 2D" }).clicked();
            }
            close = widgets::btn(ui, "Close").clicked();
        });
    });
    if room {
        app.use_fitting_room();
    } else if add {
        app.add_spawn_point();
    } else if switch {
        app.panels.editor.view2d.on = n.lacks != Lacks::Map2d;
        app.no_spot = None;
        app.go(crate::app::Section::Editor);
    } else if close || !open {
        app.no_spot = None;
    }
}
