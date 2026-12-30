//! Restructuring an NPC's dialogue in the Level Editor: add, remove and reorder conversations, blocks and lines,
//! and turn a line into a Yes / No question with its two answer blocks.
//!
//! The game's files are only edited line by line elsewhere; here the character's whole talk tree becomes a model
//! (`python -m tools.npc_ie_edit dump`), is edited freely and written back by `tools/npc_talk.py set-structure`,
//! which rewrites that one character's tree at the end of the region's `npc_ie` bank (nothing else moves) and stages
//! the pack. The models of a region live in `build/npc_structure/param_region_rNNN_npc_ie.json`.

use dqxi_formats::paths::Shown;
use eframe::egui;
use serde_json::{json, Value};

use crate::app::ViewerApp;
use crate::theme;
use crate::ui::panels::editor::{chapter_name, chapter_stages, stage_label};

const YES: &str = "\u{3010}\u{306f}\u{3044}\u{306e}\u{5834}\u{5408}\u{3011}"; // 【はいの場合】
const NO: &str = "\u{3010}\u{3044}\u{3044}\u{3048}\u{306e}\u{5834}\u{5408}\u{3011}"; // 【いいえの場合】

#[derive(Clone, Default)]
pub struct Custom {
    pub model: Value,
    /// what is staged in the mod (None: never saved)
    pub saved: Option<Value>,
}

fn structure_file(root: &std::path::Path, region1: i32) -> std::path::PathBuf {
    root.join("build").join("npc_structure").join(format!("param_region_r{region1:03}_npc_ie.json"))
}

/// Loads the region's saved custom structures once.
pub fn ensure_loaded(app: &mut ViewerApp, region1: i32) {
    if !app.panels.editor.talk_custom_loaded.insert(region1) {
        return;
    }
    let Some(doc) = std::fs::read(structure_file(&app.dirs.root, region1)).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { return };
    for (char, model) in doc.as_object().into_iter().flatten() {
        if let Ok(c) = char.parse::<i64>() {
            app.panels.editor.talk_custom.insert((region1, c), Custom { model: model.clone(), saved: Some(model.clone()) });
        }
    }
}

pub(super) fn new_line(text: &str) -> Value {
    json!({"speaker": "", "text": text, "kind": 0, "b8": 0, "b9": 255, "b11": 0, "child_n": 0, "child": "", "tail": 0})
}

pub(super) fn new_talk() -> Value {
    json!({"group": 0, "min": 0, "time": 15, "first": 0, "redirect": 0x4000_FFFFu32,
           "variants": [{"label": null, "lines": [new_line("\u{300c}\u{2026}\u{2026}\u{3002}")]}]})
}

/// Reads the character's tree from the game file (`tools/npc_ie_edit.py dump`) and overlays the line texts that are
/// being edited in this session, so nothing typed so far is lost.
pub fn start(app: &mut ViewerApp, region1: i32, id: i64, character: &Value) -> Result<(), String> {
    // in-process port of `tools/npc_ie_edit.py dump` (dqxi_formats::text::dump_char)
    let bank = app.dirs.root.join("game_data").join("packs").join("param").join("region").join(format!("r{region1:03}")).join("npc_ie.bxon");
    let data = std::fs::read(&bank).map_err(|e| format!("{}: {e}", bank.shown()))?;
    let id_u = usize::try_from(id).map_err(|_| format!("character {id} is not in this bank"))?;
    let dumped = dqxi_formats::text::dump_char(&data, id_u)?;
    let mut model: Value = serde_json::to_value(&dumped).map_err(|e| format!("bad dump: {e}"))?;
    for (t, talk) in character["talks"].as_array().into_iter().flatten().enumerate() {
        for (v, variant) in talk["variants"].as_array().into_iter().flatten().enumerate() {
            for (k, line) in variant.as_array().into_iter().flatten().enumerate() {
                let slot = &mut model["talks"][t]["variants"][v]["lines"][k];
                if !slot.is_object() {
                    continue;
                }
                if let Some(text) = line["e"].as_u64().and_then(|e| app.panels.dialogues.line_text(e as usize)) {
                    slot["text"] = Value::String(text);
                }
                if let Some(name) = line["s"].as_u64().and_then(|s| app.panels.dialogues.line_text(s as usize)) {
                    slot["speaker"] = Value::String(name);
                }
            }
        }
    }
    app.panels.editor.talk_custom.insert((region1, id), Custom { model, saved: None });
    Ok(())
}

/// The rewritten characters of an area as they are in the mod.
pub(super) fn saved_models(app: &ViewerApp, region1: i32) -> serde_json::Map<String, Value> {
    app.panels.editor.talk_custom.iter().filter(|((r, _), _)| *r == region1).filter_map(|((_, c), t)| Some((c.to_string(), t.saved.clone()?))).collect()
}

/// Rewrites these characters of an area in the mod.
pub(super) fn write_models(root: &std::path::Path, region1: i32, models: serde_json::Map<String, Value>) -> Result<(), String> {
    let file = root.join("build").join(format!("npc_structure_edits_r{region1:03}.json"));
    let _ = std::fs::create_dir_all(root.join("build"));
    std::fs::write(&file, serde_json::to_vec(&Value::Object(models)).unwrap_or_default()).map_err(|e| format!("{}: {e}", file.shown()))?;
    let args = ["set-structure".into(), "--region".into(), region1.to_string(), "--json".into(), file.to_string_lossy().into_owned()];
    let out = dqxi_formats::tools::run(root, "tools.npc_talk", &args, None);
    if out.code == 0 { Ok(()) } else { Err(format!("The talk could not be written: {}", out.stderr.lines().last().unwrap_or("").trim())) }
}

/// Reads an area's rewritten characters again. What is not saved stays.
pub(super) fn forget(app: &mut ViewerApp, region1: i32) {
    let p = &mut app.panels.editor;
    let open: Vec<_> = p.talk_custom.iter().filter(|((r, _), t)| *r == region1 && t.saved.as_ref() != Some(&t.model)).map(|(k, t)| (*k, t.model.clone())).collect();
    p.talk_custom.retain(|(r, _), _| *r != region1);
    p.talk_custom_loaded.remove(&region1);
    ensure_loaded(app, region1);
    for (k, model) in open {
        app.panels.editor.talk_custom.entry(k).or_default().model = model;
    }
}

/// Writes the region's custom structures and rebuilds the bank into the mod.
fn save(app: &mut ViewerApp, region1: i32) {
    let doc: serde_json::Map<String, Value> = app
        .panels
        .editor
        .talk_custom
        .iter()
        .filter(|((r, _), _)| *r == region1)
        .map(|((_, c), custom)| (c.to_string(), custom.model.clone()))
        .collect();
    let file = app.dirs.root.join("build").join(format!("npc_structure_edits_r{region1:03}.json"));
    let _ = std::fs::create_dir_all(app.dirs.root.join("build"));
    if let Err(e) = std::fs::write(&file, serde_json::to_vec(&Value::Object(doc)).unwrap_or_default()) {
        app.status = format!("structure not saved: {e}");
        return;
    }
    // tools/npc_talk.py set-structure, in-process (dqxi_formats::npc_talk)
    let out = dqxi_formats::tools::run(
        &app.dirs.root,
        "tools.npc_talk",
        &["set-structure".into(), "--region".into(), region1.to_string(), "--json".into(), file.to_string_lossy().into_owned()],
        None,
    );
    app.status = match out.code {
        0 => {
            for ((r, _), custom) in app.panels.editor.talk_custom.iter_mut() {
                if *r == region1 {
                    custom.saved = Some(custom.model.clone());
                }
            }
            "Dialogue structure written to the mod (param/region pack)".to_string()
        }
        _ => format!("structure not saved: {}", out.stderr.lines().last().unwrap_or("").trim()),
    };
}

fn lines_mut(model: &mut Value, t: usize, v: usize) -> Option<&mut Vec<Value>> {
    model["talks"][t]["variants"][v]["lines"].as_array_mut()
}

/// Keeps "what follows" sensible after lines were added or removed: every line but the last leads to the next one,
/// the last one ends the block unless it asks a question.
fn fix_kinds(lines: &mut [Value]) {
    let n = lines.len();
    for (i, line) in lines.iter_mut().enumerate() {
        let kind = line["kind"].as_u64().unwrap_or(0);
        if i + 1 < n && kind == 0 {
            line["kind"] = json!(1);
        } else if i + 1 == n && kind == 1 {
            line["kind"] = json!(0);
        }
    }
}

/// The custom-structure editor of one character (shown instead of the game's conversation list).
pub fn section(app: &mut ViewerApp, ui: &mut egui::Ui, talks: &Value, region: i32, id: i64) {
    let key = (region + 1, id);
    let Some(custom) = app.panels.editor.talk_custom.get(&key).cloned() else { return };
    let mut model = custom.model.clone();
    let mode2d = app.panels.editor.view2d.on;
    let mut drop_custom = false;
    let mut do_save = false;

    egui::Frame::new().fill(theme::BG_RAISED).corner_radius(4.0).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(egui::RichText::new("Custom structure").color(theme::ACCENT).strong());
        ui.label(theme::faint_label("This character's conversations are rewritten as a whole: add, remove and reorder conversations, blocks and lines. The game plays the LAST conversation whose condition matches."));
        ui.horizontal_wrapped(|ui| {
            let dirty = custom.saved.as_ref() != Some(&model);
            if ui.add_enabled(dirty, egui::Button::new("Save structure to mod")).on_hover_text("Rewrites this region's npc_ie bank with the custom characters and stages the pack").clicked() {
                do_save = true;
            }
            if crate::ui::widgets::btn(ui, "Back to the game's structure").on_hover_text("Drop the custom structure of this character (the mod keeps the old file until you save)").clicked() {
                drop_custom = true;
            }
            if dirty {
                ui.label(egui::RichText::new("\u{25cf} unsaved").color(theme::ACCENT).size(11.0));
            }
        });
        ui.label(theme::faint_label("Written by tools/npc_ie_edit.py. Emulator-proven: a new conversation with a Yes / No question and its answer block plays in the game (tools/emu/add_probe.py)."));
    });

    let talk_count = model["talks"].as_array().map(|a| a.len()).unwrap_or(0);
    // operations collected while drawing, applied afterwards
    enum Op {
        DupTalk(usize),
        DelTalk(usize),
        MoveTalk(usize, bool),
        AddBlock(usize),
        AddYesNo(usize),
        DelBlock(usize, usize),
        AddLine(usize, usize),
        DelLine(usize, usize, usize),
        MoveLine(usize, usize, usize, bool),
    }
    let mut ops: Vec<Op> = Vec::new();
    for t in 0..talk_count {
        let (group, min, time) = (model["talks"][t]["group"].as_u64().unwrap_or(0), model["talks"][t]["min"].as_u64().unwrap_or(0), model["talks"][t]["time"].as_u64().unwrap_or(15));
        let when = if group == 0 && min == 0 { "always".to_string() } else { format!("\u{201c}{}\u{201d}, {}", chapter_name(talks, group), stage_label(min)) };
        egui::CollapsingHeader::new(egui::RichText::new(format!("Conversation {t}  \u{b7}  {when}")).color(theme::TEXT_DIM)).id_salt(("ctalk", id, t)).default_open(talk_count <= 2).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::faint_label("Plays once the chapter"));
                let chapters = talks["scenarios"].as_array().map(|a| a.len()).unwrap_or(0);
                let mut g = group;
                egui::ComboBox::from_id_salt(("ctalk_chapter", id, t)).selected_text(chapter_name(talks, g)).width(200.0).show_ui(ui, |ui| {
                    for c in 0..chapters as u64 {
                        ui.selectable_value(&mut g, c, format!("{c}  {}  {}", chapter_name(talks, c), talks["scenarios"][c as usize]["title"].as_str().unwrap_or("")));
                    }
                });
                ui.label(theme::faint_label("has reached"));
                let mut m = min;
                egui::ComboBox::from_id_salt(("ctalk_stage", id, t)).selected_text(stage_label(m)).width(140.0).show_ui(ui, |ui| {
                    for (stage, text) in chapter_stages(talks, g) {
                        let short: String = text.chars().take(34).collect();
                        ui.selectable_value(&mut m, stage, format!("{}  {short}", stage_label(stage))).on_hover_text(text);
                    }
                });
                ui.add(egui::DragValue::new(&mut m).range(0..=255)).on_hover_text("stage number");
                let mut tm = time;
                for (bit, name) in [(1u64, "morning"), (2, "day"), (4, "evening"), (8, "night")] {
                    let mut on = tm & bit != 0;
                    if ui.checkbox(&mut on, name).changed() {
                        tm = if on { tm | bit } else { tm & !bit };
                    }
                }
                model["talks"][t]["group"] = json!(g);
                model["talks"][t]["min"] = json!(m);
                model["talks"][t]["time"] = json!(tm);
            });
            ui.horizontal_wrapped(|ui| {
                if crate::ui::widgets::btn_small(ui, "Duplicate conversation").clicked() {
                    ops.push(Op::DupTalk(t));
                }
                if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowUp, t > 0, "Earlier (lower priority)").clicked() {
                    ops.push(Op::MoveTalk(t, true));
                }
                if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowDown, t + 1 < talk_count, "Later (wins over the ones before it)").clicked() {
                    ops.push(Op::MoveTalk(t, false));
                }
                if crate::ui::widgets::btn_danger_small(ui, "Delete conversation").clicked() {
                    ops.push(Op::DelTalk(t));
                }
            });
            let block_count = model["talks"][t]["variants"].as_array().map(|a| a.len()).unwrap_or(0);
            for v in 0..block_count {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let mut label = model["talks"][t]["variants"][v]["label"].as_str().unwrap_or("").to_string();
                    ui.label(egui::RichText::new(if label.is_empty() { "Block (plain)" } else { "Block" }).color(theme::ACCENT).size(11.5));
                    let hint = "name, e.g. \u{3010}\u{306f}\u{3044}\u{306e}\u{5834}\u{5408}\u{3011}; empty = plain";
                    if ui.add(egui::TextEdit::singleline(&mut label).id_salt(("clabel", id, t, v)).desired_width(170.0).hint_text(hint)).changed() {
                        model["talks"][t]["variants"][v]["label"] = if label.is_empty() { Value::Null } else { Value::String(label.clone()) };
                    }
                    ui.label(theme::faint_label(if label == YES {
                        "plays after Yes"
                    } else if label == NO {
                        "plays after No"
                    } else if label.is_empty() {
                        "plain blocks play in turn when you talk again"
                    } else {
                        "a script picks it by this name (IEChangeBlock)"
                    }));
                    if crate::ui::widgets::btn_danger_small(ui, "Delete block").clicked() {
                        ops.push(Op::DelBlock(t, v));
                    }
                });
                let line_count = model["talks"][t]["variants"][v]["lines"].as_array().map(|a| a.len()).unwrap_or(0);
                for k in 0..line_count {
                    let page_id = ui.make_persistent_id(("cline_page", id, t, v, k));
                    let mut page: usize = ui.data(|d| d.get_temp(page_id).unwrap_or(0));
                    egui::Frame::new().fill(theme::BG_INPUT).corner_radius(4.0).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let line = model["talks"][t]["variants"][v]["lines"][k].clone();
                        if let Some((what, _)) = line["b8"].as_u64().and_then(super::service_talk::marker_name) {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(egui::RichText::new(format!("Opens {what}")).color(theme::INFO).strong());
                                if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowUp, k > 0, "Move up").clicked() {
                                    ops.push(Op::MoveLine(t, v, k, true));
                                }
                                if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowDown, k + 1 < line_count, "Move down").clicked() {
                                    ops.push(Op::MoveLine(t, v, k, false));
                                }
                                if crate::ui::widgets::btn_danger_small(ui, "Delete").clicked() {
                                    ops.push(Op::DelLine(t, v, k));
                                }
                            });
                            return;
                        }
                        let mut speaker = line["speaker"].as_str().unwrap_or("").to_string();
                        let mut text = line["text"].as_str().unwrap_or("").to_string();
                        let mut kind = line["kind"].as_u64().unwrap_or(0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(theme::faint_label("speaker"));
                            // width follows the name (egui's own auto-grow overshoots while typing)
                            let font = egui::TextStyle::Body.resolve(ui.style());
                            let text_w = ui.painter().layout_no_wrap(speaker.clone(), font, theme::TEXT).size().x;
                            let w = (text_w + 20.0).clamp(80.0, 260.0);
                            ui.add(egui::TextEdit::singleline(&mut speaker).id_salt(("cspeaker", id, t, v, k)).desired_width(w).clip_text(true).hint_text("none"));
                            ui.label(theme::faint_label("then"));
                            let name = |k: u64| match k {
                                0 => "the block ends".to_string(),
                                1 => "the next line".to_string(),
                                3 => "asks Yes / No".to_string(),
                                other => format!("marker {other} (not decoded)"),
                            };
                            egui::ComboBox::from_id_salt(("ckind", id, t, v, k)).selected_text(name(kind)).width(120.0).show_ui(ui, |ui| {
                                for option in [0u64, 1, 3] {
                                    ui.selectable_value(&mut kind, option, name(option));
                                }
                            });
                            if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowUp, k > 0, "Move up").clicked() {
                                ops.push(Op::MoveLine(t, v, k, true));
                            }
                            if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowDown, k + 1 < line_count, "Move down").clicked() {
                                ops.push(Op::MoveLine(t, v, k, false));
                            }
                            if crate::ui::widgets::btn_danger_small(ui, "Delete line").clicked() {
                                ops.push(Op::DelLine(t, v, k));
                            }
                        });
                        let width = ui.available_width();
                        let shown = crate::ui::talk_preview::show(app, ui, mode2d, &speaker, &text, page, width, kind == 3);
                        if shown.pages > 1 {
                            ui.horizontal(|ui| {
                                if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowLeft, page > 0, "Previous box").clicked() {
                                    page -= 1;
                                }
                                ui.label(theme::faint_label(format!("box {} of {}", page.min(shown.pages - 1) + 1, shown.pages)));
                                if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowRight, page + 1 < shown.pages, "Next box").clicked() {
                                    page += 1;
                                }
                            });
                        }
                        for note in &shown.notes {
                            ui.label(egui::RichText::new(note).color(theme::WARN).size(11.0));
                        }
                        ui.add(egui::TextEdit::multiline(&mut text).id_salt(("ctext", id, t, v, k)).desired_rows(2).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace));
                        if let Err(e) = crate::data::dialogues::pieces(&text) {
                            ui.label(egui::RichText::new(e).color(theme::ERR).size(11.0));
                        }
                        let slot = &mut model["talks"][t]["variants"][v]["lines"][k];
                        slot["speaker"] = Value::String(speaker);
                        slot["text"] = Value::String(text);
                        slot["kind"] = json!(kind);
                    });
                    ui.data_mut(|d| d.insert_temp(page_id, page));
                    ui.add_space(3.0);
                }
                if crate::ui::widgets::btn_small(ui, "+ Line").clicked() {
                    ops.push(Op::AddLine(t, v));
                }
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if crate::ui::widgets::btn(ui, "+ Block").on_hover_text("Another plain block (played in turn), or name it for a script").clicked() {
                    ops.push(Op::AddBlock(t));
                }
                if crate::ui::widgets::btn(ui, "+ Yes / No question").on_hover_text("Makes the last line of the first block ask Yes / No and adds the two answer blocks").clicked() {
                    ops.push(Op::AddYesNo(t));
                }
            });
        });
    }
    if crate::ui::widgets::btn(ui, "+ Conversation").on_hover_text("A new conversation at the end: it wins over the earlier ones when its condition matches").clicked() {
        if let Some(list) = model["talks"].as_array_mut() {
            list.push(new_talk());
        } else {
            model["talks"] = json!([new_talk()]);
        }
    }

    for op in ops {
        match op {
            Op::DupTalk(t) => {
                if let Some(list) = model["talks"].as_array_mut() {
                    let copy = list[t].clone();
                    list.insert(t + 1, copy);
                }
            }
            Op::DelTalk(t) => {
                if let Some(list) = model["talks"].as_array_mut() {
                    list.remove(t);
                }
            }
            Op::MoveTalk(t, up) => {
                if let Some(list) = model["talks"].as_array_mut() {
                    list.swap(t, if up { t - 1 } else { t + 1 });
                }
            }
            Op::AddBlock(t) => {
                if let Some(list) = model["talks"][t]["variants"].as_array_mut() {
                    list.push(json!({"label": null, "lines": [new_line("\u{300c}\u{2026}\u{2026}\u{3002}")]}));
                }
            }
            Op::AddYesNo(t) => {
                if let Some(list) = model["talks"][t]["variants"].as_array_mut() {
                    if list.is_empty() {
                        list.push(json!({"label": null, "lines": [new_line("\u{300c}\u{2026}\u{2026}\u{ff1f}")]}));
                    }
                    if let Some(last) = list[0]["lines"].as_array_mut().and_then(|l| l.last_mut()) {
                        last["kind"] = json!(3);
                    }
                    for label in [YES, NO] {
                        if !list.iter().any(|b| b["label"].as_str() == Some(label)) {
                            list.push(json!({"label": label, "lines": [new_line("\u{300c}\u{2026}\u{2026}\u{3002}")]}));
                        }
                    }
                }
            }
            Op::DelBlock(t, v) => {
                if let Some(list) = model["talks"][t]["variants"].as_array_mut() {
                    list.remove(v);
                }
            }
            Op::AddLine(t, v) => {
                if let Some(lines) = lines_mut(&mut model, t, v) {
                    lines.push(new_line("\u{300c}\u{2026}\u{2026}\u{3002}"));
                    fix_kinds(lines);
                }
            }
            Op::DelLine(t, v, k) => {
                if let Some(lines) = lines_mut(&mut model, t, v) {
                    lines.remove(k);
                    fix_kinds(lines);
                }
            }
            Op::MoveLine(t, v, k, up) => {
                if let Some(lines) = lines_mut(&mut model, t, v) {
                    let other = if up { k - 1 } else { k + 1 };
                    // the "what follows" markers stay with their position, the content moves
                    let (ka, kb) = (lines[k]["kind"].clone(), lines[other]["kind"].clone());
                    lines.swap(k, other);
                    lines[k]["kind"] = ka;
                    lines[other]["kind"] = kb;
                }
            }
        }
    }

    if drop_custom {
        app.panels.editor.talk_custom.remove(&key);
        // the saved file loses the character too
        if custom.saved.is_some() {
            save(app, region + 1);
        }
        return;
    }
    if let Some(entry) = app.panels.editor.talk_custom.get_mut(&key) {
        entry.model = model;
    }
    if do_save {
        save(app, region + 1);
    }
}

// ------------------------------------------------------------------------------------------------- answers
/// The event whose Yes / No steps are being edited (`tools/event_actions.py`).
#[derive(Clone, Default)]
pub struct EventEdit {
    pub area: String,
    pub event: String,
    /// `show` result: asks, has_no, yes[], no[], edited
    pub data: Value,
    /// the step being composed: kind, first number, second number
    pub new: (usize, i64, i64),
    pub message: String,
}

/// Steps that can be added to a branch: (label, hint for the two numbers, code).
const STEP_KINDS: [(&str, &str, &str); 6] = [
    ("Set game flag", "flag, value", "SetGlobalGameFlag({a}, {b});"),
    ("Set chapter stage", "chapter number, stage", "SetScenarioFlag({a}, {b});"),
    ("Set quest stage", "quest, stage", "SetQuestFlag({a}, {b});"),
    ("Show level group", "group", "SetLevelGroupEnable({a}, true);"),
    ("Hide level group", "group", "SetLevelGroupEnable({a}, false);"),
    ("Give item", "item id, count", "AutoAddItemInParty({a}, {b});"),
];

fn run_tool(app: &ViewerApp, args: &[&str]) -> Result<Value, String> {
    let o = dqxi_formats::tools::run_args(&app.dirs.root, "event_actions", args);
    if o.code != 0 {
        return Err(o.stderr.lines().last().unwrap_or("failed").trim().to_string());
    }
    serde_json::from_str(&o.stdout).map_err(|e| format!("bad answer from the tool: {e}"))
}

fn apply_ops(app: &mut ViewerApp, ops: Value, stage: bool) {
    let Some(edit) = app.panels.editor.event_edit.clone() else { return };
    let file = app.dirs.root.join("build").join("event_ops.json");
    let _ = std::fs::create_dir_all(app.dirs.root.join("build"));
    let _ = std::fs::write(&file, serde_json::to_vec(&ops).unwrap_or_default());
    let path = file.to_string_lossy().into_owned();
    let mut args = vec!["edit", "--area", edit.area.as_str(), "--event", edit.event.as_str(), "--json", path.as_str()];
    if stage {
        args.push("--stage");
    }
    let result = run_tool(app, &args);
    if let Some(e) = app.panels.editor.event_edit.as_mut() {
        match result {
            Ok(data) => {
                e.data = data;
                e.message = if stage { "Script written to the mod (script pack).".into() } else { "Compiled: the change builds. Not in the mod until you save.".into() };
            }
            Err(err) => e.message = err,
        }
    }
}

/// Editable event flow (conditions + say-block targets) and Yes / No answer steps.
/// `named_blocks` maps each named dialogue block of this character: `(label, preview, lines, conv_idx)`.
pub fn event_editor(
    app: &mut ViewerApp,
    ui: &mut egui::Ui,
    area: &str,
    event: &str,
    region: i32,
    actor_id: i64,
    named_blocks: &[(String, String, Vec<(usize, Option<usize>, u64)>, usize)],
) -> bool {
    let Some(edit) = app.panels.editor.event_edit.clone().filter(|e| e.area == area && e.event == event) else { return false };
    let mut ops: Vec<Value> = Vec::new();
    let mut stage = false;
    let mut close = false;
    let mut reset = false;
    let mut new = edit.new;
    let mut focus_block: Option<(String, Vec<(usize, Option<usize>, u64)>)> = None;

    let flow = edit.data["flow"].as_array().cloned().unwrap_or_default();
    if !flow.is_empty() {
        ui.label(egui::RichText::new("Conditions & Dialogue Blocks").color(theme::INFO).strong().size(11.5));
        for item in &flow {
            let kind = item["kind"].as_str().unwrap_or("");
            let line = item["line"].as_u64().unwrap_or(0) as usize;
            match kind {
                "cond" => {
                    let is_else = item["is_else"].as_bool().unwrap_or(false);
                    let cur_expr = item["expr"].as_str().unwrap_or("");
                    let buf_id = ui.make_persistent_id(("ev_cond_buf", area, event, line));
                    let orig_id = ui.make_persistent_id(("ev_cond_orig", area, event, line));
                    let prev_orig: String = ui.data(|d| d.get_temp(orig_id).unwrap_or_default());
                    let mut buf: String = if prev_orig != cur_expr {
                        cur_expr.to_string()
                    } else {
                        ui.data(|d| d.get_temp(buf_id).unwrap_or_else(|| cur_expr.to_string()))
                    };
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(if is_else { "else if (" } else { "if (" }).color(theme::INFO).monospace().size(11.5));
                        let resp = ui.add(egui::TextEdit::singleline(&mut buf).desired_width((ui.available_width() - 75.0).max(110.0)).font(egui::TextStyle::Monospace));
                        ui.label(egui::RichText::new(")").color(theme::INFO).monospace().size(11.5));
                        let dirty = buf.trim() != cur_expr;
                        if ui.add_enabled(dirty, egui::Button::new("Apply").small()).clicked()
                            || (dirty && resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                        {
                            ops.push(json!({"op": "set_cond", "line": line, "expr": buf.trim()}));
                        }
                    });
                    ui.data_mut(|d| {
                        d.insert_temp(orig_id, cur_expr.to_string());
                        d.insert_temp(buf_id, buf);
                    });
                }
                "else" => {
                    ui.label(egui::RichText::new("else").color(theme::INFO).monospace().size(11.5));
                }
                "block" => {
                    let cur_label = item["label"].as_str().unwrap_or("");
                    let found = named_blocks.iter().find(|(lbl, _, _, _)| lbl == cur_label);
                    let display = found
                        .map(|(_, prev, _, _)| if prev.is_empty() { cur_label.to_string() } else { format!("\"{prev}\"") })
                        .unwrap_or_else(|| cur_label.to_string());
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(10.0);
                        ui.label(theme::faint_label("say:"));
                        if !named_blocks.is_empty() {
                            egui::ComboBox::from_id_salt(("ev_blk", area, event, line))
                                .selected_text(display.clone())
                                .width((ui.available_width() - 88.0).clamp(120.0, 260.0))
                                .show_ui(ui, |ui| {
                                    for (lbl, prev, _, ci) in named_blocks {
                                        let text = if prev.is_empty() {
                                            format!("Conv {ci} \u{b7} {lbl}")
                                        } else {
                                            format!("\"{prev}\"  (Conv {ci})")
                                        };
                                        if ui.selectable_label(lbl == cur_label, text).on_hover_text(lbl).clicked() && lbl != cur_label {
                                            ops.push(json!({"op": "set_block", "line": line, "label": lbl}));
                                        }
                                    }
                                });
                        } else {
                            ui.label(egui::RichText::new(display).size(11.5).color(theme::TEXT)).on_hover_text(cur_label);
                        }
                        if let Some((lbl, _, lines, ci)) = found
                            && crate::ui::widgets::btn_small(ui, "Edit text").on_hover_text(format!("Open block {lbl} in the Dialogue window")).clicked() {
                                focus_block = Some((format!("Conversation {ci} \u{b7} {lbl}"), lines.clone()));
                            }
                    });
                }
                _ => {}
            }
        }
        ui.separator();
    } else if edit.data["asks"].as_bool() != Some(true) {
        ui.label(theme::faint_label("This event has no Yes / No branch or say blocks; edit it in the script editor."));
    }
    for (branch, title) in [("yes", "If Yes"), ("no", "If No")] {
        if edit.data["asks"].as_bool() != Some(true) {
            break;
        }
        if branch == "no" && edit.data["has_no"].as_bool() != Some(true) {
            ui.label(theme::faint_label("If No: the event has no separate branch for it."));
            continue;
        }
        ui.label(egui::RichText::new(title).color(theme::INFO).strong().size(11.5));
        for (i, step) in edit.data[branch].as_array().into_iter().flatten().enumerate() {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("  \u{2022} {}", step["plain"].as_str().unwrap_or(""))).size(11.5).color(theme::TEXT_DIM))
                    .on_hover_text(step["text"].as_str().unwrap_or(""));
                if step["editable"].as_bool() == Some(true) && crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Remove this step").clicked() {
                    ops.push(json!({"branch": branch, "op": "remove", "index": i}));
                }
            });
        }
    }
    if edit.data["asks"].as_bool() == Some(true) {
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt(("step_kind", event)).selected_text(STEP_KINDS[new.0.min(5)].0).show_ui(ui, |ui| {
                for (i, (label, _, _)) in STEP_KINDS.iter().enumerate() {
                    ui.selectable_value(&mut new.0, i, *label);
                }
            });
            let (_, hint, code) = STEP_KINDS[new.0.min(5)];
            ui.add(egui::DragValue::new(&mut new.1).range(0..=65535)).on_hover_text(hint);
            if code.contains("{b}") {
                ui.add(egui::DragValue::new(&mut new.2).range(0..=65535)).on_hover_text(hint);
            }
            let line = code.replace("{a}", &new.1.to_string()).replace("{b}", &new.2.to_string());
            if new.0 == 5 {
                ui.label(theme::faint_label(crate::ui::panels::editor::item_name(new.1 as u32)));
            }
            if crate::ui::widgets::btn(ui, "+ to Yes").on_hover_text(line.clone()).clicked() {
                ops.push(json!({"branch": "yes", "op": "add", "code": line}));
            }
            if edit.data["has_no"].as_bool() == Some(true) && crate::ui::widgets::btn(ui, "+ to No").on_hover_text(line.clone()).clicked() {
                ops.push(json!({"branch": "no", "op": "add", "code": line}));
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        let edited = edit.data["edited"].as_bool() == Some(true);
        if ui.add_enabled(edited, egui::Button::new("Save script to mod")).on_hover_text("Packs the edited area script into the mod").clicked() {
            stage = true;
        }
        if ui.add_enabled(edited, egui::Button::new("Discard script edits")).on_hover_text("Back to the game's script for this whole area").clicked() {
            reset = true;
        }
        if crate::ui::widgets::btn(ui, "Done").clicked() {
            close = true;
        }
    });
    if !edit.message.is_empty() {
        ui.label(egui::RichText::new(&edit.message).size(11.0).color(theme::TEXT_FAINT));
    }
    ui.label(theme::faint_label("Every change is compiled at once; one that does not build is refused. The Scripts editor keeps its own copy of an area's script: use one of the two for an area. Not yet tested in the emulator."));
    if let Some(e) = app.panels.editor.event_edit.as_mut() {
        e.new = new;
    }
    if !ops.is_empty() {
        apply_ops(app, Value::Array(ops), false);
    } else if stage {
        apply_ops(app, json!([]), true);
    } else if reset {
        let result = run_tool(app, &["reset", "--area", area]).and_then(|_| run_tool(app, &["show", "--area", area, "--event", event]));
        if let Some(e) = app.panels.editor.event_edit.as_mut() {
            match result {
                Ok(data) => {
                    e.data = data;
                    e.message = "Script edits of this area dropped.".into();
                }
                Err(err) => e.message = err,
            }
        }
    }
    if let Some((title, lines)) = focus_block {
        app.panels.editor.talk_focus = Some(crate::ui::panels::editor::TalkFocus {
            actor: (region, actor_id),
            title,
            lines,
            index: 0,
            page: 0,
        });
        app.panels.editor.talk_overlay = true;
    }
    if close {
        app.panels.editor.event_edit = None;
    }
    true
}

/// Starts editing the answers of an event.
pub fn open_event(app: &mut ViewerApp, area: &str, event: &str) {
    match run_tool(app, &["show", "--area", area, "--event", event]) {
        Ok(data) => app.panels.editor.event_edit = Some(EventEdit { area: area.to_string(), event: event.to_string(), data, new: (0, 0, 1), message: String::new() }),
        Err(e) => app.status = format!("could not read the event: {e}"),
    }
}
