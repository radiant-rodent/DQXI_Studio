//! DQXI Studio - native, GPU-accelerated project browser and editor.
//! `DQXI-Studio --cli <command>` runs the `dqxi` command line instead of the window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod clipboard;
mod data;
mod icon;
mod math;
mod render;
mod theme;
mod ui;
mod shots;
mod updates;
mod utils;
mod workspace;
#[cfg(test)]
mod tests;

use dqxi_formats::paths::Shown;
use eframe::egui;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--decompiler") {
        std::process::exit(dqxi_decomp::worker::main());
    }
    if let Some(code) = updates::replace_mode() {
        std::process::exit(code);
    }
    if args.first().is_some_and(|a| a == "--cli") {
        std::process::exit(command_line(args[1..].to_vec()));
    }
    report_crashes();
    updates::clean_up();
    let ask = args.iter().any(|a| a == "--choose-folder");
    let root = if ask { None } else { workspace::find() };
    let Some(root) = root else {
        run("DQXI Studio", [760.0, 520.0], |cc| Box::new(ui::choose_folder::ChooseFolder::new(cc)));
        return;
    };
    if let Err(e) = workspace::prepare(&root) {
        fatal(&format!("The project folder {} could not be prepared.\n\n{e}", root.shown()));
        return;
    }
    if let Err(e) = dqxi_formats::projects::renew(&root) {
        fatal(&format!("The game files of this project could not be linked again.\n\n{e}"));
        return;
    }
    // levels made by 0.4.0 and older
    if let Err(e) = dqxi_formats::repair::levels_2d(&root) {
        eprintln!("the 2D maps of the new levels could not be checked: {e}");
    }
    run("DQXI Studio", [1560.0, 940.0], |cc| Box::new(app::ViewerApp::new(cc)));
}

fn run(title: &str, size: [f32; 2], make: impl FnOnce(&eframe::CreationContext<'_>) -> Box<dyn eframe::App>) {
    let icon = egui::IconData { rgba: icon::rgba(64), width: 64, height: 64 };
    let options = eframe::NativeOptions {
        depth_buffer: 24,   // the 3D viewport needs a real depth buffer
        multisampling: 4,   // smooth mesh edges
        viewport: shots::folder()
            .map_or_else(egui::ViewportBuilder::default, |_| egui::ViewportBuilder::default().with_position([-6000.0, 100.0]).with_active(false).with_taskbar(false))
            .with_title(title)
            .with_inner_size(size)
            .with_min_inner_size([size[0].min(1120.0), size[1].min(700.0)])
            .with_icon(std::sync::Arc::new(icon)),
        clipboard_shortcuts: !clipboard::OWN,
        ..Default::default()
    };
    if let Err(e) = eframe::run_native("dqxi-explorer", options, Box::new(|cc| {
        clipboard::install(&cc.egui_ctx);
        Ok(make(cc))
    })) {
        fatal(&format!("The window could not be opened: {e}\n\nDQXI Studio needs a graphics driver with OpenGL. Updating the driver usually helps."));
    }
}

/// `--cli`: the output goes to whoever started this (a pipe, or the terminal it was typed in).
fn command_line(mut args: Vec<String>) -> i32 {
    #[cfg(all(windows, not(debug_assertions)))]
    // SAFETY: plain calls without pointers
    unsafe {
        use windows_sys::Win32::System::Console::*;
        if GetStdHandle(STD_OUTPUT_HANDLE).is_null() {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
    if !args.iter().any(|a| a == "--root") {
        match workspace::find() {
            Some(root) => args.splice(0..0, ["--root".to_string(), root.to_string_lossy().into_owned()]),
            None => {
                eprintln!("no project folder yet: start DQXI Studio once, or pass --root <folder>");
                return 2;
            }
        };
    }
    dqxi_cli::main(args, &["--cli"])
}

fn fatal(text: &str) {
    eprintln!("{text}");
    rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("DQXI Studio").set_description(text).show();
}

/// There is no console to read a crash from: it goes to a file, and the first one is shown.
fn report_crashes() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        before(info);
        let text = format!("DQXI Studio {}\n{info}\n\n{}\n", updates::VERSION, std::backtrace::Backtrace::force_capture());
        let log = std::env::temp_dir().join("DQXI-Studio-crash.txt");
        let _ = std::fs::write(&log, text);
        if !cfg!(debug_assertions) && std::thread::current().name() == Some("main") {
            fatal(&format!("DQXI Studio ran into a problem and has to close.\n\nDetails: {}", log.shown()));
        }
    }));
}
