//! The Level Editor's preview clock: one time source for everything that moves in the 3D and 2D views (map and prop
//! animations, light effects, animated tiles, character idles, NPCs walking their paths). Pausing it freezes all of
//! them on the current frame; playing again continues from there.

use std::sync::Mutex;

use eframe::egui;

struct Clock {
    paused: bool,
    /// real time (egui) at the last resume
    base_real: f64,
    /// clock time at the last resume / pause
    base_clock: f64,
}

static CLOCK: Mutex<Clock> = Mutex::new(Clock { paused: false, base_real: 0.0, base_clock: 0.0 });

fn real(ctx: &egui::Context) -> f64 {
    ctx.input(|i| i.time)
}

/// Seconds of preview time (stands still while paused).
pub fn now(ctx: &egui::Context) -> f64 {
    let r = real(ctx);
    let c = CLOCK.lock().unwrap();
    if c.paused { c.base_clock } else { c.base_clock + (r - c.base_real) }
}

pub fn paused() -> bool {
    CLOCK.lock().unwrap().paused
}

pub fn set_paused(ctx: &egui::Context, paused: bool) {
    let r = real(ctx);
    let mut c = CLOCK.lock().unwrap();
    if paused == c.paused {
        return;
    }
    if paused {
        c.base_clock += r - c.base_real;
    }
    c.base_real = r;
    c.paused = paused;
    ctx.request_repaint();
}

pub fn toggle(ctx: &egui::Context) {
    set_paused(ctx, !paused());
}

/// While paused: move the frozen clock by `secs` (frame stepping).
pub fn step(ctx: &egui::Context, secs: f64) {
    let mut c = CLOCK.lock().unwrap();
    if c.paused {
        c.base_clock = (c.base_clock + secs).max(0.0);
    }
    ctx.request_repaint();
}

/// The toolbar's play / pause button (plus a frame step while paused).
pub fn button(ui: &mut egui::Ui, key_label: &str) {
    use crate::ui::icons::{self, Icon};
    let p = paused();
    let tip = if p {
        format!("Play  ({key_label})\nAnimations are paused: map and prop animations, lights and effects, animated tiles, idle poses and NPC walks stand still")
    } else {
        format!("Pause all animations  ({key_label})\nMap and prop animations, lights and effects, animated tiles, idle poses and NPC walks")
    };
    let icon = if p { Icon::Play } else { Icon::Pause };
    let label = if p { "Animations paused" } else { "Animations" };
    if crate::ui::widgets::tool_button(ui, icon, label, p, true, &tip).clicked() {
        toggle(ui.ctx());
    }
    if p && icons::icon_button(ui, Icon::SkipForward, false, true, "Step one frame (1/30 s)").clicked() {
        step(ui.ctx(), 1.0 / 30.0);
    }
}

/// Toggle the clock with `key` when no text field has the keyboard.
pub fn shortcut(ctx: &egui::Context, key: egui::Key) {
    if ctx.egui_wants_keyboard_input() {
        return;
    }
    if ctx.input(|i| !i.modifiers.command && !i.modifiers.alt && i.key_pressed(key)) {
        toggle(ctx);
    }
}
