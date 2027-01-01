//! New items made from a "+1" to "+3" item kept its forge level in older versions, and the game shows them with the
//! name of another item. Asks which of them to repair; "Leave them" is remembered.

use dqxi_formats::repair::{self, Forged};
use eframe::egui;

use crate::app::ViewerApp;
use crate::theme;
use crate::ui::changes::text;
use crate::ui::widgets;
use crate::ui::window::AppWindow;

#[derive(Default)]
pub struct ForgedItems {
    looked: bool,
    pub found: Vec<(Forged, bool)>,
    error: String,
}

impl ForgedItems {
    /// Another mod came in.
    pub fn look_again(&mut self) {
        self.looked = false;
    }
}

pub fn show(app: &mut ViewerApp, ctx: &egui::Context) {
    // the item table must not have edits that are not in the mod yet, and only one window asks at a time
    if app.recovery.asking() || app.recovery.restoring() || app.changes.busy() || app.changes.asking() || app.saving() || app.panels.playtest.running() || app.quit.open() {
        return;
    }
    let root = app.dirs.root.clone();
    if !app.forged.looked {
        if !app.booted() || !app.unsaved().is_empty() {
            return;
        }
        app.forged.looked = true;
        app.forged.error.clear();
        match repair::forged_items(&root) {
            Ok(l) => app.forged.found = l.into_iter().map(|i| (i, true)).collect(),
            Err(e) => app.status = format!("The new items could not be checked: {e}"),
        }
        if !app.forged.found.is_empty() {
            crate::ui::panels::editor::load_entities(&root);
        }
    }
    if app.forged.found.is_empty() {
        return;
    }
    let (mut open, mut fix, mut leave) = (true, false, false);
    AppWindow::modal("forged_items", "Some new items have the wrong name in the game").width(520.0).show(ctx, &mut open, |ui| {
        text(ui, "They were made from a \"+1\", \"+2\" or \"+3\" item, and an older version of DQXI Studio left that number on them. The game then shows the name of another item.", theme::TEXT);
        ui.add_space(6.0);
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            for (i, on) in &mut app.forged.found {
                // the list of names may not have new items yet
                let mut shown = crate::ui::panels::editor::item_name(i.shown_as as u32);
                if shown == format!("item {}", i.shown_as) && !i.shown_name.is_empty() {
                    shown = i.shown_name.replace('\n', " ");
                }
                ui.checkbox(on, format!("{}   (the game shows \"{shown}+{}\")", i.name.replace('\n', " "), i.level)).on_hover_text(format!("Item {}", i.row));
            }
        });
        ui.add_space(6.0);
        text(ui, "Ticked items get their own name back. Nothing else about them changes. Untick an item if you set its forge level yourself.", theme::TEXT_DIM);
        if !app.forged.error.is_empty() {
            text(ui, &app.forged.error, theme::ERR);
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let any = app.forged.found.iter().any(|(_, on)| *on);
            fix = ui.add_enabled(any, theme::filled_button("Repair the ticked items", theme::ACCENT)).clicked();
            leave = widgets::btn(ui, "Leave them all as they are").on_hover_text("You are not asked about these items again").clicked();
        });
    });
    if fix || leave {
        app.answer_forged(fix);
    } else if !open {
        // asked again with the next start
        app.forged.found.clear();
    }
}

impl ViewerApp {
    /// `fix`: the ticked items become plain ones; the others stay and are not asked about again.
    pub fn answer_forged(&mut self, fix: bool) {
        let root = self.dirs.root.clone();
        let (plain, keep): (Vec<_>, Vec<_>) = self.forged.found.iter().cloned().partition(|(_, on)| fix && *on);
        let of = |l: Vec<(Forged, bool)>| l.into_iter().map(|(i, _)| i).collect::<Vec<_>>();
        let (plain, keep) = (of(plain), of(keep));
        match repair::answer_forged(&root, &plain, &keep) {
            Ok(()) => {
                self.forged.found.clear();
                if !plain.is_empty() {
                    self.reload_all();
                    self.status = format!("Repaired {} item{}. The mod from before is in build/mod_backup", plain.len(), if plain.len() == 1 { "" } else { "s" });
                }
            }
            Err(e) => self.forged.error = e,
        }
    }
}
