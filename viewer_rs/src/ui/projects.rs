//! File > Projects: several mods on one set of game data (`dqxi_formats::projects`). Switching starts the app again in the
//! other folder, after the usual question about unsaved edits.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use dqxi_formats::projects::{self, Entry, List};
use eframe::egui;

use crate::app::ViewerApp;
use crate::theme;
use crate::ui::icons::{self, Icon};
use crate::ui::widgets;
use crate::ui::window::AppWindow;

#[derive(Default)]
pub struct Projects {
    pub open: bool,
    list: List,
    /// the line below each project's name, in the order of `list`
    about: Vec<String>,
    /// `path` of the open project in the list
    here: String,
    main: PathBuf,
    pub name: String,
    copy: bool,
    /// the form for a new project is open
    pub adding: bool,
    /// the one being renamed, and its new name
    renaming: Option<(String, String)>,
    /// asked to delete once; the second click does it
    deleting: Option<String>,
    pub note: String,
    making: Option<Receiver<Result<Entry, String>>>,
    pub error: String,
    /// opened when this window has closed
    pub next: Option<PathBuf>,
}

impl Projects {
    fn read(&mut self, root: &std::path::Path) {
        self.main = projects::main_of(root);
        self.here = List::key(&self.main, root);
        self.list = projects::all(root);
        self.about = self.list.projects.iter().map(|e| about(&projects::folder(root, e))).collect();
    }

    pub fn making(&self) -> bool {
        self.making.is_some()
    }
}

/// When something in a project was changed last, and in how many levels.
fn about(dir: &std::path::Path) -> String {
    fn newest(dir: &std::path::Path, last: &mut Option<std::time::SystemTime>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                newest(&e.path(), last);
            } else if e.file_name() != "mod.json" {
                *last = (*last).max(m.modified().ok());
            }
        }
    }
    let mut last = None;
    newest(&dir.join("mod"), &mut last);
    newest(&dir.join("editor_projects"), &mut last);
    let Some(last) = last else { return "No changes yet".into() };
    let secs = std::time::SystemTime::now().duration_since(last).map_or(0, |d| d.as_secs());
    let when = crate::ui::panels::overview::ago("Last change", secs);
    let levels = std::fs::read_dir(dir.join("mod/romfs/level3d")).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "pack")).count();
    match levels {
        0 => when,
        1 => format!("{when} \u{00b7} 1 level changed"),
        n => format!("{when} \u{00b7} {n} levels changed"),
    }
}

/// What the open project is called; `None` while there is only one.
pub fn open_name(root: &std::path::Path) -> Option<String> {
    let l = projects::all(root);
    let key = List::key(&projects::main_of(root), root);
    l.name_of(&key).filter(|_| l.projects.len() > 1).map(str::to_string)
}

impl ViewerApp {
    pub fn show_projects(&mut self) {
        let root = self.dirs.root.clone();
        self.projects.read(&root);
        self.projects.error.clear();
        self.projects.note.clear();
        self.projects.deleting = None;
        self.projects.renaming = None;
        self.projects.adding = false;
        self.projects.open = true;
    }

    pub fn create_project(&mut self) {
        let (root, name, copy) = (self.dirs.root.clone(), self.projects.name.clone(), self.projects.copy);
        let (tx, rx) = channel();
        self.projects.error.clear();
        self.projects.making = Some(rx);
        std::thread::spawn(move || _ = tx.send(projects::create(&root, &name, copy)));
    }

    pub fn delete_project(&mut self, key: &str) {
        let root = self.dirs.root.clone();
        self.projects.deleting = None;
        self.projects.error.clear();
        self.projects.note.clear();
        match projects::delete(&root, key) {
            Ok(kept) => self.projects.note = format!("Deleted. A copy of its mod is kept in {}", kept.display()),
            Err(e) => self.projects.error = e,
        }
        self.projects.read(&root);
    }

    /// Closes the app, asking about unsaved edits as always, and opens it again with this project.
    pub fn switch_project(&mut self, ctx: &egui::Context, e: &Entry) {
        let to = projects::folder(&self.dirs.root, e);
        if let Some(why) = refused(self, &to) {
            self.projects.error = why;
            return;
        }
        self.projects.next = Some(to);
        self.projects.open = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// The window is closing for good.
    pub fn start_next_project(&mut self) {
        let Some(to) = self.projects.next.take() else { return };
        let main = projects::main_of(&self.dirs.root);
        let _ = projects::remember(&self.dirs.root, &List::key(&main, &to));
        if cfg!(test) {
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        // the start level named for the first project is not in the other one
        let mut next = std::process::Command::new(exe);
        next.env("DQXI_PROJECT_ROOT", &to).env_remove("DQXI_EDITOR_MAP");
        if let Some(d) = crate::shots::folder() {
            next.env("DQXI_SHOT_STEPS", "now;x;changes;projects").env("DQXI_SHOTS", d.join("next"));
        }
        let _ = next.spawn();
    }
}

fn refused(app: &ViewerApp, to: &std::path::Path) -> Option<String> {
    let made = projects::other_game(&projects::main_of(&app.dirs.root), to)?;
    Some(format!("This project was made with the game version \"{}\". Switch to that version in the main project first, then open it.", app.versions.label(&made)))
}

pub fn show(app: &mut ViewerApp, ctx: &egui::Context) {
    let done = app.projects.making.as_ref().map(Receiver::try_recv);
    match done {
        None => {}
        Some(Err(TryRecvError::Empty)) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
        Some(done) => {
            app.projects.making = None;
            match done.unwrap_or_else(|_| Err("It stopped with an error".into())) {
                Ok(e) => {
                    app.projects.name.clear();
                    app.projects.adding = false;
                    app.switch_project(ctx, &e);
                }
                Err(e) => app.projects.error = e,
            }
            let root = app.dirs.root.clone();
            app.projects.read(&root);
        }
    }
    if !app.projects.open {
        return;
    }
    let root = app.dirs.root.clone();
    let (mut open, mut switch, mut create, mut rename, mut delete) = (true, None, false, None, None);
    let busy = app.projects.making();
    let p = &mut app.projects;
    AppWindow::modal("projects", "Projects").subtitle("Each one is a mod of its own").width(560.0).show(ctx, &mut open, |ui| {
        for (text, color) in [(&p.error, theme::ERR), (&p.note, theme::TEXT_DIM)] {
            if !text.is_empty() {
                ui.add(egui::Label::new(egui::RichText::new(text).color(color)).wrap());
                ui.add_space(4.0);
            }
        }
        ui.spacing_mut().item_spacing.y = 8.0;
        for (i, e) in p.list.projects.iter().enumerate() {
            let here = e.path == p.here;
            card(ui, here, |ui| {
                if let Some((_, name)) = p.renaming.as_mut().filter(|(k, _)| *k == e.path) {
                    ui.horizontal(|ui| {
                        tile(ui, Icon::Folder, here);
                        let edit = ui.add(egui::TextEdit::singleline(name).desired_width(280.0));
                        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.memory(|m| m.focused().is_none()) && !enter {
                            edit.request_focus();
                        }
                        if ui.add(theme::filled_button("Rename", theme::ACCENT)).clicked() || enter {
                            rename = Some((e.path.clone(), Some(name.clone())));
                        }
                        if widgets::btn(ui, "Cancel").clicked() {
                            rename = Some((e.path.clone(), None));
                        }
                    });
                    return;
                }
                ui.horizontal(|ui| {
                    tile(ui, Icon::Folder, here);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        icons::icon_menu_button(ui, &format!("project_{}", e.path), Icon::More, None, "Rename, show folder or delete", |ui| {
                            if widgets::menu_row(ui, "Rename", "", None, false, true) {
                                rename = Some((e.path.clone(), Some(String::new())));
                                ui.close();
                            }
                            if widgets::menu_row(ui, "Show folder", "", None, false, true) {
                                let _ = std::process::Command::new("explorer").arg(projects::folder(&root, e)).spawn();
                                ui.close();
                            }
                            if projects::can_delete(&root, e) && widgets::menu_row(ui, "Delete\u{2026}", "", None, true, !busy) {
                                p.deleting = Some(e.path.clone());
                                ui.close();
                            }
                        });
                        if here {
                            ui.label(egui::RichText::new("Open now").color(theme::ACCENT));
                        } else if widgets::btn_secondary(ui, "Open", None, !busy).on_hover_text("DQXI Studio closes and starts again with this project").clicked() {
                            switch = Some(e.clone());
                        }
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.add(egui::Label::new(egui::RichText::new(&e.name).color(theme::TEXT).size(14.0).strong()).truncate());
                            ui.add(egui::Label::new(theme::dim_label(p.about.get(i).map_or("", String::as_str))).truncate());
                        });
                    });
                });
                if p.deleting.as_deref() == Some(e.path.as_str()) {
                    ui.add(egui::Label::new("Delete this project? A copy of its mod is kept in the folder projects/deleted.").wrap());
                    ui.horizontal(|ui| {
                        if widgets::btn_destructive(ui, "Delete", None, !busy).clicked() {
                            delete = Some(e.path.clone());
                        }
                        if widgets::btn(ui, "Cancel").clicked() {
                            p.deleting = None;
                        }
                    });
                }
            });
        }
        if !p.adding && !busy {
            if widgets::btn_tinted(ui, "New project", Some(Icon::Plus), true).clicked() {
                p.adding = true;
                p.error.clear();
                p.note.clear();
            }
            return;
        }
        widgets::form_card(ui, "New project", |ui| {
            ui.add_enabled_ui(!busy, |ui| {
                ui.label(theme::dim_label("Name"));
                let edit = ui.add(egui::TextEdit::singleline(&mut p.name).hint_text("For example Harder bosses").desired_width(f32::INFINITY));
                if p.name.is_empty() && ui.memory(|m| m.focused().is_none()) {
                    edit.request_focus();
                }
                ui.label(theme::dim_label("Start with"));
                ui.radio_value(&mut p.copy, false, "The unchanged game");
                let now = p.list.name_of(&p.here).unwrap_or(projects::MAIN).to_string();
                ui.radio_value(&mut p.copy, true, format!("A copy of \"{now}\", with everything saved in it"));
            });
            ui.horizontal(|ui| {
                let bad = projects::check_name(&root, &p.name, None).err();
                if ui.add_enabled(!busy && bad.is_none(), theme::filled_button("Create and open", theme::ACCENT)).on_disabled_hover_text(bad.unwrap_or("Please wait")).clicked() {
                    create = true;
                }
                if busy {
                    ui.spinner();
                    ui.label(theme::dim_label("Setting it up\u{2026}"));
                } else {
                    if widgets::btn(ui, "Cancel").clicked() {
                        p.adding = false;
                        p.name.clear();
                    }
                    ui.label(theme::faint_label("Needs little space: the game files are shared."));
                }
            });
        });
    });
    app.projects.open &= open;
    match rename {
        // the button in the list: start with the name it has
        Some((key, Some(new))) if new.is_empty() && app.projects.renaming.as_ref().is_none_or(|(k, _)| *k != key) => {
            let name = app.projects.list.name_of(&key).unwrap_or("").to_string();
            app.projects.renaming = Some((key, name));
        }
        Some((key, Some(new))) => match projects::rename(&root, &key, &new) {
            Ok(()) => {
                app.projects.renaming = None;
                app.projects.error.clear();
                app.projects.read(&root);
                title(&root, ctx);
            }
            Err(e) => app.projects.error = e,
        },
        Some((_, None)) => app.projects.renaming = None,
        None => {}
    }
    if let Some(key) = delete {
        app.delete_project(&key);
    }
    if create {
        app.create_project();
    }
    if let Some(e) = switch {
        app.switch_project(ctx, &e);
    }
}

/// One project in the list; the open one has an amber edge.
fn card(ui: &mut egui::Ui, here: bool, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(egui::Stroke::new(1.0, if here { theme::ACCENT_DIM } else { theme::BORDER }))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            body(ui);
        });
}

fn tile(ui: &mut egui::Ui, icon: Icon, here: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(36.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 7.0, theme::BG_SOFT);
    icons::paint(ui.painter(), egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(18.0)), icon, if here { theme::ACCENT } else { theme::TEXT_DIM });
    ui.add_space(4.0);
}

/// The window's title says which project is open once there are several.
pub fn title(root: &std::path::Path, ctx: &egui::Context) {
    let name = open_name(root).map_or("DQXI Studio".to_string(), |n| format!("{n} \u{2013} DQXI Studio"));
    ctx.send_viewport_cmd(egui::ViewportCommand::Title(name));
}
