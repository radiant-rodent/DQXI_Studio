//! Service menus a talk line opens (npc_ie line byte +0x08, exported as `m` by tools/npc_talk.py):
//! 7 shop, 8 church, 9 inn, 10 bank, 13 casino prize counter (read from which characters carry
//! the marker; not decompiled).
//!
//! The church is shown whole: the menu (`ui/common_*/church_text`) and every step of its submenus
//! (`church_msg`, 67 rows x 8 columns; a column is one priest personality, e.g. 5 = the Tockle church
//! of Tickington). Which column a given priest uses is not decoded yet, so the view has a picker.
//! Row word +0x20: low byte 1 = the step asks Yes / No, byte 2 = 1 = narrator line (no speaker).

use std::collections::HashMap;
use std::path::Path;

use eframe::egui;
use serde_json::Value;

use crate::app::ViewerApp;
use crate::theme;

pub fn marker_name(m: u64) -> Option<(&'static str, &'static str)> {
    // (what it opens, shared text bank)
    Some(match m {
        7 => ("the shop menu", "shop_msg"),
        8 => ("the church menu", "church_msg"),
        9 => ("the inn menu", "inn_msg"),
        10 => ("the bank menu", "bank_msg"),
        13 => ("the casino prize counter", "casino_prize_msg"),
        _ => return None,
    })
}

#[derive(Clone, Default)]
pub struct ChurchRow {
    /// string offset per priest column
    pub cols: [Option<u64>; 8],
    pub question: bool,
    pub narration: bool,
}

#[derive(Default)]
pub struct Church {
    pub rows: Vec<ChurchRow>,
    /// string offset -> (entry id in the bank, tagged text)
    pub text: HashMap<u64, (usize, String)>,
    pub menu: Vec<String>,
}

fn layer(mode2d: bool) -> &'static str {
    if mode2d { "common_2d" } else { "common_3d" }
}

pub fn church_bank(mode2d: bool) -> String {
    format!("ui/{}/church_msg", layer(mode2d))
}

fn read(root: &Path, rel: &str) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(root.join(rel)).ok()?).ok()
}

fn load_church(root: &Path, mode2d: bool) -> Church {
    let l = layer(mode2d);
    let mut out = Church::default();
    if let Some(rows) = read(root, &format!("game_assets/tables/packs/ui/{l}/church_msg.json")).and_then(|v| v["root"].as_array().cloned()) {
        for r in rows {
            let mut row = ChurchRow::default();
            for c in 0..8 {
                row.cols[c] = r[format!("+0x{:02X}", c * 4)]["$offset"].as_str().and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok());
            }
            let flags = r["+0x20"]["u32"].as_u64().unwrap_or(0);
            row.question = flags & 0xFF == 1;
            row.narration = (flags >> 16) & 0xFF == 1;
            out.rows.push(row);
        }
    }
    if let Some(entries) = read(root, &format!("game_assets/text/banks/ui/{l}/church_msg.json")).and_then(|v| v["entries"].as_array().cloned()) {
        for e in entries {
            if let (Some(o), Some(id)) = (e["offset"].as_u64(), e["id"].as_u64()) {
                out.text.insert(o, (id as usize, e["text"].as_str().unwrap_or("").to_string()));
            }
        }
    }
    if let Some(rows) = read(root, &format!("game_assets/tables/packs/ui/{l}/church_text.json")).and_then(|v| v["root"].as_array().cloned()) {
        out.menu = rows.iter().map(|r| r["+0x00"]["$string"].as_str().unwrap_or("").to_string()).collect();
    }
    out
}

static CHURCH: crate::data::reload_cell::ReloadCell<[Church; 2]> = crate::data::reload_cell::ReloadCell::new();

pub fn church(root: &Path, mode2d: bool) -> &'static Church {
    &CHURCH.get_or_init(|| [load_church(root, false), load_church(root, true)])[mode2d as usize]
}

/// The submenus and their `church_msg` rows, grouped by what the lines say (the game's own flow is native code).
/// (title, menu option index in church_text if it has one, rows)
const STEPS: &[(&str, Option<usize>, &[usize])] = &[
    ("Greeting", None, &[0, 45]),
    ("Confession (save)", Some(0), &[2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]),
    ("Divination (EXP to next level)", Some(1), &[16, 17, 18]),
    ("Resurrection", Some(2), &[19, 20, 38, 31, 39, 21, 22]),
    ("Purification (poison)", Some(3), &[23, 24, 38, 31, 39, 25, 26]),
    ("Benediction (curse)", Some(4), &[27, 28, 38, 31, 39, 29, 30]),
    ("Rectification (skill reset)", Some(5), &[34, 35, 36, 32, 33, 37, 38, 31, 39]),
    ("Enable 3D / Switch to 2D", Some(6), &[40, 41, 42, 43]),
    ("Save Code", Some(8), &[46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60]),
    ("Draconian Quest (lift restrictions)", Some(11), &[61, 62, 63, 64, 65, 66]),
    ("After the menu / party wipe", None, &[1, 44]),
];

/// First line of each priest column, to tell the columns apart.
fn column_label(ch: &Church, c: usize) -> String {
    let t = ch.rows.first().and_then(|r| r.cols[c]).and_then(|o| ch.text.get(&o)).map(|(_, t)| t.clone()).unwrap_or_default();
    let t = t.replace("{CR}", "").replace('\n', " ");
    let t = t.trim_start_matches("*: ").to_string();
    let short: String = t.chars().take(46).collect();
    format!("{c}: {short}{}", if t.chars().count() > 46 { "\u{2026}" } else { "" })
}

/// The whole church: menu, submenus, the selected step in the game's talk window.
pub fn church_section(app: &mut ViewerApp, ui: &mut egui::Ui, salt: (i32, i64), mode2d: bool) {
    let root = app.dirs.root.clone();
    let ch = church(&root, mode2d);
    if ch.rows.is_empty() {
        ui.label(theme::faint_label("church_msg is not exported (dqxi text export and the table export)."));
        return;
    }
    let id = ui.make_persistent_id(("church", salt));
    let (mut col, mut group, mut step, mut page): (usize, usize, usize, usize) = ui.data(|d| d.get_temp(id).unwrap_or((0, 0, 0, 0)));
    egui::CollapsingHeader::new(egui::RichText::new("Church menu").color(theme::INFO).strong()).id_salt(("church_hdr", salt)).default_open(true).show(ui, |ui| {
        ui.label(theme::faint_label(format!(
            "Shared text ({}): every church uses it. Which of the 8 priest styles this priest uses is not decoded yet; pick one.",
            church_bank(mode2d)
        )));
        egui::ComboBox::from_id_salt(("church_col", salt)).width(ui.available_width().min(380.0)).selected_text(column_label(ch, col)).show_ui(ui, |ui| {
            for c in 0..8 {
                if ui.selectable_label(col == c, column_label(ch, c)).clicked() {
                    col = c;
                    page = 0;
                }
            }
        });
        // the menu window: its options, each opens its submenu below
        ui.label(egui::RichText::new("Menu").color(theme::ACCENT).size(11.5));
        ui.horizontal_wrapped(|ui| {
            for (gi, (title, opt, _)) in STEPS.iter().enumerate() {
                let label = opt.and_then(|o| ch.menu.get(o)).cloned().unwrap_or_else(|| title.to_string());
                if ui.selectable_label(group == gi, label).on_hover_text(*title).clicked() {
                    group = gi;
                    step = 0;
                    page = 0;
                }
            }
        });
        let (title, _, rows) = STEPS[group.min(STEPS.len() - 1)];
        ui.label(egui::RichText::new(title).color(theme::TEXT).strong());
        // the steps of this submenu
        let mut shown_rows: Vec<(usize, u64)> = Vec::new();
        for &r in rows {
            if let Some(o) = ch.rows.get(r).and_then(|row| row.cols[col])
                && !shown_rows.iter().any(|(_, x)| *x == o) {
                    shown_rows.push((r, o));
                }
        }
        if shown_rows.is_empty() {
            ui.label(theme::faint_label("This priest style has no lines for this submenu."));
        }
        step = step.min(shown_rows.len().saturating_sub(1));
        for (si, (r, o)) in shown_rows.iter().enumerate() {
            let row = &ch.rows[*r];
            let text = ch.text.get(o).map(|(_, t)| t.clone()).unwrap_or_default();
            let one: String = text.replace("{CR}", "").replace('\n', " ").chars().take(70).collect();
            let tag = if row.question { "  [Yes / No]" } else if row.narration { "  [narration]" } else { "" };
            if ui.selectable_label(step == si, egui::RichText::new(format!("row {r}: {one}{tag}")).size(11.5)).clicked() {
                step = si;
                page = 0;
            }
        }
        if let Some((r, o)) = shown_rows.get(step).copied() {
            let row = ch.rows[r].clone();
            let (entry, text) = ch.text.get(&o).cloned().unwrap_or((0, String::new()));
            let width = ui.available_width();
            let shown = crate::ui::talk_preview::show(app, ui, mode2d, "", &text, page, width, row.question);
            if shown.pages > 1 {
                ui.horizontal(|ui| {
                    if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowLeft, page > 0, "Previous box").clicked() {
                        page -= 1;
                    }
                    ui.label(theme::faint_label(format!("box {} of {}", page + 1, shown.pages)));
                    if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowRight, page + 1 < shown.pages, "Next box").clicked() {
                        page += 1;
                    }
                });
            }
            for note in &shown.notes {
                ui.label(egui::RichText::new(note).color(theme::WARN).size(11.0));
            }
            ui.horizontal(|ui| {
                ui.label(theme::faint_label(format!("church_msg row {r}, column {col}, entry #{entry}")));
                if crate::ui::widgets::btn_small(ui, "Edit in Dialogues").on_hover_text("Open this line of the shared church bank in the Dialogues section").clicked() {
                    match app.panels.dialogues.focus_entry(&church_bank(mode2d), o) {
                        Ok(true) => app.section = crate::app::Section::Dialogues,
                        Ok(false) => app.status = "church bank not found; run dqxi text export".into(),
                        Err(other) => app.status = format!("{other} has unsaved edits: save them first"),
                    }
                }
            });
        }
    });
    ui.data_mut(|d| d.insert_temp(id, (col, group, step, page)));
}

/// Whether a line of a bank ends in a Yes / No question, where the bank says so.
pub fn church_question(root: &Path, bank_key: &str, offset: u64) -> bool {
    if !bank_key.ends_with("/church_msg") {
        return false;
    }
    let ch = church(root, bank_key.contains("common_2d"));
    ch.rows.iter().any(|r| r.question && r.cols.contains(&Some(offset)))
}

/// Banks the game shows in its talk window (the rest are menu labels, item names, battle text ...).
pub fn talk_window_bank(key: &str, category: &str) -> bool {
    let talk = matches!(
        category,
        "NPC dialogue" | "Script messages" | "Party chat" | "Church messages" | "Shop messages" | "Inn messages" | "Bank messages"
            | "Jewel shop messages" | "Casino messages" | "Save point messages" | "Serena hints" | "Item failure messages"
    );
    let label_bank = key.ends_with("_text") && !key.ends_with("cs_text");
    talk && !label_bank
}

/// Talk mode a bank belongs to: Some(true) 2D, Some(false) 3D, None both (npc_ie, scripts ...).
pub fn bank_mode(key: &str) -> Option<bool> {
    if key.contains("common_2d") || key.contains("_2d/") {
        Some(true)
    } else if key.contains("common_3d") || key.contains("_3d/") {
        Some(false)
    } else {
        None
    }
}

static NPC_QUESTIONS: crate::data::reload_cell::ReloadCell<std::collections::HashSet<(String, u64)>> = crate::data::reload_cell::ReloadCell::new();

/// Whether entry `entry_id` (at string `offset`) of `bank_key` is asked as a Yes / No question:
/// npc_ie lines with kind 3 (game_assets/maps/npc_talks.json) and church_msg rows flagged in the table.
pub fn is_question(root: &Path, bank_key: &str, offset: u64, entry_id: usize) -> bool {
    if church_question(root, bank_key, offset) {
        return true;
    }
    let set = NPC_QUESTIONS.get_or_init(|| {
        let mut out = std::collections::HashSet::new();
        let Some(v) = read(root, "game_assets/maps/npc_talks.json") else { return out };
        for r in v["regions"].as_object().into_iter().flat_map(|o| o.values()) {
            let bank = r["bank"].as_str().unwrap_or("").to_string();
            for c in r["characters"].as_object().into_iter().flat_map(|o| o.values()) {
                for t in c["talks"].as_array().into_iter().flatten() {
                    for var in t["variants"].as_array().into_iter().flatten() {
                        for l in var.as_array().into_iter().flatten() {
                            if let (Some(3), Some(e)) = (l["k"].as_u64(), l["e"].as_u64()) {
                                out.insert((bank.clone(), e));
                            }
                        }
                    }
                }
            }
        }
        out
    });
    set.contains(&(bank_key.to_string(), entry_id as u64))
}
