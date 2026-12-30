//! "Prepare all functions": the C of the whole game at once, for searching in it. Nobody needs it to read a function,
//! so it is offered where it would help, says what it costs, and can be told to be quiet.

use std::sync::Arc;
use std::time::Duration;

use dqxi_decomp::engine::{Engine, Estimate};
use eframe::egui;

use crate::app::ViewerApp;
use crate::theme;
use crate::ui::widgets;
use crate::ui::window::AppWindow;
use crate::utils::{human_count, human_size};

#[derive(Default)]
pub struct Prepare {
    open: bool,
    /// what it takes on this computer; made when the window opens
    estimate: Option<Estimate>,
    /// the user does not want to be reminded; read once
    quiet: Option<bool>,
    /// not now: until the next start
    later: bool,
    /// kept here so that it goes on when the mod's code is saved meanwhile
    engine: Option<Arc<Engine>>,
    delete: bool,
    error: String,
    /// begin as soon as there is a game to read (asked for in the setup)
    pub wanted: bool,
}

fn quiet_file() -> std::path::PathBuf {
    crate::workspace::settings_dir().join("readable_code_quiet.txt")
}

/// Memory that is free now.
pub fn free_memory() -> Option<u64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: the structure is plain data and says its own size
        unsafe {
            let mut m: MEMORYSTATUSEX = std::mem::zeroed();
            m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
            (GlobalMemoryStatusEx(&mut m) != 0).then_some(m.ullAvailPhys)
        }
    }
    #[cfg(not(windows))]
    None
}

/// "about 3 minutes"
pub fn about(t: Duration) -> String {
    match t.as_secs() {
        0..50 => "less than a minute".into(),
        50..100 => "about a minute".into(),
        s if s < 100 * 60 => format!("about {} minutes", (s + 30) / 60),
        s => format!("about {} hours", (s + 1800) / 3600),
    }
}

impl Prepare {
    pub fn ask(&mut self) {
        self.open = true;
        self.estimate = None;
        self.delete = false;
    }

    pub fn running(&self) -> bool {
        self.engine.as_ref().is_some_and(|e| e.all().running())
    }

    /// "Preparing the C of all functions: 45%"
    pub fn status(&self) -> Option<String> {
        let a = self.engine.as_ref()?.all();
        a.running().then(|| format!("Preparing the C of all functions: {:.0}%", a.part() * 100.0))
    }

    fn quiet(&mut self) -> bool {
        self.later || *self.quiet.get_or_insert_with(|| quiet_file().is_file())
    }

    fn never_again(&mut self) {
        self.quiet = Some(true);
        let f = quiet_file();
        _ = f.parent().map(std::fs::create_dir_all);
        _ = std::fs::write(f, "The reminder about preparing the C of all functions is off. Delete this file to see it again.\n");
    }
}

fn engine(app: &ViewerApp) -> Option<Arc<Engine>> {
    Some(app.data.as_deref()?.code.c.as_ref()?.engine.clone())
}

pub fn begin(app: &mut ViewerApp) {
    let Some(e) = engine(app) else { return };
    e.prepare(dqxi_decomp::engine::at_once(free_memory()));
    let p = &mut app.panels.code.prepare;
    p.engine = Some(e);
    p.error.clear();
}

/// Each frame, on every page.
pub fn tick(app: &mut ViewerApp, ctx: &egui::Context) {
    if app.panels.code.prepare.wanted && let Some(d) = app.data.as_mut() {
        d.code.ensure(&app.dirs);
        if d.code.ready {
            app.panels.code.prepare.wanted = false;
            begin(app);
        }
    }
    if app.panels.code.prepare.running() {
        ctx.request_repaint_after(Duration::from_millis(250));
    } else if let Some(e) = app.panels.code.prepare.engine.take() {
        let a = e.all();
        let (have, all) = e.prepared();
        app.panels.code.prepare.error = a.error();
        app.status = match a.error() {
            s if !s.is_empty() => format!("Preparing the C stopped: {s}"),
            _ if e.is_whole() => format!("The C of all {} functions is ready to be searched", human_count(have)),
            _ => format!("Stopped. The C of {} of {} functions is ready", human_count(have), human_count(all)),
        };
        app.panels.code.prepare.estimate = None;
        if let Some(c) = app.data.as_mut().and_then(|d| d.code.c.as_mut()) {
            c.forget();
        }
    }
    window(app, ctx);
}

/// The line above the functions: how far it is, or that there is such a thing.
pub fn strip(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let Some(e) = engine(app) else { return };
    let running = app.panels.code.prepare.running();
    if !running && (e.is_whole() || app.panels.code.prepare.quiet()) {
        return;
    }
    egui::Frame::new().fill(theme::BG_RAISED).inner_margin(egui::Margin::symmetric(10, 5)).show(ui, |ui| {
        ui.horizontal(|ui| {
            if running {
                progress(ui, &e, 260.0);
                return;
            }
            ui.label(theme::dim_label("A function is turned into C when you open it. To search the C of the whole game, let all of them be prepared once."));
            let p = &mut app.panels.code.prepare;
            if widgets::btn_small(ui, "Time and space\u{2026}").on_hover_text("Shows how long it takes on this computer and how much space it needs. Nothing begins yet.").clicked() {
                p.ask();
            }
            if widgets::btn_small(ui, "Not now").clicked() {
                p.later = true;
            }
            if widgets::btn_small(ui, "Don't show again").on_hover_text("You can still start it with \"Prepare all\" at the top").clicked() {
                p.never_again();
            }
        });
        ui.set_min_width(ui.available_width());
    });
}

fn progress(ui: &mut egui::Ui, e: &Engine, width: f32) {
    use std::sync::atomic::Ordering::Relaxed;
    let a = e.all();
    let (done, total) = (a.done.load(Relaxed), a.total.load(Relaxed));
    ui.add(egui::ProgressBar::new(a.part()).desired_width(width).text(format!("{} of {}", human_count(done), human_count(total))));
    ui.label(theme::dim_label(match (a.stopping(), a.left()) {
        (true, _) => "Stopping\u{2026}".into(),
        (_, Some(t)) => format!("{} left", about(t)),
        _ => "You can go on working".to_string(),
    }));
    if ui.add_enabled(!a.stopping(), egui::Button::new("Stop")).on_hover_text("What is done stays. You can go on later.").clicked() {
        a.stop();
    }
}

/// Said where something needs all of the C: "To find X, ..."
pub fn needed(app: &mut ViewerApp, ui: &mut egui::Ui, why: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(theme::dim_label(why));
        if app.panels.code.prepare.running() {
            ui.label(theme::accent(app.panels.code.prepare.status().unwrap_or_default()));
        } else if widgets::btn_small(ui, "Prepare all functions\u{2026}").clicked() {
            app.panels.code.prepare.ask();
        }
    });
}

fn window(app: &mut ViewerApp, ctx: &egui::Context) {
    if !app.panels.code.prepare.open {
        return;
    }
    let Some(e) = engine(app) else { return };
    let (mut open, mut start, mut close) = (true, false, false);
    let p = &mut app.panels.code.prepare;
    AppWindow::floating("code_prepare", "C of the whole game").size(560.0, 330.0).min_size(420.0, 240.0).show(ctx, &mut open, |ui| {
        let (have, all) = e.prepared();
        let text = |ui: &mut egui::Ui, s: String| _ = ui.add(egui::Label::new(egui::RichText::new(s).color(theme::TEXT)).wrap());
        text(ui, "You do not need this to read functions: each one is turned into C when you open it. Prepare all of them if you want to".into());
        for l in ["search the C of the whole game", "see where a variable is used", "open every function without waiting"] {
            text(ui, format!("  \u{2022}  {l}"));
        }
        ui.add_space(10.0);
        if p.running() {
            ui.horizontal(|ui| progress(ui, &e, 260.0));
            ui.add_space(6.0);
            ui.label(theme::dim_label("You can close this window and go on working. It stops when you close DQXI Studio, and what is done stays."));
            return;
        }
        if !p.error.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(&p.error).color(theme::ERR)).wrap());
        }
        if !e.is_whole() {
            let est = *p.estimate.get_or_insert_with(|| e.estimate(free_memory()));
            egui::Grid::new("prepare_costs").num_columns(2).spacing([18.0, 5.0]).show(ui, |ui| {
                let mut row = |a: &str, b: String| {
                    ui.label(theme::dim_label(a));
                    ui.label(b);
                    ui.end_row();
                };
                row("Functions", if have > 0 { format!("{} ({} are ready already)", human_count(est.functions), human_count(have)) } else { human_count(est.functions) });
                row("Time", format!("{}{}", about(est.time), if est.measured { ", going by the functions you opened" } else { "; slower on an old computer" }));
                row("Space on the disk", format!("about {}, once for all projects", human_size(est.bytes)));
                row("Meanwhile", format!("{} of {} processors and up to {} of memory are in use", est.at_once, std::thread::available_parallelism().map_or(1, |n| n.get()), human_size(est.at_once as u64 * dqxi_decomp::engine::MEMORY_EACH)));
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                start = ui.add(theme::filled_button("Prepare all now", theme::ACCENT)).clicked();
                close = widgets::btn(ui, "Not now").clicked();
            });
        } else {
            text(ui, format!("All {} functions are ready. They take {} on the disk.", human_count(all), human_size(e.store().bytes())));
        }
        if have > 0 {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if !p.delete {
                    if widgets::btn_small(ui, "Delete the prepared C\u{2026}").clicked() {
                        p.delete = true;
                    }
                    ui.label(theme::faint_label(human_size(e.store().bytes())));
                } else {
                    ui.label("Delete it? It can be made again at any time.");
                    if widgets::btn_small(ui, "Delete").clicked() {
                        p.error = e.clear().err().unwrap_or_default();
                        (p.delete, p.estimate) = (false, None);
                    }
                    if widgets::btn_small(ui, "Keep").clicked() {
                        p.delete = false;
                    }
                }
            });
        }
    });
    p.open = open && !close;
    if start {
        begin(app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_said_roughly() {
        let s = |n| about(Duration::from_secs(n));
        assert_eq!((s(20), s(70), s(170), s(7300)), ("less than a minute".into(), "about a minute".into(), "about 3 minutes".into(), "about 2 hours".into()));
    }
}
