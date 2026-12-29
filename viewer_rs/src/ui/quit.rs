//! Leaving the app, playing and exporting. Saves run on worker threads, so the window may only close, and the mod only be
//! exported, once they are done and worked.

use std::sync::mpsc::{Receiver, TryRecvError};

use eframe::egui;

use crate::app::ViewerApp;
use crate::theme;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quit {
    #[default]
    Idle,
    /// the unsaved-changes dialog is up
    Ask,
    /// "Save all and quit": saves that were already running finish first, so the newest edits are saved after them
    Settle,
    /// waiting for running saves; one that fails keeps the window open
    Saving,
    /// "Quit without saving": a file being written is still finished
    Drain,
    /// the next close request goes through
    Leave,
}

/// What the app has to do after a frame's step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Nothing,
    SaveAll,
    Close,
}

impl Quit {
    /// The window is asked to close; false when it has to stay open for now.
    pub fn close_requested(&mut self, busy: bool, unsaved: bool) -> bool {
        match self {
            Quit::Leave => return true,
            Quit::Idle if unsaved => *self = Quit::Ask,
            Quit::Idle if busy => *self = Quit::Saving,
            Quit::Idle => return true,
            _ => {}
        }
        false
    }

    /// One frame. `busy`: a save is running; `failed`: a save did not work.
    pub fn step(&mut self, busy: bool, failed: bool) -> Next {
        if busy {
            return Next::Nothing;
        }
        match self {
            Quit::Settle => {
                *self = Quit::Saving;
                Next::SaveAll
            }
            Quit::Saving if failed => {
                *self = Quit::Ask;
                Next::Nothing
            }
            Quit::Saving | Quit::Drain => {
                *self = Quit::Leave;
                Next::Close
            }
            _ => Next::Nothing,
        }
    }
}

/// What happens once nothing is left to save.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Then {
    #[default]
    Close,
    Play,
    Export,
}

#[derive(Default)]
pub struct QuitState {
    step: Quit,
    then: Then,
    /// saves that did not work, shown in the dialog
    errors: Vec<String>,
    /// a Save to mod of a level ran while waiting (an older failure of it must not block leaving)
    level_ran: bool,
}

impl QuitState {
    /// Play or Export was pressed; true when it can start right away, else the dialog takes over.
    pub fn ask_before_run(&mut self, play: bool, busy: bool, unsaved: bool) -> bool {
        *self = QuitState { then: if play { Then::Play } else { Then::Export }, ..Default::default() };
        self.step.close_requested(busy, unsaved)
    }

    /// The same as a click on one of the dialog's buttons.
    #[cfg(test)]
    pub fn choose(&mut self, step: Quit) {
        self.step = step;
    }

    /// The dialog is up.
    pub fn open(&self) -> bool {
        !matches!(self.step, Quit::Idle | Quit::Leave)
    }
}

/// The result of a save on a worker thread, once it is there. A worker that died without one counts as failed.
pub fn finished<T>(job: &mut Option<Receiver<Result<T, String>>>) -> Option<Result<T, String>> {
    let result = match job.as_ref()?.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => Err("the save job stopped without a result".into()),
    };
    *job = None;
    Some(result)
}

/// Each frame: holds back closing the window while edits are unsaved or saves are running, and draws the dialog.
pub fn show(app: &mut ViewerApp, ctx: &egui::Context) {
    if ctx.input(|i| i.viewport().close_requested()) {
        if app.quit.then != Then::Close {
            app.quit = QuitState::default();
        }
        let (busy, unsaved) = (app.saving(), !app.unsaved().is_empty());
        let now = app.quit.step == Quit::Leave;
        if !app.quit.step.close_requested(busy, unsaved) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        } else {
            if !now {
                app.leave();
            }
            app.start_next_project();
        }
    }
    if !app.quit.open() {
        return;
    }
    if app.quit.step != Quit::Ask {
        app.quit.level_ran |= app.panels.editor.saving();
        app.poll_saves(ctx);
        let busy = app.saving();
        let mut errors = Vec::new();
        if !busy {
            errors = app.save_errors();
            if app.quit.level_ran {
                errors.extend(app.panels.editor.mod_save_errors());
            }
        }
        let next = app.quit.step.step(busy, !errors.is_empty());
        if app.quit.step == Quit::Ask {
            app.quit.errors = errors;
        }
        match next {
            Next::SaveAll => app.save_all(),
            Next::Close if app.quit.then != Then::Close => {
                let play = app.quit.then == Then::Play;
                app.quit = QuitState::default();
                app.panels.playtest.start_export(&app.dirs.root.clone(), play);
                return;
            }
            Next::Close => {
                app.leave();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            Next::Nothing => {}
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    dialog(app, ctx);
}

fn dialog(app: &mut ViewerApp, ctx: &egui::Context) {
    let mut open = true;
    let mut go = None;
    let then = app.quit.then;
    let (save, skip) = match then {
        Then::Close if app.projects.next.is_some() => ("Save all and switch", "Switch without saving"),
        Then::Close => ("Save all and quit", "Quit without saving"),
        Then::Play => ("Save all and play", "Play without them"),
        Then::Export => ("Save all and export", "Export without them"),
    };
    if app.quit.step == Quit::Ask {
        let unsaved = if then == Then::Close { app.unsaved() } else { app.not_in_mod() };
        let errors = &app.quit.errors;
        let title = if errors.is_empty() { "Unsaved changes" } else { "Saving did not work" };
        crate::ui::window::AppWindow::modal("quit_prompt", title).width(440.0).show(ctx, &mut open, |ui| {
            for e in errors.iter().take(8) {
                ui.label(egui::RichText::new(e).color(theme::ERR));
            }
            if errors.is_empty() {
                ui.label(if then == Then::Close { "These edits are not saved:" } else { "The mod does not have these edits yet:" });
                for line in unsaved.iter().take(8) {
                    ui.label(theme::faint_label(line.clone()));
                }
                if unsaved.len() > 8 {
                    ui.label(theme::faint_label(format!("... and {} more", unsaved.len() - 8)));
                }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add(theme::filled_button(save, theme::ACCENT)).clicked() {
                    go = Some(Quit::Settle);
                }
                if crate::ui::widgets::btn(ui, skip).clicked() {
                    go = Some(Quit::Drain);
                }
                if crate::ui::widgets::btn(ui, "Cancel").clicked() {
                    go = Some(Quit::Idle);
                }
            });
        });
    } else {
        crate::ui::window::AppWindow::modal("quit_wait", "Saving").width(440.0).show(ctx, &mut open, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(match then {
                    Then::Close => "DQXI Studio closes when the running saves are done.",
                    Then::Play => "The game starts when the running saves are done.",
                    Then::Export => "The export starts when the running saves are done.",
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if crate::ui::widgets::btn(ui, if then == Then::Close { "Stay open" } else { "Cancel" }).clicked() {
                    go = Some(Quit::Idle);
                }
                if then == Then::Close && crate::ui::widgets::btn(ui, "Quit now").on_hover_text("Cuts off the running save; the file it writes may be damaged").clicked() {
                    go = Some(Quit::Leave);
                }
            });
        });
    }
    if !open {
        go = Some(Quit::Idle);
    }
    if go == Some(Quit::Idle) {
        app.projects.next = None;
    }
    if let Some(step) = go {
        app.quit = QuitState { step, then: if step == Quit::Idle { Then::Close } else { then }, ..Default::default() };
        ctx.request_repaint();
        if step == Quit::Leave {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_all_and_quit_waits_for_the_saves() {
        let mut q = Quit::Settle;
        assert_eq!(q.step(true, false), Next::Nothing, "an older save still runs");
        assert_eq!(q.step(false, false), Next::SaveAll);
        assert_eq!(q.step(true, false), Next::Nothing, "closed while a save was running");
        assert!(!q.close_requested(true, true), "closed by a second click on X");
        assert_eq!(q.step(true, false), Next::Nothing);
        assert_eq!(q.step(false, false), Next::Close);
        assert!(q.close_requested(false, true));
    }

    #[test]
    fn a_failed_save_keeps_the_window_open() {
        let mut q = Quit::Saving;
        assert_eq!(q.step(false, true), Next::Nothing, "closed although a save failed");
        assert_eq!(q, Quit::Ask);
    }

    #[test]
    fn quitting_without_saving_finishes_the_file_being_written() {
        let mut q = Quit::Drain;
        assert_eq!(q.step(true, false), Next::Nothing);
        assert_eq!(q.step(false, true), Next::Close);
    }

    #[test]
    fn closing_the_window_waits_for_a_save_started_before() {
        let mut q = Quit::Idle;
        assert!(!q.close_requested(true, false));
        assert_eq!(q.step(true, false), Next::Nothing);
        assert_eq!(q.step(false, false), Next::Close);
        assert!(Quit::Idle.close_requested(false, false), "nothing to save, nothing running");
        let mut q = Quit::Idle;
        assert!(!q.close_requested(false, true));
        assert_eq!(q, Quit::Ask);
    }

    #[test]
    fn a_save_thread_that_died_is_a_failed_save() {
        let (tx, rx) = std::sync::mpsc::channel::<Result<String, String>>();
        let mut job = Some(rx);
        assert!(finished(&mut job).is_none() && job.is_some(), "still running");
        drop(tx);
        assert!(finished(&mut job).is_some_and(|r| r.is_err()) && job.is_none());
    }
}
