//! "Scripts" sections of the Level Editor Inspector (3D and 2D): which script code a level and the
//! selected node run, with buttons that open the Scripts section at that function / line.
//!
//! Data: `game_assets/maps/script_links.json`, written by `python tools/script_links.py`
//! (how each link is known is in that tool's docstring).

use std::path::Path;

use eframe::egui;
use serde_json::Value;

use crate::app::ViewerApp;
use crate::theme;

static LINKS: crate::data::reload_cell::ReloadCell<Value> = crate::data::reload_cell::ReloadCell::new();

fn links(root: &Path) -> Option<&'static Value> {
    let v = LINKS.get_or_init(|| {
        std::fs::read_to_string(root.join("game_assets/maps/script_links.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .unwrap_or(Value::Null)
    });
    (!v.is_null()).then_some(v)
}

fn missing(ui: &mut egui::Ui) {
    ui.label(theme::faint_label("Run dqxi editor-data to index which scripts the level runs."));
}

/// Readable name of an interaction type of `TrgRCommand(type)`.
fn rcommand_name(l: &Value, t: i64) -> String {
    let h = l["rcommand"][t.to_string()]["handler"].as_str().unwrap_or("");
    match h.strip_prefix("RCommand_") {
        Some(n) if !n.is_empty() => n.to_string(),
        _ => format!("type {t}"),
    }
}

fn open_button(app: &mut ViewerApp, ui: &mut egui::Ui, area: &str, line: usize, symbol: &str, hover: &str) {
    if crate::ui::widgets::btn_small(ui, "Open").on_hover_text(hover.to_string()).clicked() {
        app.open_script_at(area, line, symbol);
    }
}

/// One line "area · function (line N)  [Open]".
fn link_row(app: &mut ViewerApp, ui: &mut egui::Ui, area: &str, function: &str, line: usize, note: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(theme::mono(format!("{area}.{function}")));
        ui.label(theme::faint_label(format!("line {line}{}", if note.is_empty() { String::new() } else { format!(" \u{b7} {note}") })));
        open_button(app, ui, area, line, function, &format!("Open script/{area} at {function}"));
    });
}

fn area_scripts(l: &Value, level: &str) -> Vec<String> {
    l["levels"][level]["scripts"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

/// Level-wide section: the level's script packs, their engine entry points, and every script line
/// that checks this level's map id.
pub fn level_section(app: &mut ViewerApp, ui: &mut egui::Ui, level: &str) {
    let root = app.dirs.root.clone();
    crate::ui::widgets::tool_section(ui, "level_scripts", "Level scripts", "story checks and area code for this map", false, false, false, |ui| {
        let Some(l) = links(&root) else { return missing(ui) };
        let lv = &l["levels"][level];
        let scripts = area_scripts(l, level);
        if scripts.is_empty() {
            ui.label(theme::faint_label("No area script found for this level."));
            return;
        }
        if let Some(id) = lv["map_id"].as_i64() {
            ui.label(theme::faint_label(format!("map id {id} (GetLevelMapID). The engine calls the entry points below in the area script.")));
        }
        for area in &scripts {
            let entries = &l["areas"][area]["entries"];
            let own = lv["mentions"].as_array().map(|a| a.iter().filter(|m| m["area"].as_str() == Some(area.as_str())).count()).unwrap_or(0);
            egui::CollapsingHeader::new(format!("script/{area}{}", if own > 0 { format!("  ({own} checks of this map id)") } else { String::new() }))
                .id_salt(("lvscript", area.as_str()))
                .default_open(scripts.len() <= 2 || Some(area) == scripts.first())
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if crate::ui::widgets::btn(ui, "Open script").on_hover_text(format!("Open script/{area} in the Scripts section")).clicked() {
                            app.open_scripts(area);
                        }
                    });
                    if let Some(obj) = entries.as_object() {
                        let mut list: Vec<(&String, &Value)> = obj.iter().collect();
                        list.sort_by_key(|(_, v)| v["line"].as_u64().unwrap_or(0));
                        for (name, e) in list {
                            let types: Vec<String> = e["types"].as_object().map(|t| t.keys().cloned().collect()).unwrap_or_default();
                            let note = if types.is_empty() { String::new() } else { format!("types {}", types.join(", ")) };
                            link_row(app, ui, area, name, e["line"].as_u64().unwrap_or(0) as usize, &note);
                        }
                    }
                    if let Some(ms) = lv["mentions"].as_array() {
                        let ms: Vec<&Value> = ms.iter().filter(|m| m["area"].as_str() == Some(area.as_str())).collect();
                        if !ms.is_empty() {
                            ui.label(egui::RichText::new("Checks of this map id").color(theme::INFO));
                            for m in ms {
                                let line = m["line"].as_u64().unwrap_or(0) as usize;
                                let func = m["function"].as_str().unwrap_or("");
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(theme::faint_label(format!("{func} line {line}:")));
                                    ui.label(theme::mono(m["text"].as_str().unwrap_or("")));
                                    if crate::ui::widgets::btn_small(ui, "Open").clicked() {
                                        app.open_script_at(area, line, "");
                                    }
                                });
                            }
                        }
                    }
                });
        }
        ui.label(theme::faint_label(
            "TrgEvent(type) is fired by event volumes whose level record is not decoded yet, so no node links to its branches.",
        ));
    });
}

/// Interaction (press A): `<area>.TrgRCommand(type)` first, else `common.TrgRCommand` -> handler.
/// `record` is the record offset as the scene files spell it; `view2d` picks the 2D table.
pub fn gimmick_section(app: &mut ViewerApp, ui: &mut egui::Ui, level: &str, record: &str, view2d: bool) {
    let root = app.dirs.root.clone();
    egui::CollapsingHeader::new(egui::RichText::new("Runs script").strong()).id_salt("node_scripts").default_open(true).show(ui, |ui| {
        let Some(l) = links(&root) else { return missing(ui) };
        let table = if view2d { "gimmicks2d" } else { "gimmicks3d" };
        let g = &l["levels"][level][table][record.to_lowercase()];
        let Some(t) = g["type"].as_i64() else {
            ui.label(theme::faint_label("The interaction type of this kind of record is not known."));
            return;
        };
        ui.label(egui::RichText::new(format!("Press A: TrgRCommand({t}) = {}", rcommand_name(l, t))).color(theme::TEXT).strong());
        ui.label(theme::faint_label(format!("type from: {}", g["basis"].as_str().unwrap_or(""))));
        for area in area_scripts(l, level) {
            let e = &l["areas"][&area]["entries"]["TrgRCommand"];
            if let Some(line) = e["types"][t.to_string()].as_u64() {
                link_row(app, ui, &area, "TrgRCommand", line as usize, &format!("checks type {t} first (special cases of this area)"));
            }
        }
        let c = &l["rcommand"][t.to_string()];
        if let Some(line) = c["line"].as_u64() {
            link_row(app, ui, "common", "TrgRCommand", line as usize, "default for every area");
            let h = c["handler"].as_str().unwrap_or("");
            if let (Some(area), Some(hl)) = (c["area"].as_str().filter(|a| !a.is_empty()), c["handler_line"].as_u64()) {
                link_row(app, ui, area, h, hl as usize, "the event it starts");
            }
        }
    });
}

/// Exit: `<area>.TrgMapJumpEvent(map_id, locator, ...)`, then `base.MapJumpEvent`.
pub fn exit_section(app: &mut ViewerApp, ui: &mut egui::Ui, level: &str, dest_map: i64) {
    let root = app.dirs.root.clone();
    egui::CollapsingHeader::new(egui::RichText::new("Runs script").strong()).id_salt("node_scripts").default_open(true).show(ui, |ui| {
        let Some(l) = links(&root) else { return missing(ui) };
        ui.label(egui::RichText::new(format!("Walk in: TrgMapJumpEvent({dest_map}, locator, ...)")).color(theme::TEXT).strong());
        let mut any = false;
        for area in area_scripts(l, level) {
            if let Some(line) = l["areas"][&area]["entries"]["TrgMapJumpEvent"]["line"].as_u64() {
                any = true;
                link_row(app, ui, &area, "TrgMapJumpEvent", line as usize, "may start an event or change the destination first");
            }
        }
        if !any {
            ui.label(theme::faint_label("The area script has no TrgMapJumpEvent; the jump goes straight to the destination."));
        }
        if let Some(line) = l["areas"]["base"]["functions"]["MapJumpEvent"].as_u64() {
            link_row(app, ui, "base", "MapJumpEvent", line as usize, "fade, door sound, LoadField");
        }
    });
}

/// Locator number of a 2D arrival record (`+0xC0`, byte +0x19), from the index.
pub fn locator_2d(app: &ViewerApp, level: &str, record: &str) -> Option<i64> {
    links(&app.dirs.root)?["levels"][level]["locators2d"][record.to_lowercase()].as_i64()
}

/// Arrival point (locator): which exits of other levels lead here.
pub fn arrival_section(app: &mut ViewerApp, ui: &mut egui::Ui, level: &str, locator: i64) {
    let root = app.dirs.root.clone();
    egui::CollapsingHeader::new(egui::RichText::new("Arrival point").strong()).id_salt("arrival_point").default_open(true).show(ui, |ui| {
        let Some(l) = links(&root) else { return missing(ui) };
        ui.label(egui::RichText::new(format!("Locator {locator}")).color(theme::TEXT).strong());
        ui.label(theme::faint_label(
            "Where the hero appears when an exit jumps here with this locator. It runs no script itself \
             (the low byte of the id equals the exits' locator: 622 of 643 exits with locator \u{2265} 4 match; docs/reference/LEVEL_FORMAT.md).",
        ));
        let from: Vec<(String, String)> = l["levels"][level]["arrivals"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|e| e["locator"].as_i64() == Some(locator & 0xFF))
                    .map(|e| (e["from"].as_str().unwrap_or("").to_string(), e["record"].as_str().unwrap_or("").to_string()))
                    .collect()
            })
            .unwrap_or_default();
        if from.is_empty() {
            ui.label(theme::faint_label("No exported 3D exit arrives here (a script may jump here, or the start of a new game)."));
        }
        for (lv, rec) in from.iter().take(24) {
            ui.horizontal(|ui| {
                ui.label(theme::faint_label("from"));
                ui.label(theme::mono(format!("{lv}  exit {rec}")));
                if crate::ui::widgets::btn_small(ui, "Open level").clicked() {
                    app.panels.editor.request(&app.dirs.root, lv);
                }
            });
        }
        if from.len() > 24 {
            ui.label(theme::faint_label(format!("\u{2026} and {} more", from.len() - 24)));
        }
    });
}
