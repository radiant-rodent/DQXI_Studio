//! Native Windows file and folder dialogs, run off the UI thread.
//!
//! [`path_field`] is the one helper panels use for any "choose a file" input: a text box (still
//! editable, and drop targets keep working) plus a "Browse…" button that opens the system dialog.
//! The dialog runs on its own thread, so the window never freezes;
//! the chosen path lands in the field on the next frame.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use eframe::egui;

/// What the dialog chooses.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// one existing file; `filter` is a Windows filter such as `"Pictures (*.png)|*.png"`
    File(&'static str),
    /// a folder
    Folder,
}

/// Dialog results waiting to be taken, by field key.
static CHOSEN: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
/// Fields whose dialog is open right now.
static OPEN: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Shows the dialog and waits for the answer.
fn ask(title: &str, pick: Pick) -> Option<String> {
    let mut d = rfd::FileDialog::new().set_title(title);
    let chosen = match pick {
        Pick::Folder => d.pick_folder(),
        Pick::File(filter) => {
            // "name (*.a;*.b)|*.a;*.b|name|*.c": names and patterns in turn
            let parts: Vec<&str> = filter.split('|').collect();
            for p in parts.chunks_exact(2).filter(|p| p[1] != "*.*") {
                let ext: Vec<&str> = p[1].split(';').map(|x| x.trim_start_matches("*.")).collect();
                d = d.add_filter(p[0].split(" (").next().unwrap_or(p[0]), &ext);
            }
            d.add_filter("All files", &["*"]).pick_file()
        }
    };
    chosen.map(|p| p.to_string_lossy().into_owned())
}

/// Opens the dialog for `key` (ignored while one is already open for it).
pub fn open(ctx: &egui::Context, key: &str, title: &str, pick: Pick) {
    {
        let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
        if !open.get_or_insert_with(HashSet::new).insert(key.to_string()) {
            return;
        }
    }
    let key = key.to_string();
    let title = title.to_string();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        if let Some(chosen) = ask(&title, pick) {
            CHOSEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key.clone(), chosen);
        }
        if let Some(open) = OPEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            open.remove(&key);
        }
        ctx.request_repaint();
    });
}

/// The path chosen for `key` since the last call, if any.
pub fn take(key: &str) -> Option<String> {
    CHOSEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.remove(key))
}

/// Whether the dialog for `key` is still open.
pub fn is_open(key: &str) -> bool {
    OPEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|o| o.contains(key))
}

/// A path box with a "Browse…" button. `width` is the text box width (`f32::INFINITY` fills the
/// row, leaving room for the button). Returns true when the value changed this frame.
pub fn path_field(ui: &mut egui::Ui, key: &str, value: &mut String, hint: &str, title: &str, pick: Pick, width: f32) -> bool {
    let mut changed = false;
    if let Some(chosen) = take(key) {
        *value = chosen;
        changed = true;
    }
    ui.horizontal(|ui| {
        let button_w = 76.0;
        let w = if width.is_finite() { width } else { (ui.available_width() - button_w - ui.spacing().item_spacing.x).max(80.0) };
        let r = ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(w));
        changed |= r.changed();
        if !value.is_empty() {
            r.on_hover_text(value.as_str());
        }
        let busy = is_open(key);
        let label = if busy { "Choosing\u{2026}" } else { "Browse\u{2026}" };
        let tip = match pick {
            Pick::File(_) => "Choose the file in a window",
            Pick::Folder => "Choose the folder in a window",
        };
        if ui.add_enabled(!busy, egui::Button::new(label)).on_hover_text(tip).clicked() {
            open(ui.ctx(), key, title, pick);
        }
    });
    changed
}

/// Filters used by more than one panel.
pub const PICTURES: &str = "Pictures (*.png;*.jpg;*.jpeg;*.bmp)|*.png;*.jpg;*.jpeg;*.bmp";
pub const PNG: &str = "PNG pictures (*.png)|*.png";
pub const WAV: &str = "WAV sound (*.wav)|*.wav";
pub const OBJ: &str = "OBJ models (*.obj)|*.obj";
pub const GLTF: &str = "glTF models (*.glb;*.gltf)|*.glb;*.gltf";
pub const BCH: &str = "3DS models (*.bch)|*.bch";
