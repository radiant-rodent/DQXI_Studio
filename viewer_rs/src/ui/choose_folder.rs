//! The first window of the downloaded exe: where to keep the project. Afterwards the app starts again in
//! that folder and the setup wizard takes over.

use std::path::{Path, PathBuf};

use eframe::egui;

use crate::theme;
use crate::ui::file_pick::{self, Pick};
use crate::workspace;

pub struct ChooseFolder {
    folder: String,
    error: Option<String>,
    shots: Option<crate::shots::Shots>,
}

impl ChooseFolder {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        let now = workspace::find_main().unwrap_or_else(workspace::suggested);
        Self { folder: now.to_string_lossy().into_owned(), error: None, shots: crate::shots::Shots::new() }
    }
}

/// Starts the app again (without `--choose-folder`) and ends this one.
pub fn restart(ctx: &egui::Context) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new(exe);
    crate::shots::hand_on(&mut cmd);
    cmd.spawn().map_err(|e| format!("DQXI Studio could not be started again: {e}"))?;
    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    Ok(())
}

impl eframe::App for ChooseFolder {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(s) = self.shots.as_mut() {
            raw.events.extend(s.next_input());
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        crate::shots::tick_folder(&mut self.shots, ui.ctx());
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::same(32))).show(ui, |ui| {
            ui.horizontal(|ui| {
                let (logo, _) = ui.allocate_exact_size(egui::Vec2::splat(28.0), egui::Sense::hover());
                crate::ui::widgets::paint_app_logo(ui.painter(), logo);
                ui.add_space(4.0);
                ui.label(egui::RichText::new("Welcome to DQXI Studio").size(22.0).color(theme::TEXT).strong());
            });
            ui.add_space(16.0);
            ui.label(egui::RichText::new("Where should your project live?").size(15.0).color(theme::TEXT).strong());
            ui.add_space(6.0);
            ui.label(theme::dim_label(
                "This folder will hold the game data built from your own cartridge dump, your edits and your exported mods. \
                 It needs about 25 GB, so pick a drive with room. Nothing else on your PC is changed.",
            ));
            ui.add_space(12.0);
            if file_pick::path_field(ui, "project_folder", &mut self.folder, r"D:\DQXI Studio", "Choose the project folder", Pick::Folder, f32::INFINITY) {
                self.error = None;
            }
            let path = PathBuf::from(self.folder.trim());
            let problem = workspace::check(&path).err();
            ui.add_space(6.0);
            match (&self.error, &problem) {
                (Some(e), _) | (None, Some(e)) => ui.label(egui::RichText::new(e).color(theme::ERR)),
                _ => {
                    let free = drive_free_gb(&path);
                    let text = if workspace::is_clone(&path) || path.join("dqxi_studio.json").is_file() {
                        "An existing DQXI Studio project: it is used as it is.".to_string()
                    } else {
                        free.map(|g| format!("{g:.0} GB free on this drive")).unwrap_or_default()
                    };
                    let low = free.is_some_and(|g| g < 25.0);
                    ui.label(egui::RichText::new(text).color(if low { theme::ERR } else { theme::TEXT_DIM }))
                }
            };
            ui.add_space(20.0);
            if ui.add_enabled(problem.is_none(), theme::filled_button("Continue", theme::ACCENT)).clicked() {
                self.error = workspace::choose(&path).and_then(|()| restart(ui.ctx())).err();
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.label(theme::faint_label(format!(
                    "DQXI Studio {}. A fan project, not affiliated with Square Enix. No game data is included.",
                    crate::updates::VERSION
                )));
            });
        });
    }
}

fn drive_free_gb(p: &Path) -> Option<f64> {
    let there = p.ancestors().find(|a| a.is_dir())?;
    let free = dqxi_cli::setup::free_bytes(there);
    (free > 0).then_some(free as f64 / (1u64 << 30) as f64)
}
