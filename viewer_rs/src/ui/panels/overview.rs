//! Overview dashboard.

use dqxi_formats::paths::Shown;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::app::{Section, ViewerApp};
use crate::theme;
use crate::utils::human_count;

#[derive(Default)]
pub struct OverviewPanel {
    edited_cache: Vec<(String, u64)>,
    edited_at: Option<Instant>,
    state_rows_cache: Option<Vec<(&'static str, String)>>,
}

impl OverviewPanel {
    pub fn reset(&mut self) {
        self.edited_at = None;
        self.state_rows_cache = None;
    }

    fn edited(&mut self, root: &std::path::Path) -> &[(String, u64)] {
        let stale = self
            .edited_at
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(2));
        if stale {
            self.edited_cache = edited_levels(root);
            self.edited_at = Some(Instant::now());
        }
        &self.edited_cache
    }
}

/// What a modder can change, in their words: (section, title, one sentence).
const TASKS: &[(Section, &str, &str)] = &[
    (Section::Editor, "Places", "Move things around, add chests, people and exits, change a level's music and battles."),
    (Section::Items, "Items & equipment", "Names, descriptions, prices and icons."),
    (Section::Monsters, "Monsters", "Stats, rewards, item drops and how they fight."),
    (Section::Shops, "Shops", "What every shop sells, the prices and what the shopkeeper says."),
    (Section::Skills, "Skills & spells", "The skill panels, what each tile teaches and the level for every spell."),
    (Section::Quests, "Quests", "What the player has to do, the reward and who gives the quest."),
    (Section::Recipes, "Recipes", "What can be forged, from what, and in which recipe book it is."),
    (Section::Dialogues, "Dialogue", "What characters say, shown in the game's own talk window."),
    (Section::Audio, "Music & sound", "Listen to every track and swap one for your own."),
    (Section::Models, "Models & pictures", "Look at 3D models and textures and edit them in your own programs."),
    (Section::Search, "Find anything", "Search names, dialogue and files across the whole game."),
    (Section::Playtest, "Play your mod", "Build your changes and start them in the emulator."),
];

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    egui::ScrollArea::vertical().id_salt("home_scroll").auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(6.0);
        ui.add_space(8.0);
        ui.label(egui::RichText::new("What would you like to change?").size(22.0).strong().color(theme::TEXT));
        ui.add_space(2.0);
        ui.label(theme::dim_label(
            "Pick a part of the game. Your edits stay drafts until you save them, and Play tries them in the emulator.",
        ));
        ui.add_space(16.0);
        task_cards(app, ui);
        ui.add_space(22.0);
        your_work(app, ui);
        ui.add_space(20.0);
        egui::CollapsingHeader::new(theme::dim_label("Advanced: project files and command-line recipes"))
            .id_salt("home_advanced")
            .default_open(false)
            .show(ui, |ui| advanced(app, ui));
    });
}

/// Home content is capped so cards and text stay readable on very wide screens.
const HOME_MAX_W: f32 = 1640.0;

fn grid_cols(avail: f32, min_w: f32, gap: f32, max_cols: f32) -> (usize, f32) {
    let avail = avail.min(HOME_MAX_W);
    let cols = ((avail + gap) / (min_w + gap)).floor().clamp(1.0, max_cols);
    (cols as usize, (avail - gap * (cols - 1.0)) / cols)
}

fn task_cards(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let gap = 12.0;
    // one to four columns, whatever fits; the cards share the whole row
    let (cols, w) = grid_cols(ui.available_width(), 260.0, gap, 4.0);
    let mut go: Option<Section> = None;
    for row in TASKS.chunks(cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (section, title, text) in row {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 104.0), egui::Sense::click());
                let main = *section == Section::Playtest;
                let hovered = resp.hovered();
                let p = ui.painter_at(rect);
                p.rect_filled(rect, 10.0, if hovered { theme::BG_HOVER } else { theme::BG_RAISED });
                let edge = if main { theme::ACCENT_DIM } else if hovered { theme::BORDER_LIGHT } else { theme::BORDER };
                p.rect_stroke(rect, 10.0, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
                // icon on its own tile, like an app launcher
                let tile = egui::Rect::from_min_size(rect.left_top() + egui::vec2(16.0, 18.0), egui::vec2(40.0, 40.0));
                let tile_fill = if main { theme::ACCENT.gamma_multiply(0.18) } else { theme::BG_SOFT };
                p.rect_filled(tile, 9.0, tile_fill);
                let icon_col = if main || hovered { theme::ACCENT } else { theme::TEXT };
                section.paint_icon(&p, tile.center(), icon_col);
                let tx = tile.right() + 14.0;
                p.text(egui::pos2(tx, rect.top() + 18.0), egui::Align2::LEFT_TOP, *title, egui::FontId::proportional(16.0), theme::TEXT);
                let galley = p.layout(text.to_string(), egui::FontId::proportional(12.5), theme::TEXT_DIM, rect.right() - tx - 16.0);
                p.galley(egui::pos2(tx, rect.top() + 44.0), galley, theme::TEXT_DIM);
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    go = Some(*section);
                }
            }
        });
        ui.add_space(gap);
    }
    if let Some(section) = go {
        app.go(section);
    }
}

/// Levels with saved edits (editor_projects/<level>.json), newest first: (level, seconds since the last save).
fn edited_levels(root: &std::path::Path) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir(root.join("editor_projects")) else { return out };
    let now = std::time::SystemTime::now();
    for e in dir.flatten() {
        let path = e.path();
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
        if path.extension().is_none_or(|x| x != "json") || !root.join("game_assets/maps").join(stem).join("scene.json").is_file() {
            continue;
        }
        let age = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .map(|d| d.as_secs())
            .unwrap_or(u64::MAX);
        out.push((stem.to_string(), age));
    }
    out.sort_by_key(|(_, age)| *age);
    out
}

/// `what` and how long ago it was: "saved yesterday".
pub(crate) fn ago(what: &str, secs: u64) -> String {
    match secs {
        u64::MAX => String::new(),
        0..60 => format!("{what} just now"),
        60..3600 => format!("{what} {} min ago", secs / 60),
        3600..86_400 => format!("{what} {} h ago", secs / 3600),
        86_400..172_800 => format!("{what} yesterday"),
        _ => format!("{what} {} days ago", secs / 86_400),
    }
}

fn your_work(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let root = app.dirs.root.clone();
    crate::ui::panels::editor::load_labels(&root);
    crate::ui::panels::level_kind::ensure_loaded(&root);
    let unsaved = app.panels.editor.unsaved_levels();
    let edited: Vec<(String, u64)> = app.panels.overview.edited(&root).to_vec();
    ui.label(theme::heading("Pick up where you left off"));
    ui.add_space(4.0);
    if unsaved.is_empty() && edited.is_empty() {
        ui.label(theme::faint_label(
            "Levels you change show up here, so you can jump straight back in. Open one from Places or the Levels list on the left.",
        ));
        return;
    }
    let mut open: Option<String> = None;
    // recent levels as cards: place on top, room below, then the save state
    let mut items: Vec<(String, String, egui::Color32)> = Vec::new();
    for (id, n) in &unsaved {
        let note = match n {
            0 => "unsaved changes".to_string(),
            1 => "1 unsaved change".to_string(),
            n => format!("{n} unsaved changes"),
        };
        items.push((id.clone(), note, theme::WARN));
    }
    for (id, age) in edited.iter().filter(|(id, _)| !unsaved.iter().any(|(u, _)| u == id)).take(8) {
        items.push((id.clone(), ago("saved", *age), theme::TEXT_FAINT));
    }
    let gap = 12.0;
    let (cols, w) = grid_cols(ui.available_width(), 260.0, gap, 4.0);
    for row in items.chunks(cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (id, note, note_col) in row {
                let name = crate::ui::panels::level_kind::readable_level(id, false);
                let (place, room) = match name.split_once(" \u{b7} ") {
                    Some((a, b)) => (a.to_string(), b.to_string()),
                    None => (String::new(), name.clone()),
                };
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 72.0), egui::Sense::click());
                let hovered = resp.hovered();
                let p = ui.painter_at(rect);
                p.rect_filled(rect, 10.0, if hovered { theme::BG_HOVER } else { theme::BG_PANEL });
                let edge = if *note_col == theme::WARN { theme::WARN.gamma_multiply(0.55) } else if hovered { theme::BORDER_LIGHT } else { theme::BORDER };
                p.rect_stroke(rect, 10.0, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
                let x = rect.left() + 16.0;
                let clip = p.with_clip_rect(rect.shrink(8.0));
                clip.text(egui::pos2(x, rect.top() + 12.0), egui::Align2::LEFT_TOP, &place, egui::FontId::proportional(11.5), theme::TEXT_FAINT);
                clip.text(egui::pos2(x, rect.top() + 28.0), egui::Align2::LEFT_TOP, &room, egui::FontId::proportional(14.5), theme::TEXT);
                clip.text(egui::pos2(x, rect.top() + 50.0), egui::Align2::LEFT_TOP, note, egui::FontId::proportional(11.5), *note_col);
                if resp.on_hover_text(format!("Open in the level editor\n{id}")).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    open = Some(id.clone());
                }
            }
        });
        ui.add_space(gap);
    }
    if let Some(id) = open {
        app.open_target(&crate::ui::shell::Target::Level(id));
    }
}

fn advanced(app: &mut ViewerApp, ui: &mut egui::Ui) {
    if !app.booted() {
        ui.label(theme::dim_label("building indexes\u{2026}"));
        return;
    }
    // gather everything before drawing so no data borrow is held across closures
    let stats = app
        .data
        .as_mut()
        .map(|d| d.dialogues.stats())
        .unwrap_or_default();
    let cards: Vec<(&'static str, String, &'static str, Section)> = {
        let Some(data) = app.data.as_deref() else { return };
        vec![
            ("TEXTURES", human_count(data.textures.items.len()), "PNG + metadata", Section::Textures),
            ("MODELS", human_count(data.models.items.len()), "OBJ / glTF meshes", Section::Models),
            ("LAYOUTS", human_count(data.layouts.items.len()), "BFLYT / BFLAN JSON", Section::Layouts),
            ("SCRIPTS", human_count(data.scripts.items.len()), "Squirrel disassembly", Section::Scripts),
            ("TABLES", human_count(data.tables.items.len()), "BXON parameter JSON", Section::Tables),
        ]
    };

    let mut go: Option<Section> = None;
    ui.horizontal(|ui| {
        for (title, value, subtitle, section) in cards {
            let (rect, response) = ui.allocate_exact_size(egui::vec2(196.0, 78.0), egui::Sense::click());
            let painter = ui.painter_at(rect);
            let hovered = response.hovered();
            painter.rect_filled(rect, 4.0, if hovered { theme::BG_HOVER } else { theme::BG_RAISED });
            painter.text(
                rect.left_top() + egui::vec2(12.0, 10.0),
                egui::Align2::LEFT_TOP,
                title,
                egui::FontId::proportional(10.0),
                theme::TEXT_DIM,
            );
            painter.text(
                rect.left_top() + egui::vec2(12.0, 24.0),
                egui::Align2::LEFT_TOP,
                value,
                egui::FontId::proportional(24.0),
                theme::ACCENT,
            );
            painter.text(
                rect.left_top() + egui::vec2(12.0, 54.0),
                egui::Align2::LEFT_TOP,
                subtitle,
                egui::FontId::proportional(11.0),
                theme::TEXT_FAINT,
            );
            if response.clicked() {
                go = Some(section);
            }
        }
    });
    if let Some(section) = go {
        app.go(section);
    }

    ui.add_space(12.0);
    how_do_i(app, ui);

    ui.add_space(12.0);
    if app.panels.overview.state_rows_cache.is_none() {
        let mut rows: Vec<(&'static str, String)> = Vec::new();
        if let Some(meta) = crate::data::load_json(&app.dirs.original.join("metadata.json")) {
            for key in ["title_id", "product_code", "title", "region"] {
                if let Some(value) = meta.get(key) {
                    rows.push((key, value.to_string().trim_matches('"').to_string()));
                }
            }
        }
        rows.push((
            "baseline hashes",
            if app.dirs.original.join("hashes.sha256").exists() { "present".into() } else { "missing".into() },
        ));
        let build = app.dirs.build.join("code.bin");
        rows.push((
            "built code.bin",
            if build.exists() { crate::utils::human_size(crate::data::file_size(&build)) } else { "not built".into() },
        ));
        rows.push((
            "dialogue database",
            if app.dirs.dialogue_db.exists() { "found".into() } else { "missing".into() },
        ));
        rows.push(("project root", app.dirs.root.shown()));
        app.panels.overview.state_rows_cache = Some(rows);
    }
    let state_rows: Vec<(&str, String)> = app
        .panels
        .overview
        .state_rows_cache
        .as_deref()
        .unwrap_or(&[])
        .to_vec();
    let counts: Vec<(&'static str, String)> = {
        let Some(data) = app.data.as_deref() else { return };
        vec![
            ("texture packs", human_count(data.textures.packs().len())),
            ("textures", human_count(data.textures.items.len())),
            ("models", human_count(data.models.items.len())),
            ("layout files", human_count(data.layouts.items.len())),
            ("scripts", human_count(data.scripts.items.len())),
            ("tables", human_count(data.tables.items.len())),
            ("audio streams", human_count(data.audio.streams.len())),
            ("sound archives", human_count(data.audio.archives.len())),
            ("decompiled functions", human_count(data.code.functions.len())),
            ("dialogue entries", human_count(stats.sources)),
            ("PC text rows", human_count(stats.pc_rows)),
            ("map areas", human_count(data.areas.areas.len())),
        ]
    };
    ui.columns(2, |columns| {
        columns[0].label(theme::heading("Project state"));
        crate::ui::kv_rows(&mut columns[0], &state_rows);
        columns[1].label(theme::heading("Counts"));
        crate::ui::kv_rows(&mut columns[1], &counts);
    });
}

/// Common edits for someone new to the project: what to run, one click to copy
/// it. Each line matches a row of docs/reference/EDITING.md.
pub(crate) const HOW_DO_I: &[(&str, &str)] = &[
    ("Change an item's price", "dqxi table set syscmn/item.json \"Medicinal herb\" buy_price 5 --out build/item.bxon"),
    ("Export your mod (Luma / 3DS / CIA)", "run_export.bat  (or: dqxi export --target luma)"),
    ("Edit a model in Blender", "Models \u{2192} Export OBJ / Replace\u{2026} (in-app, no Python needed)"),
    ("Move an object in a level", "Level Editor \u{2192} drag it \u{2192} Save, then Play \u{2192} Export & Play"),
    ("Replace a model texture", "dqxi asset replace --family model-texture --asset MODEL --texture NAME --file new.png --stage"),
    ("Replace music", "dqxi bcstm-encode --template original.bcstm --wav new.wav --out patched.bcstm"),
    ("Check setup & ROM status", "dqxi setup check"),
];

fn how_do_i(app: &mut ViewerApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(theme::heading("How do I\u{2026}"));
        if crate::ui::widgets::btn(ui, "Open the editing guide").on_hover_text("docs/reference/EDITING.md").clicked() {
            crate::ui::widgets::open_in_browser(&crate::updates::doc_url("reference/EDITING.md"));
            app.status = "opened the editing guide in your browser".into();
        }
    });
    egui::Grid::new("how_do_i").num_columns(3).spacing([12.0, 4.0]).show(ui, |ui| {
        for (task, command) in HOW_DO_I {
            ui.label(*task);
            ui.label(theme::mono(*command));
            if crate::ui::widgets::btn_small(ui, "Copy").on_hover_text("copy to clipboard").clicked() {
                ui.ctx().copy_text(command.to_string());
                app.status = format!("copied: {command}");
            }
            ui.end_row();
        }
    });
}
