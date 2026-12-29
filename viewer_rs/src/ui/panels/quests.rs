//! Dedicated Quest Editor & Creator backed by `gamecmn/quest_param.json`,
//! `gamecmn/quest_ui_param.json`, and `param/region/rNNN/npc_list.json`.
//!
//! Lets the user edit quest identity, descriptions/objectives, rewards,
//! completion conditions, assigned quest givers (`npc_list +0x09`), and
//! inspect/edit the giver's 4-stage quest dialogue (`npc_ie`).

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::Receiver;

use eframe::egui;

use crate::data::table_save::{Rescue, TableSave};
use crate::app::ViewerApp;
use crate::ui::history::Order;
use crate::data::tables::{TableDoc, Value};
use crate::theme;
use crate::ui::panels::asset_chrome;

const LIST_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::left("quests_sidebar", "Quests", crate::ui::icons::Icon::Tree);

const QUEST_PARAM_REL: &str = "gamecmn/quest_param.json";
const QUEST_UI_REL: &str = "gamecmn/quest_ui_param.json";

/// The entry with a name but nothing behind it.
const LEFTOVER: usize = 59;

const ACT_LABELS: &[(u16, &str)] = &[
    (1, "Act 1"),
    (2, "Act 2"),
    (3, "Act 3"),
    (0, "Tickington / Pastwords"),
];

const COND_TYPES: &[(u8, &str, &str)] = &[
    (0, "Hand in Item(s)", "Player brings 1\u{2013}3 accepted normal/forged items to the quest giver."),
    (1, "Collect Key Item", "Player obtains a specific quest key item (from world, sparkle, or NPC) and returns."),
    (2, "Defeat Enemy / Quest Drop", "Player defeats target monster(s) (optionally dropping a quest item or using a Pep Power)."),
    (3, "Event Flag / Pep Power", "Completed when a global game flag is set by script or by using a Pep Power on target monster(s)."),
    (4, "Equip Outfit / Item", "Player equips a specific outfit or weapon and talks to the quest giver."),
    (6, "Reach Charm Stat", "Hero's Charm stat must reach the threshold value (e.g. 230)."),
    (8, "Minigame / Roulette Flag", "Completed when the minigame global flag is triggered (e.g. roulette jackpot)."),
    (255, "By a script", "The game does not check anything itself. A script in the level ends the quest."),
];

fn cond_short(t: u8) -> &'static str {
    match t {
        0 => "Item",
        1 => "Key Item",
        2 => "Enemy",
        3 => "Event",
        4 => "Equip",
        6 => "Stat",
        8 => "Minigame",
        _ => "Script",
    }
}

fn cond_color(t: u8) -> egui::Color32 {
    match t {
        0 => theme::OK,
        1 => theme::INFO,
        2 => theme::ERR,
        3 => theme::COL_KEYWORD,
        4 => theme::ACCENT,
        6 => theme::WARN,
        8 => theme::COL_DEF,
        _ => theme::TEXT_DIM,
    }
}

const QUEST_PURPLE: egui::Color32 = egui::Color32::from_rgb(0xb4, 0x7c, 0xf2);

fn pill(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.16))
        .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.45)))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).color(color).size(10.5).strong());
        });
}

fn card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    crate::ui::widgets::form_card(ui, title, body);
}

fn filter_chip(ui: &mut egui::Ui, selected: bool, label: &str) -> bool {
    let fill = if selected { theme::ACCENT.gamma_multiply(0.20) } else { theme::BG_RAISED };
    let stroke = if selected {
        egui::Stroke::new(1.0, theme::ACCENT)
    } else {
        egui::Stroke::new(1.0, theme::BORDER)
    };
    let text_col = if selected { theme::ACCENT } else { theme::TEXT_DIM };
    ui.add(
        egui::Button::new(egui::RichText::new(label).size(11.0).color(text_col))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(12.0),
    )
    .clicked()
}

fn cond_name(t: u8) -> &'static str {
    COND_TYPES
        .iter()
        .find(|(k, _, _)| *k == t)
        .map(|(_, n, _)| *n)
        .unwrap_or("Unknown")
}

fn cond_desc(t: u8) -> &'static str {
    COND_TYPES
        .iter()
        .find(|(k, _, _)| *k == t)
        .map(|(_, _, d)| *d)
        .unwrap_or("Custom condition type.")
}

#[derive(Clone)]
struct GiverRef {
    region: usize,      // 1-based (r001 -> 1)
    rc_id: usize,       // row in npc_list
    levels: Vec<String>,
}

#[derive(Clone)]
struct NpcInfo {
    region: usize,      // 1-based (r001 -> 1)
    rc_id: usize,
    model: String,
    speaker: String,
    sample_line: String,
    levels: Vec<String>,
    areas: Vec<String>,
    quest_id: u8,
    has_talks: bool,
}

impl NpcInfo {
    fn display_name(&self) -> String {
        if !self.speaker.is_empty() {
            self.speaker.clone()
        } else if !self.areas.is_empty() {
            format!("{} NPC #{}", self.areas[0], self.rc_id)
        } else {
            format!("NPC #{}", self.rc_id)
        }
    }

    fn primary_area(&self, region_names: &HashMap<usize, String>) -> String {
        if !self.areas.is_empty() {
            self.areas.iter().take(2).cloned().collect::<Vec<_>>().join(" / ")
        } else {
            region_names
                .get(&self.region)
                .cloned()
                .unwrap_or_else(|| format!("Region r{:03}", self.region))
        }
    }
}

fn clean_dialogue_snippet(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(96));
    let mut in_tag = false;
    let mut prev_space = false;
    for ch in raw.chars() {
        match ch {
            '{' => {
                in_tag = true;
                if !prev_space && !out.is_empty() {
                    out.push(' ');
                    prev_space = true;
                }
            }
            '}' => in_tag = false,
            _ if in_tag => {}
            '\n' | '\r' | '\t' | ' ' => {
                if !prev_space && !out.is_empty() {
                    out.push(' ');
                    prev_space = true;
                }
            }
            _ => {
                out.push(ch);
                prev_space = false;
            }
        }
    }
    let trimmed = out.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() > 80 {
        format!("{}\u{2026}", chars[..80].iter().collect::<String>().trim_end())
    } else {
        trimmed.to_string()
    }
}

#[derive(Default)]
struct TextDrafts {
    row: Option<usize>,
    name: String,
    summary: String,
    rumor: String,
    objective: String,
    turn_in: String,
    completed: String,
    banner: String,
    reward_name: String,
}

/// The tables the page edits.
#[derive(Clone, Copy, PartialEq)]
enum Table {
    Param,
    Ui,
    /// who gives which quest, per region
    Npcs(usize),
}

pub struct QuestsPanel {
    order: Order<Table>,
    pub(super) param_doc: Option<TableDoc>,
    pub(super) ui_doc: Option<TableDoc>,
    loaded: bool,
    selected: usize,
    search: String,
    act_filter: Option<u16>,
    show_unused_only: bool,
    drafts: TextDrafts,

    // Cached lookups
    item_names: Vec<(u16, String)>,
    monster_names: Vec<(u16, String)>,
    // region (1-based) -> TableDoc for npc_list (loaded lazily when assigning/editing)
    npc_docs: HashMap<usize, TableDoc>,
    // quest_id -> list of assigned givers across all regions
    givers_by_quest: HashMap<u8, Vec<GiverRef>>,
    givers_loaded: bool,
    // Cached npc_talks.json for inline 4-stage quest dialogue preview & editing
    npc_talks: serde_json::Value,
    // Active dialogue stage tab (0=Offer, 1=In Progress, 2=Turn-in, 3=Completed)
    dialogue_stage: usize,
    // Rich NPC catalog for the visual Quest Giver Picker
    all_npcs: Vec<NpcInfo>,
    npc_lookup: HashMap<(usize, usize), NpcInfo>,
    region_names: HashMap<usize, String>,
    all_areas: Vec<String>,
    // Visual Quest Giver Picker modal state
    picker_open: bool,
    picker_area: Option<String>,
    picker_search: String,
    picker_placed_only: bool,

    item_filter: String,
    enemy_filter: String,

    // New quest dialog
    new_open: bool,
    new_name: String,

    // Save status
    save_job: Option<Receiver<Result<String, String>>>,
    status: String,
    status_bad: bool,
}

impl Default for QuestsPanel {
    fn default() -> Self {
        Self {
            order: Order::default(),
            param_doc: None,
            ui_doc: None,
            loaded: false,
            selected: 0,
            search: String::new(),
            act_filter: None,
            show_unused_only: false,
            drafts: TextDrafts::default(),
            item_names: Vec::new(),
            monster_names: Vec::new(),
            npc_docs: HashMap::new(),
            givers_by_quest: HashMap::new(),
            givers_loaded: false,
            npc_talks: serde_json::Value::Null,
            dialogue_stage: 0,
            all_npcs: Vec::new(),
            npc_lookup: HashMap::new(),
            region_names: HashMap::new(),
            all_areas: Vec::new(),
            picker_open: false,
            picker_area: None,
            picker_search: String::new(),
            picker_placed_only: true,
            item_filter: String::new(),
            enemy_filter: String::new(),
            new_open: false,
            new_name: String::new(),
            save_job: None,
            status: String::new(),
            status_bad: false,
        }
    }
}

impl QuestsPanel {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn has_unsaved(&self) -> bool {
        self.param_doc.as_ref().is_some_and(|d| d.unsaved())
            || self.ui_doc.as_ref().is_some_and(|d| d.unsaved())
            || self.npc_docs.values().any(|d| d.unsaved())
    }

    pub(crate) fn rescue(&self) -> Vec<Rescue> {
        self.docs().filter_map(|d| d.rescue()).collect()
    }

    pub(crate) fn put_back(&mut self, dirs: &crate::utils::Dirs, t: &Rescue) -> Result<(), String> {
        self.ensure_loaded(dirs);
        if let Some(d) = self.param_doc.iter_mut().chain(&mut self.ui_doc).find(|d| d.rel == t.rel) {
            return d.put_back(t);
        }
        let region = t.rel.strip_prefix("param/region/r").and_then(|r| r.get(..3)?.parse().ok()).ok_or("an unknown table")?;
        let mut doc = TableDoc::open(dirs, &t.rel).ok_or("the table does not open")?;
        doc.put_back(t)?;
        self.npc_docs.insert(region, doc);
        self.scan_givers(dirs);
        Ok(())
    }

    fn docs(&self) -> impl Iterator<Item = &TableDoc> {
        self.param_doc.iter().chain(&self.ui_doc).chain(self.npc_docs.values())
    }

    pub fn can_undo(&self) -> bool {
        self.docs().any(|d| d.can_undo())
    }

    pub fn can_redo(&self) -> bool {
        self.docs().any(|d| d.can_redo())
    }

    /// Notes in which table the edits since the last call were made.
    fn sync_order(&mut self) {
        let steps = |table: Table, d: &TableDoc| (table, d.edit_count(), d.can_redo());
        let mut now: Vec<_> = self.param_doc.iter().map(|d| steps(Table::Param, d)).chain(self.ui_doc.iter().map(|d| steps(Table::Ui, d))).collect();
        now.extend(self.npc_docs.iter().map(|(region, d)| steps(Table::Npcs(*region), d)));
        self.order.sync(&now);
    }

    /// Takes back the last edit, whichever table it was in (`back`), or makes it again.
    fn step(&mut self, dirs: &crate::utils::Dirs, back: bool) {
        self.sync_order();
        let Some(table) = self.order.step(back) else { return };
        let doc = match table {
            Table::Param => self.param_doc.as_mut(),
            Table::Ui => self.ui_doc.as_mut(),
            Table::Npcs(region) => self.npc_docs.get_mut(&region),
        };
        if let Some(d) = doc {
            if back { d.undo() } else { d.redo() };
        }
        self.drafts.row = None;
        if matches!(table, Table::Npcs(_)) {
            self.scan_givers(dirs);
        }
    }

    pub fn modified_cells(&self) -> usize {
        self.param_doc.as_ref().map_or(0, |d| d.edit_count())
            + self.ui_doc.as_ref().map_or(0, |d| d.edit_count())
            + self.npc_docs.values().map(|d| d.edit_count()).sum::<usize>()
    }

    pub(crate) fn ensure_loaded(&mut self, dirs: &crate::utils::Dirs) {
        if !self.loaded {
            self.loaded = true;
            self.param_doc = TableDoc::open(dirs, QUEST_PARAM_REL);
            self.ui_doc = TableDoc::open(dirs, QUEST_UI_REL);
            self.load_lookups(dirs);
        }
        if !self.givers_loaded {
            self.givers_loaded = true;
            self.scan_givers(dirs);
        }
    }

    pub(crate) fn npc_docs_has_changes(&self) -> bool {
        self.npc_docs.values().any(|d| d.has_changes())
    }

    pub(crate) fn npc_quest_id(&self, reg: usize, rc_id: usize) -> u8 {
        if let Some(doc) = self.npc_docs.get(&reg)
            && let Some(bytes) = doc.row_bytes(rc_id)
                && bytes.len() > 0x09 {
                    return bytes[0x09];
                }
        self.npc_lookup.get(&(reg, rc_id)).map(|n| n.quest_id).unwrap_or(255)
    }

    pub(crate) fn quest_choices(&self) -> Vec<(u8, String)> {
        let Some(doc) = self.param_doc.as_ref() else { return Vec::new() };
        let mut out = Vec::new();
        for r in 0..doc.row_count().min(90) {
            let name = self.param_str(r, "name");
            let ct = self.param_int(r, "condition_type") as u8;
            if !name.trim().is_empty() && ct != 255 {
                out.push((r as u8, name));
            }
        }
        out
    }

    pub(crate) fn select_quest(&mut self, id: usize) {
        self.selected = id;
        self.drafts.row = None;
    }

    pub(crate) fn quest_status(&self) -> (&str, bool) {
        (&self.status, self.status_bad)
    }

    fn load_lookups(&mut self, dirs: &crate::utils::Dirs) {
        // Items from syscmn/item.json
        if let Some(item_doc) = TableDoc::open(dirs, "syscmn/item.json")
            && let Some(nf) = item_doc.field("name").cloned() {
                let mut list = Vec::with_capacity(item_doc.row_count());
                for r in 0..item_doc.row_count() {
                    let name = item_doc.text_value(r, &nf);
                    if !name.is_empty() {
                        list.push((r as u16, name));
                    }
                }
                self.item_names = list;
            }
        // Monsters from gamecmn/enemy_base.json
        if let Some(mon_doc) = TableDoc::open(dirs, "gamecmn/enemy_base.json") {
            let nf = mon_doc.field("name").cloned();
            let mut list = Vec::with_capacity(mon_doc.row_count());
            for r in 0..mon_doc.row_count() {
                let name = nf
                    .as_ref()
                    .map(|f| mon_doc.text_value(r, f))
                    .unwrap_or_else(|| mon_doc.label(r));
                if !name.is_empty() {
                    list.push((r as u16, name));
                }
            }
            self.monster_names = list;
        }
    }

    fn scan_givers(&mut self, dirs: &crate::utils::Dirs) {
        self.givers_by_quest.clear();
        self.all_npcs.clear();
        self.npc_lookup.clear();
        self.region_names.clear();
        self.all_areas.clear();

        // Area prefix ("b011") -> human name ("Cobblestone")
        let area_names: HashMap<String, String> = std::fs::read_to_string(dirs.root.join("game_assets/maps/area_names.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<HashMap<String, String>>(&t).ok())
            .unwrap_or_default();
        // npc_usage.json: top-level keys are 0-based region IDs ("0" = r001) -> rc_id -> [levels]
        let usage: serde_json::Value = std::fs::read_to_string(dirs.root.join("game_assets/maps/npc_usage.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(serde_json::Value::Null);
        let talks: serde_json::Value = std::fs::read_to_string(dirs.root.join("game_assets/maps/npc_talks.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(serde_json::Value::Null);
        self.npc_talks = talks.clone();
        let entity_models: serde_json::Value = std::fs::read_to_string(dirs.root.join("game_assets/maps/entity_models.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(serde_json::Value::Null);

        let mut unique_areas: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

        for reg in 1..=35usize {
            let rel = format!("param/region/r{reg:03}/npc_list.json");
            let doc_ref: Option<&TableDoc> = self.npc_docs.get(&reg);
            let temp_doc = if doc_ref.is_none() {
                TableDoc::open(dirs, &rel)
            } else {
                None
            };
            let Some(doc) = doc_ref.or(temp_doc.as_ref()) else { continue };
            let reg_key = reg.to_string();
            let tbl_key = (reg - 1).to_string();

            // Load region npc_ie text bank once to extract speaker names & dialogue snippets
            let bank_path = dirs
                .root
                .join(format!("game_assets/text/banks/param/region/r{reg:03}/npc_ie.json"));
            let bank_entries: HashMap<usize, (String, String)> = std::fs::read_to_string(&bank_path)
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .and_then(|v| v["entries"].as_array().cloned())
                .map(|arr| {
                    arr.into_iter()
                        .filter_map(|e| {
                            let id = e["id"].as_u64()? as usize;
                            let spk = e["speaker"].as_str().unwrap_or("").to_string();
                            let txt = e["text"].as_str().unwrap_or("").to_string();
                            Some((id, (spk, txt)))
                        })
                        .collect()
                })
                .unwrap_or_default();

            let mut area_counts: HashMap<String, usize> = HashMap::new();

            for rc in 0..doc.row_count() {
                let Some(bytes) = doc.row_bytes(rc) else { continue };
                if bytes.len() <= 0x09 {
                    continue;
                }
                let qid = bytes[0x09];
                let levels: Vec<String> = usage[&tbl_key][rc.to_string()]
                    .as_array()
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
                    .unwrap_or_default();
                let mut areas: Vec<String> = Vec::new();
                for lvl in &levels {
                    let prefix = lvl.split('_').next().unwrap_or(lvl);
                    if let Some(name) = area_names.get(prefix) {
                        *area_counts.entry(name.clone()).or_insert(0) += 1;
                        unique_areas.insert(name.clone());
                        if !areas.contains(name) {
                            areas.push(name.clone());
                        }
                    }
                }
                if qid < 90 {
                    self.givers_by_quest.entry(qid).or_default().push(GiverRef {
                        region: reg,
                        rc_id: rc,
                        levels: levels.clone(),
                    });
                }
                let model = entity_models["npc_tables"][&tbl_key][rc]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                let talks_arr = talks["regions"][&reg_key]["characters"][rc.to_string()]["talks"].as_array();
                let has_talks = talks_arr.is_some_and(|a| !a.is_empty());

                // Extract speaker name & first dialogue snippet
                let mut speaker = String::new();
                let mut sample_line = String::new();
                if let Some(t_arr) = talks_arr {
                    'outer: for t in t_arr {
                        if let Some(vars) = t["variants"].as_array() {
                            for v in vars {
                                if let Some(lines) = v.as_array() {
                                    for l in lines {
                                        if speaker.is_empty()
                                            && let Some(s_id) = l["s"].as_u64().map(|x| x as usize)
                                                && let Some((_, stxt)) = bank_entries.get(&s_id) {
                                                    let cleaned = clean_dialogue_snippet(stxt);
                                                    if !cleaned.is_empty() && cleaned != "*" {
                                                        speaker = cleaned;
                                                    }
                                                }
                                        if let Some(e_id) = l["e"].as_u64().map(|x| x as usize)
                                            && let Some((espk, etxt)) = bank_entries.get(&e_id) {
                                                if speaker.is_empty() && !espk.is_empty() && espk != "*" {
                                                    speaker = espk.clone();
                                                }
                                                if sample_line.is_empty() {
                                                    let cleaned = clean_dialogue_snippet(etxt);
                                                    if !cleaned.is_empty() {
                                                        sample_line = cleaned;
                                                    }
                                                }
                                            }
                                        if !speaker.is_empty() && !sample_line.is_empty() {
                                            break 'outer;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                if !levels.is_empty() || !model.is_empty() || has_talks {
                    let info = NpcInfo {
                        region: reg,
                        rc_id: rc,
                        model,
                        speaker,
                        sample_line,
                        levels,
                        areas,
                        quest_id: qid,
                        has_talks,
                    };
                    self.npc_lookup.insert((reg, rc), info.clone());
                    self.all_npcs.push(info);
                }
            }

            if !area_counts.is_empty() {
                let mut sorted: Vec<(String, usize)> = area_counts.into_iter().collect();
                sorted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                let label = sorted.into_iter().take(2).map(|(n, _)| n).collect::<Vec<_>>().join(" / ");
                self.region_names.insert(reg, label);
            }
        }
        self.all_areas = unique_areas.into_iter().collect();
    }

    pub(crate) fn set_npc_quest_id(&mut self, dirs: &crate::utils::Dirs, reg: usize, rc_id: usize, quest_id: u8) -> Result<(), String> {
        let rel = format!("param/region/r{reg:03}/npc_list.json");
        if let std::collections::hash_map::Entry::Vacant(e) = self.npc_docs.entry(reg) {
            let doc = TableDoc::open(dirs, &rel).ok_or_else(|| format!("Could not open {rel}"))?;
            e.insert(doc);
        }
        let doc = self.npc_docs.get_mut(&reg).ok_or("npc_list not loaded")?;
        let field = doc
            .field("quest_id")
            .cloned()
            .ok_or_else(|| "quest_id field missing from npc_list schema".to_string())?;
        doc.set(rc_id, &field, &Value::Int(quest_id as i64))?;
        self.scan_givers(dirs);
        Ok(())
    }

    fn sync_drafts(&mut self) {
        if self.drafts.row == Some(self.selected) {
            return;
        }
        let r = self.selected;
        self.drafts = TextDrafts {
            row: Some(r),
            name: self.param_str(r, "name"),
            summary: self.ui_str(r, "summary"),
            rumor: self.ui_str(r, "rumor"),
            objective: self.ui_str(r, "objective"),
            turn_in: self.ui_str(r, "turn_in"),
            completed: self.ui_str(r, "completed"),
            banner: self.ui_str(r, "banner"),
            reward_name: self.ui_str(r, "reward_name"),
        };
    }

    fn param_str(&self, row: usize, field: &str) -> String {
        let Some(doc) = self.param_doc.as_ref() else { return String::new() };
        let Some(f) = doc.field(field) else { return String::new() };
        doc.text_value(row, f)
    }

    fn ui_str(&self, row: usize, field: &str) -> String {
        let Some(doc) = self.ui_doc.as_ref() else { return String::new() };
        let Some(f) = doc.field(field) else { return String::new() };
        doc.text_value(row, f)
    }

    fn param_int(&self, row: usize, field: &str) -> i64 {
        let Some(doc) = self.param_doc.as_ref() else { return 0 };
        let Some(f) = doc.field(field) else { return 0 };
        match doc.value(row, f) {
            Value::Int(v) => v,
            _ => 0,
        }
    }

    fn set_param_int(&mut self, row: usize, field: &str, v: i64) {
        if let Some(doc) = self.param_doc.as_mut()
            && let Some(f) = doc.field(field).cloned()
                && let Err(e) = doc.set(row, &f, &Value::Int(v)) {
                    self.status = e;
                    self.status_bad = true;
                }
    }

    fn set_param_str(&mut self, row: usize, field: &str, v: &str) {
        if let Some(doc) = self.param_doc.as_mut()
            && let Some(f) = doc.field(field).cloned()
                && let Err(e) = doc.set(row, &f, &Value::Text(v.to_string())) {
                    self.status = e;
                    self.status_bad = true;
                }
    }

    fn set_ui_str(&mut self, row: usize, field: &str, v: &str) {
        if let Some(doc) = self.ui_doc.as_mut()
            && let Some(f) = doc.field(field).cloned()
                && let Err(e) = doc.set(row, &f, &Value::Text(v.to_string())) {
                    self.status = e;
                    self.status_bad = true;
                }
    }

    /// The game has room for 90 quests and leaves two entries over: one without a name, one with a name but no goal and no
    /// reward. "A Right Riddle" (21) also has no goal in the table, but it is a real quest.
    fn is_free(&self, r: usize) -> bool {
        self.param_str(r, "name").trim().is_empty()
            || (r == LEFTOVER && self.param_int(r, "condition_type") == 255 && self.param_int(r, "reward_item") == 0xFFFF)
    }

    fn unused_slots(&self) -> Vec<usize> {
        let n = self.param_doc.as_ref().map_or(0, |d| d.row_count());
        (0..n).filter(|&r| self.is_free(r)).collect()
    }

    pub(crate) fn shot_new(&mut self) {
        self.new_name.clear();
        self.new_open = true;
    }

    fn create_quest_in_slot(&mut self, slot: usize, name: &str) {
        // Copy row 0 as clean template into `slot` in both quest_param and quest_ui_param
        if let Some(doc) = self.param_doc.as_mut()
            && slot < doc.row_count() {
                let _ = doc.copy_row_into(0, slot);
            }
        if let Some(doc) = self.ui_doc.as_mut()
            && slot < doc.row_count() {
                let _ = doc.copy_row_into(0, slot);
            }
        self.set_param_str(slot, "name", name);
        self.set_param_int(slot, "act", 1);
        self.set_param_int(slot, "condition_type", 0);
        self.set_param_int(slot, "condition_flag", 0);
        self.set_param_int(slot, "event_flag", 65535);
        self.set_param_int(slot, "enemy_1", 65535);
        self.set_param_int(slot, "enemy_2", 65535);
        self.set_param_int(slot, "pep_or_outfit", 65535);
        self.set_param_int(slot, "item_1", 88);
        self.set_param_int(slot, "item_2", 65535);
        self.set_param_int(slot, "item_3", 65535);
        self.set_param_int(slot, "threshold", 0);
        self.set_ui_str(slot, "summary", &format!("Complete the quest '{name}'."));
        self.set_ui_str(slot, "rumor", "Someone nearby needs your help.");
        self.set_ui_str(slot, "objective", "Bring the requested item to the quest giver.");
        self.set_ui_str(slot, "turn_in", "Report back to the quest giver to claim your reward!");
        self.set_ui_str(slot, "completed", &format!("You completed '{name}'!"));
        self.set_ui_str(slot, "banner", &format!("Objective met for '{name}'!"));
        self.selected = slot;
        self.drafts.row = None;
        self.status = format!("Added {name}. Choose its goal, its reward and who gives it, then save.");
        self.status_bad = false;
    }

    pub(crate) fn start_save(&mut self, root: &Path) {
        let mut to_save: Vec<TableSave> = Vec::new();
        if let Some(doc) = self.param_doc.as_ref().filter(|d| d.unsaved()) {
            to_save.push(doc.save());
        }
        if let Some(doc) = self.ui_doc.as_ref().filter(|d| d.unsaved()) {
            to_save.push(doc.save());
        }
        for doc in self.npc_docs.values() {
            if doc.unsaved() {
                to_save.push(doc.save());
            }
        }
        if to_save.is_empty() {
            return;
        }
        for save in &to_save {
            if let Err(e) = save.write_copy(root) {
                self.status = e;
                self.status_bad = true;
                return;
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.save_job = Some(rx);
        self.status = "Saving to the mod\u{2026}".into();
        self.status_bad = false;
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            for save in to_save {
                let rel = save.rel.clone();
                if let Err(e) = save.run(&root) {
                    let _ = tx.send(Err(format!("Saving did not work ({rel}): {e}")));
                    return;
                }
            }
            let _ = tx.send(Ok("Saved to the mod".into()));
        });
    }

    /// Why the last save did not work.
    pub fn save_error(&self) -> Option<&str> {
        self.status_bad.then_some(self.status.as_str())
    }

    pub fn saving(&self) -> bool {
        self.save_job.is_some()
    }

    pub(crate) fn poll_save(&mut self) {
        if let Some(res) = crate::ui::quit::finished(&mut self.save_job) {
                match res {
                    Ok(msg) => {
                        self.status = msg;
                        self.status_bad = false;
                    }
                    Err(err) => {
                        self.status = err;
                        self.status_bad = true;
                    }
                }
            }
    }
}

pub fn save_active(app: &mut ViewerApp) {
    if app.panels.quests.save_job.is_none() && app.panels.quests.has_unsaved() {
        let root = app.dirs.root.clone();
        app.panels.quests.start_save(&root);
    }
}

pub fn undo_active(app: &mut ViewerApp) {
    app.panels.quests.step(&app.dirs, true);
}

pub fn redo_active(app: &mut ViewerApp) {
    app.panels.quests.step(&app.dirs, false);
}

fn item_picker(ui: &mut egui::Ui, id_salt: &str, current: &mut u16, items: &[(u16, String)], filter: &mut String, allow_none: bool) -> bool {
    let mut changed = false;
    let label = if *current == 0xFFFF {
        "None".to_string()
    } else {
        items
            .iter()
            .find(|(k, _)| *k == *current)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| format!("Item #{current}"))
    };
    egui::ComboBox::from_id_salt(id_salt)
        .selected_text(label)
        .width(240.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            ui.add(egui::TextEdit::singleline(filter).hint_text("Search item\u{2026}").desired_width(220.0));
            if allow_none && ui.selectable_label(*current == 0xFFFF, "None").clicked() {
                ui.close();
                *current = 0xFFFF;
                changed = true;
            }
            let q = filter.trim().to_lowercase();
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut shown = 0usize;
                    for (id, name) in items {
                        if !q.is_empty() && !name.to_lowercase().contains(&q) && !id.to_string().contains(&q) {
                            continue;
                        }
                        if ui.selectable_label(*current == *id, name.as_str()).on_hover_text(format!("#{id}")).clicked() {
                            ui.close();
                            *current = *id;
                            changed = true;
                        }
                        shown += 1;
                        if shown >= 150 {
                            ui.label(theme::faint_label("Type to narrow results\u{2026}"));
                            break;
                        }
                    }
                });
        });
    changed
}

fn monster_picker(ui: &mut egui::Ui, id_salt: &str, current: &mut u16, monsters: &[(u16, String)], filter: &mut String) -> bool {
    let mut changed = false;
    let label = if *current == 0xFFFF {
        "None".to_string()
    } else {
        monsters
            .iter()
            .find(|(k, _)| *k == *current)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| format!("Monster #{current}"))
    };
    egui::ComboBox::from_id_salt(id_salt)
        .selected_text(label)
        .width(240.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            ui.add(egui::TextEdit::singleline(filter).hint_text("Search monster\u{2026}").desired_width(220.0));
            if ui.selectable_label(*current == 0xFFFF, "None").clicked() {
                ui.close();
                *current = 0xFFFF;
                changed = true;
            }
            let q = filter.trim().to_lowercase();
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut shown = 0usize;
                    for (id, name) in monsters {
                        if !q.is_empty() && !name.to_lowercase().contains(&q) && !id.to_string().contains(&q) {
                            continue;
                        }
                        if ui.selectable_label(*current == *id, name.as_str()).on_hover_text(format!("#{id}")).clicked() {
                            ui.close();
                            *current = *id;
                            changed = true;
                        }
                        shown += 1;
                        if shown >= 150 {
                            ui.label(theme::faint_label("Type to narrow results\u{2026}"));
                            break;
                        }
                    }
                });
        });
    changed
}

fn npc_portrait(app: &ViewerApp, ui: &mut egui::Ui, model: &str, size: f32) {
    let tex = crate::ui::panels::editor::get_model_thumb(app, ui, model);
    egui::Frame::new()
        .fill(theme::BG_INPUT)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(1))
        .show(ui, |ui| {
            let sz = egui::vec2(size, size);
            if let Some(t) = tex {
                ui.image((t.id(), sz));
            } else {
                let (rect, _) = ui.allocate_exact_size(sz, egui::Sense::hover());
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    if model.is_empty() { "?" } else { "\u{2026}" },
                    egui::FontId::proportional(14.0),
                    theme::TEXT_FAINT,
                );
            }
        });
}

fn new_window(p: &mut QuestsPanel, ctx: &egui::Context) {
    let free = p.unused_slots();
    let (mut open, mut create, mut cancel) = (true, false, false);
    crate::ui::window::AppWindow::modal("quests_new", "Create new quest").width(460.0).show(ctx, &mut open, |ui| {
        ui.label(theme::dim_label("Name"));
        ui.add_space(3.0);
        ui.add(egui::TextEdit::singleline(&mut p.new_name).hint_text("e.g. The Lost Lute").desired_width(f32::INFINITY));
        ui.add_space(8.0);
        ui.label(theme::faint_label("Next you choose what the player has to do, the reward, and who gives the quest."));
        ui.add_space(4.0);
        ui.label(match free.len() {
            0 => egui::RichText::new("The game has room for 90 quests, and all of them are taken. Change one of the quests in the list instead.").color(theme::WARN).size(12.0),
            1 => theme::faint_label("The game has room for one more quest."),
            n => theme::faint_label(format!("The game has room for {n} more quests.")),
        });
        ui.add_space(12.0);
        let named = !p.new_name.trim().is_empty();
        crate::ui::widgets::button_row(ui, |ui| {
            create = ui.add_enabled(named && !free.is_empty(), theme::filled_button("Create quest", theme::ACCENT)).clicked();
            cancel = crate::ui::widgets::btn(ui, "Cancel").clicked();
            if !named && !free.is_empty() {
                ui.label(theme::faint_label("Give it a name first"));
            }
        });
    });
    if let Some(&slot) = free.first().filter(|_| create) {
        let name = p.new_name.trim().to_string();
        p.create_quest_in_slot(slot, &name);
    }
    p.new_open = open && !cancel && !create;
}

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    crate::ui::panels::editor::poll_model_thumbs(app, ui);
    let dirs = app.dirs.clone();
    app.panels.quests.ensure_loaded(&dirs);
    app.panels.quests.poll_save();
    app.panels.quests.sync_order();
    if app.panels.quests.save_job.is_some() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
    }
    if app.panels.quests.param_doc.is_none() || app.panels.quests.ui_doc.is_none() {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("Could not open gamecmn/quest_param.json or quest_ui_param.json."));
        });
        return;
    }

    let total = app.panels.quests.param_doc.as_ref().map_or(0, |d| d.row_count());
    if app.panels.quests.selected >= total && total > 0 {
        app.panels.quests.selected = 0;
    }
    app.panels.quests.sync_drafts();

    if app.panels.quests.new_open {
        new_window(&mut app.panels.quests, ui.ctx());
    }

    let mut open_level: Option<String> = None;

    // Left sidebar: quest list
    let panel = egui::Panel::left("quests_sidebar")
        .resizable(true)
        .default_size(295.0)
        .size_range(230.0..=440.0);
    LIST_DOCK.show(ui, panel, |ui| {
            LIST_DOCK.header(ui, |ui| {
                if ui
                    .add(theme::new_button("Quest"))
                    .on_hover_text("Add a quest of your own")
                    .clicked()
                {
                    app.panels.quests.shot_new();
                }
            });
            ui.add_space(6.0);
            asset_chrome::search_bar(ui, &mut app.panels.quests.search, "Filter quests\u{2026}");
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                if filter_chip(ui, app.panels.quests.act_filter.is_none() && !app.panels.quests.show_unused_only, "All") {
                    app.panels.quests.act_filter = None;
                    app.panels.quests.show_unused_only = false;
                }
                for &(act, lbl) in ACT_LABELS {
                    let short = if act == 0 { "Tickington" } else { lbl };
                    if filter_chip(ui, app.panels.quests.act_filter == Some(act) && !app.panels.quests.show_unused_only, short) {
                        app.panels.quests.act_filter = Some(act);
                        app.panels.quests.show_unused_only = false;
                    }
                }
                if filter_chip(ui, app.panels.quests.show_unused_only, "Free") {
                    app.panels.quests.show_unused_only = true;
                    app.panels.quests.act_filter = None;
                }
            });
            ui.add_space(4.0);
            ui.separator();

            let q = app.panels.quests.search.trim().to_lowercase();
            let act_f = app.panels.quests.act_filter;
            let unused_only = app.panels.quests.show_unused_only;
            let mut rows: Vec<(usize, String, String, u8, bool)> = Vec::new();
            for r in 0..total {
                let name = app.panels.quests.param_str(r, "name");
                let act = app.panels.quests.param_int(r, "act") as u16;
                let ct = app.panels.quests.param_int(r, "condition_type") as u8;
                let rew = app.panels.quests.ui_str(r, "reward_name");
                let is_unused = app.panels.quests.is_free(r);
                if unused_only != is_unused {
                    continue;
                }
                if let Some(af) = act_f
                    && act != af {
                        continue;
                    }
                if !q.is_empty() {
                    let sum = app.panels.quests.ui_str(r, "summary").to_lowercase();
                    if !name.to_lowercase().contains(&q) && !sum.contains(&q) && !r.to_string().contains(&q) {
                        continue;
                    }
                }
                rows.push((r, name, rew, ct, is_unused));
            }
            ui.label(theme::faint_label(if unused_only { format!("{} free", rows.len()) } else { format!("{} quests", rows.len()) }));
            ui.add_space(2.0);
            egui::ScrollArea::vertical()
                .id_salt("quests_list_scroll")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for (r, name, rew, ct, is_unused) in rows {
                        let sel = app.panels.quests.selected == r;
                        let dirty = app.panels.quests.param_doc.as_ref().is_some_and(|d| d.row_has_changes(r))
                            || app.panels.quests.ui_doc.as_ref().is_some_and(|d| d.row_has_changes(r));
                        let fill = if sel {
                            theme::BG_SELECT
                        } else {
                            theme::BG_PANEL
                        };
                        let stroke = if sel {
                            egui::Stroke::new(1.5, theme::ACCENT)
                        } else if dirty {
                            egui::Stroke::new(1.0, theme::ACCENT_DIM)
                        } else {
                            egui::Stroke::new(1.0, theme::BORDER)
                        };
                        let resp = egui::Frame::new()
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(5.0)
                            .inner_margin(egui::Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    let title = if name.trim().is_empty() { "Free for a new quest" } else { name.as_str() };
                                    let mut rt = egui::RichText::new(title).size(12.5);
                                    if is_unused {
                                        rt = rt.color(theme::TEXT_FAINT).italics();
                                    } else {
                                        rt = rt.color(theme::TEXT).strong();
                                    }
                                    ui.add(egui::Label::new(rt).truncate());
                                    if dirty {
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.label(egui::RichText::new("\u{25cf}").color(theme::ACCENT).size(10.0));
                                        });
                                    }
                                });
                                ui.add_space(2.0);
                                ui.horizontal(|ui| {
                                    if is_unused {
                                        return;
                                    }
                                    pill(ui, cond_short(ct), cond_color(ct));
                                    if !rew.is_empty() {
                                        ui.add(egui::Label::new(theme::faint_label(format!("\u{b7} {rew}"))).truncate());
                                    }
                                });
                            })
                            .response
                            .interact(egui::Sense::click())
                            .on_hover_text(format!("Quest {r} in the game's list"));
                        if resp.clicked() {
                            app.panels.quests.selected = r;
                            app.panels.quests.drafts.row = None;
                        }
                    }
                });
        });

    // Main editor area
    egui::CentralPanel::default().show(ui, |ui| {
        let row = app.panels.quests.selected;
        let name = app.panels.quests.param_str(row, "name");
        let act = app.panels.quests.param_int(row, "act") as u16;
        let ct = app.panels.quests.param_int(row, "condition_type") as u8;
        let act_lbl = ACT_LABELS.iter().find(|(k, _)| *k == act).map(|(_, l)| *l).unwrap_or("Other");

        // Hero header bar
        egui::Frame::new()
            .fill(theme::BG_RAISED)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        let heading = if name.trim().is_empty() {
                            "Free for a new quest".to_string()
                        } else {
                            name.clone()
                        };
                        ui.label(egui::RichText::new(heading).strong().size(18.0).color(theme::TEXT));
                        ui.add_space(3.0);
                        ui.horizontal(|ui| {
                            pill(ui, act_lbl, QUEST_PURPLE);
                            pill(ui, cond_name(ct), cond_color(ct));
                        });
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let busy = app.panels.quests.save_job.is_some();
                        let mods = app.panels.quests.modified_cells();
                    let unsaved = app.panels.quests.has_unsaved();
                        if ui
                            .add_enabled(!busy && unsaved, theme::save_button(if unsaved { mods.max(1) } else { 0 }, busy))
                            .on_hover_text("Write the quests into the mod (Ctrl+S)")
                            .clicked()
                        {
                            let root = app.dirs.root.clone();
                            app.panels.quests.start_save(&root);
                        }
                        if mods > 0 && crate::ui::widgets::btn_danger(ui, "Revert").on_hover_text("Discard unsaved quest edits").clicked() {
                            if let Some(d) = app.panels.quests.param_doc.as_mut() {
                                d.revert();
                            }
                            if let Some(d) = app.panels.quests.ui_doc.as_mut() {
                                d.revert();
                            }
                            for d in app.panels.quests.npc_docs.values_mut() {
                                d.revert();
                            }
                            app.panels.quests.drafts.row = None;
                            app.panels.quests.scan_givers(&dirs);
                        }
                    });
                });
                if !app.panels.quests.status.is_empty() {
                    ui.add_space(4.0);
                    let col = if app.panels.quests.status_bad { theme::ERR } else { theme::OK };
                    ui.label(egui::RichText::new(&app.panels.quests.status).color(col).size(11.5));
                }
            });
        ui.add_space(8.0);

        egui::ScrollArea::vertical()
            .id_salt("quests_detail_scroll")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(1560.0));
                // Wide windows: the quest's facts (left) beside the quest giver's dialogue (right)
                let mut cols = crate::ui::widgets::FormColumns::new(ui, 1180.0, 940.0);

                // 1. Identity & Reward
                card(cols.next_left(), "Identity & Reward", |ui| {
                    egui::Grid::new("quest_ident_grid")
                        .num_columns(2)
                        .spacing([12.0, 8.0])
                        .show(ui, |ui| {
                            ui.label(theme::dim_label("Quest Name"));
                            ui.horizontal(|ui| {
                                if ui.add(egui::TextEdit::singleline(&mut app.panels.quests.drafts.name).desired_width(320.0)).changed() {
                                    let v = app.panels.quests.drafts.name.clone();
                                    app.panels.quests.set_param_str(row, "name", &v);
                                }
                                ui.add_space(10.0);
                                ui.label(theme::dim_label("Act"));
                                let mut act_v = app.panels.quests.param_int(row, "act") as u16;
                                let lbl = ACT_LABELS.iter().find(|(k, _)| *k == act_v).map(|(_, l)| *l).unwrap_or("Other");
                                egui::ComboBox::from_id_salt("quest_act")
                                    .selected_text(lbl)
                                    .show_ui(ui, |ui| {
                                        for &(k, l) in ACT_LABELS {
                                            if ui.selectable_value(&mut act_v, k, l).clicked() {
                                                app.panels.quests.set_param_int(row, "act", k as i64);
                                            }
                                        }
                                    });
                            });
                            ui.end_row();

                            ui.label(theme::dim_label("Reward Item"));
                            ui.horizontal(|ui| {
                                let mut rew = app.panels.quests.param_int(row, "reward_item") as u16;
                                let items = app.panels.quests.item_names.clone();
                                let mut filt = std::mem::take(&mut app.panels.quests.item_filter);
                                if item_picker(ui, "quest_reward_item", &mut rew, &items, &mut filt, false) {
                                    app.panels.quests.set_param_int(row, "reward_item", rew as i64);
                                    if let Some((_, iname)) = items.iter().find(|(k, _)| *k == rew) {
                                        app.panels.quests.drafts.reward_name = iname.clone();
                                        app.panels.quests.set_ui_str(row, "reward_name", iname);
                                    }
                                }
                                app.panels.quests.item_filter = filt;
                                ui.label(theme::dim_label("Qty"));
                                let mut qty = app.panels.quests.param_int(row, "reward_count").clamp(1, 99);
                                if ui.add(egui::DragValue::new(&mut qty).range(1..=99)).changed() {
                                    app.panels.quests.set_param_int(row, "reward_count", qty);
                                }
                            });
                            ui.end_row();

                            ui.label(theme::dim_label("Reward Label"));
                            ui.horizontal(|ui| {
                                if ui
                                    .add(egui::TextEdit::singleline(&mut app.panels.quests.drafts.reward_name).desired_width(240.0))
                                    .changed()
                                {
                                    let v = app.panels.quests.drafts.reward_name.clone();
                                    app.panels.quests.set_ui_str(row, "reward_name", &v);
                                }
                                ui.label(theme::faint_label("Display text shown in the Quest Catalogue"));
                            });
                            ui.end_row();
                        });
                });

                // 2. Completion Condition
                card(cols.next_left(), "Completion Condition", |ui| {
                    let mut ct = app.panels.quests.param_int(row, "condition_type") as u8;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(theme::dim_label("Condition Type"));
                        egui::ComboBox::from_id_salt("quest_cond_type")
                            .selected_text(cond_name(ct))
                            .width(260.0)
                            .show_ui(ui, |ui| {
                                for &(k, name, _) in COND_TYPES {
                                    if ui.selectable_value(&mut ct, k, name).on_hover_text(format!("Condition type {k}")).clicked() {
                                        app.panels.quests.set_param_int(row, "condition_type", k as i64);
                                    }
                                }
                            });
                        pill(ui, cond_short(ct), cond_color(ct));
                    });
                    ui.add_space(2.0);
                    ui.label(theme::faint_label(cond_desc(ct)));
                    ui.add_space(6.0);

                    let items = app.panels.quests.item_names.clone();
                    let monsters = app.panels.quests.monster_names.clone();

                    egui::Frame::new()
                        .fill(theme::BG_RAISED)
                        .stroke(egui::Stroke::new(1.0, theme::BORDER))
                        .corner_radius(5.0)
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            match ct {
                                0 | 1 => {
                                    let slots: &[(&str, &str)] = if ct == 0 {
                                        &[("item_1", "Required Item 1"), ("item_2", "Alt. Item 2"), ("item_3", "Alt. Item 3")]
                                    } else {
                                        &[("item_1", "Required Key Item")]
                                    };
                                    for &(fname, lbl) in slots {
                                        ui.horizontal(|ui| {
                                            ui.add_sized([125.0, 18.0], egui::Label::new(theme::dim_label(lbl)));
                                            let mut val = app.panels.quests.param_int(row, fname) as u16;
                                            let mut filt = std::mem::take(&mut app.panels.quests.item_filter);
                                            if item_picker(ui, &format!("q_{fname}"), &mut val, &items, &mut filt, true) {
                                                app.panels.quests.set_param_int(row, fname, val as i64);
                                            }
                                            app.panels.quests.item_filter = filt;
                                        });
                                    }
                                    if ct == 1 {
                                        ui.horizontal(|ui| {
                                            ui.add_sized([125.0, 18.0], egui::Label::new(theme::dim_label("Sub-flag (+0x09)")));
                                            let mut cf = app.panels.quests.param_int(row, "condition_flag").clamp(0, 1);
                                            if ui.add(egui::DragValue::new(&mut cf).range(0..=1)).changed() {
                                                app.panels.quests.set_param_int(row, "condition_flag", cf);
                                            }
                                            ui.label(theme::faint_label("0 = standard item check, 1 = script-assisted"));
                                        });
                                    }
                                }
                                2 => {
                                    for &(fname, lbl) in &[("enemy_1", "Target Monster 1"), ("enemy_2", "Target Monster 2")] {
                                        ui.horizontal(|ui| {
                                            ui.add_sized([125.0, 18.0], egui::Label::new(theme::dim_label(lbl)));
                                            let mut val = app.panels.quests.param_int(row, fname) as u16;
                                            let mut filt = std::mem::take(&mut app.panels.quests.enemy_filter);
                                            if monster_picker(ui, &format!("q_{fname}"), &mut val, &monsters, &mut filt) {
                                                app.panels.quests.set_param_int(row, fname, val as i64);
                                            }
                                            app.panels.quests.enemy_filter = filt;
                                        });
                                    }
                                    ui.horizontal(|ui| {
                                        ui.add_sized([125.0, 18.0], egui::Label::new(theme::dim_label("Quest Drop Item")));
                                        let mut val = app.panels.quests.param_int(row, "item_1") as u16;
                                        let mut filt = std::mem::take(&mut app.panels.quests.item_filter);
                                        if item_picker(ui, "q_drop_item", &mut val, &items, &mut filt, true) {
                                            app.panels.quests.set_param_int(row, "item_1", val as i64);
                                        }
                                        app.panels.quests.item_filter = filt;
                                        ui.label(theme::faint_label("65535 = defeat only"));
                                    });
                                }
                                3 | 8 => {
                                    ui.horizontal(|ui| {
                                        ui.add_sized([125.0, 18.0], egui::Label::new(theme::dim_label("Global Flag ID")));
                                        let mut fl = app.panels.quests.param_int(row, "event_flag").clamp(0, 65535);
                                        if ui.add(egui::DragValue::new(&mut fl).range(0..=65535)).changed() {
                                            app.panels.quests.set_param_int(row, "event_flag", fl);
                                        }
                                        ui.label(theme::faint_label("Row in syscmn/global_game_flag"));
                                    });
                                    if ct == 3 {
                                        for &(fname, lbl) in &[("enemy_1", "Optional Monster 1"), ("enemy_2", "Optional Monster 2")] {
                                            ui.horizontal(|ui| {
                                                ui.add_sized([125.0, 18.0], egui::Label::new(theme::dim_label(lbl)));
                                                let mut val = app.panels.quests.param_int(row, fname) as u16;
                                                let mut filt = std::mem::take(&mut app.panels.quests.enemy_filter);
                                                if monster_picker(ui, &format!("q3_{fname}"), &mut val, &monsters, &mut filt) {
                                                    app.panels.quests.set_param_int(row, fname, val as i64);
                                                }
                                                app.panels.quests.enemy_filter = filt;
                                            });
                                        }
                                    }
                                }
                                4 => {
                                    ui.horizontal(|ui| {
                                        ui.add_sized([125.0, 18.0], egui::Label::new(theme::dim_label("Required Item")));
                                        let mut val = app.panels.quests.param_int(row, "item_1") as u16;
                                        let mut filt = std::mem::take(&mut app.panels.quests.item_filter);
                                        if item_picker(ui, "q4_item", &mut val, &items, &mut filt, true) {
                                            app.panels.quests.set_param_int(row, "item_1", val as i64);
                                        }
                                        app.panels.quests.item_filter = filt;
                                    });
                                    ui.horizontal(|ui| {
                                        ui.add_sized([125.0, 18.0], egui::Label::new(theme::dim_label("Outfit / Set ID")));
                                        let mut val = app.panels.quests.param_int(row, "outfit_id").clamp(0, 255);
                                        if ui.add(egui::DragValue::new(&mut val).range(0..=255)).changed() {
                                            app.panels.quests.set_param_int(row, "outfit_id", val);
                                        }
                                        ui.label(theme::faint_label("255 = unused (e.g. 9 = Bunny suit)"));
                                    });
                                    ui.horizontal(|ui| {
                                        ui.add_sized([125.0, 18.0], egui::Label::new(theme::dim_label("Threshold (+0x1C)")));
                                        let mut val = app.panels.quests.param_int(row, "threshold").clamp(0, 255);
                                        if ui.add(egui::DragValue::new(&mut val).range(0..=255)).changed() {
                                            app.panels.quests.set_param_int(row, "threshold", val);
                                        }
                                    });
                                }
                                6 => {
                                    ui.horizontal(|ui| {
                                        ui.add_sized([125.0, 18.0], egui::Label::new(theme::dim_label("Charm Required")));
                                        let mut val = app.panels.quests.param_int(row, "threshold").clamp(0, 255);
                                        if ui.add(egui::DragValue::new(&mut val).range(0..=255)).changed() {
                                            app.panels.quests.set_param_int(row, "threshold", val);
                                        }
                                    });
                                }
                                _ => {
                                    ui.label(theme::faint_label(format!(
                                        "Script-driven quest: call SetQuestFlag({row}, 8) from an area script to mark it ready to turn in."
                                    )));
                                }
                            }
                        });
                });

                // 3. Quest Giver & Dialogue (with inline 4-stage DQXI dialogue preview & editor)
                card(cols.next_right(), "Quest Giver & Dialogue", |ui| {
                    let givers = app.panels.quests.givers_by_quest.get(&(row as u8)).cloned().unwrap_or_default();
                    if givers.is_empty() {
                        egui::Frame::new()
                            .fill(theme::WARN.gamma_multiply(0.10))
                            .stroke(egui::Stroke::new(1.0, theme::WARN.gamma_multiply(0.35)))
                            .corner_radius(5.0)
                            .inner_margin(egui::Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.label(egui::RichText::new("No Quest Giver assigned yet \u{2014} pick a region NPC below to give them the purple quest bubble.").color(theme::WARN).size(12.0));
                            });
                    } else {
                        let mut unassign: Option<(usize, usize)> = None;
                        for g in &givers {
                            let reg_key = g.region.to_string();
                            let bank_key = app.panels.quests.npc_talks["regions"][&reg_key]["bank"]
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| format!("param/region/r{:03}/npc_ie", g.region));
                            let npc_info = app.panels.quests.npc_lookup.get(&(g.region, g.rc_id)).cloned();
                            let display_name = npc_info
                                .as_ref()
                                .map(|n| n.display_name())
                                .unwrap_or_else(|| format!("NPC #{}", g.rc_id));
                            let area_label = npc_info
                                .as_ref()
                                .map(|n| n.primary_area(&app.panels.quests.region_names))
                                .unwrap_or_else(|| {
                                    app.panels.quests.region_names
                                        .get(&g.region)
                                        .cloned()
                                        .unwrap_or_else(|| format!("Region r{:03}", g.region))
                                });
                            let model_key = npc_info.as_ref().map(|n| n.model.clone()).unwrap_or_default();
                            egui::Frame::new()
                                .fill(theme::BG_RAISED)
                                .stroke(egui::Stroke::new(1.0, QUEST_PURPLE.gamma_multiply(0.45)))
                                .corner_radius(6.0)
                                .inner_margin(egui::Margin::same(10))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        npc_portrait(app, ui, &model_key, 52.0);
                                        ui.add_space(6.0);
                                        ui.vertical(|ui| {
                                            // the buttons on the right keep their place
                                            ui.set_max_width((ui.available_width() - 190.0).max(120.0));
                                            ui.horizontal_wrapped(|ui| {
                                                pill(ui, "Quest Giver", QUEST_PURPLE);
                                                pill(ui, &area_label, theme::INFO);
                                            });
                                            ui.label(egui::RichText::new(&display_name).strong().size(13.5).color(theme::TEXT));
                                            ui.add_space(2.0);
                                            let maps_str = if g.levels.is_empty() {
                                                "not placed on a map".to_string()
                                            } else {
                                                match g.levels.len() {
                                                    1 => super::level_kind::readable_level(&g.levels[0], false),
                                                    n => format!("{} and {} more", super::level_kind::readable_level(&g.levels[0], false), n - 1),
                                                }
                                            };
                                            ui.add(egui::Label::new(theme::faint_label(maps_str)).truncate())
                                                .on_hover_text(format!("{}\nr{:03} #{}", g.levels.join(", "), g.region, g.rc_id));
                                        });
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if crate::ui::widgets::btn_small(ui, "Unassign").on_hover_text("Remove quest giver assignment from this NPC").clicked() {
                                                unassign = Some((g.region, g.rc_id));
                                            }
                                            if let Some(first_lvl) = g.levels.first()
                                                && ui
                                                    .add(egui::Button::new("Open level"))
                                                    .on_hover_text(format!("Jump to {first_lvl} in the 3D Level Editor"))
                                                    .clicked()
                                                {
                                                    open_level = Some(first_lvl.clone());
                                                }
                                        });
                                    });

                                    ui.add_space(8.0);

                                    // Inline 4-stage quest dialogue preview & editor
                                    let talks_arr = app.panels.quests.npc_talks["regions"][&reg_key]["characters"][g.rc_id.to_string()]["talks"]
                                        .as_array()
                                        .cloned()
                                        .unwrap_or_default();

                                    if talks_arr.is_empty() {
                                        ui.label(theme::faint_label(
                                            "This NPC has no quest conversations in npc_ie yet. Open their level in the Level Editor and use \"Add or remove lines\" under Dialogue to create Offer / In Progress / Turn-in / Completed blocks.",
                                        ));
                                    } else {
                                        crate::ui::panels::dialogues::DialoguesPanel::prepare(app, ui.ctx());
                                        if !app.panels.dialogues.ready() {
                                            ui.horizontal(|ui| {
                                                ui.spinner();
                                                ui.label(theme::faint_label("Loading dialogue text banks\u{2026}"));
                                            });
                                        } else {
                                            match app.panels.dialogues.open_bank_key(&bank_key) {
                                                Ok(true) => {
                                                    // Stage selector tabs + Save Dialogue button
                                                    let stage_defs: [(usize, &str, u64, egui::Color32); 4] = [
                                                        (0, "1. Offer (Yes/No)", 3, QUEST_PURPLE),
                                                        (1, "2. In Progress", 6, theme::INFO),
                                                        (2, "3. Turn-in (Yes/No)", 11, theme::ACCENT),
                                                        (3, "4. Completed", 14, theme::OK),
                                                    ];
                                                    ui.horizontal_wrapped(|ui| {
                                                        for (si, slbl, smin, scol) in stage_defs {
                                                            let has = talks_arr.iter().any(|t| t["min"].as_u64() == Some(smin))
                                                                || si < talks_arr.len();
                                                            let active = app.panels.quests.dialogue_stage == si;
                                                            let fill = if active { scol.gamma_multiply(0.22) } else { theme::BG_PANEL };
                                                            let stroke = if active {
                                                                egui::Stroke::new(1.2, scol)
                                                            } else {
                                                                egui::Stroke::new(1.0, theme::BORDER)
                                                            };
                                                            let tcol = if active { scol } else if has { theme::TEXT_DIM } else { theme::TEXT_FAINT };
                                                            if ui
                                                                .add(
                                                                    egui::Button::new(egui::RichText::new(slbl).size(11.0).color(tcol))
                                                                        .fill(fill)
                                                                        .stroke(stroke)
                                                                        .corner_radius(12.0),
                                                                )
                                                                .clicked()
                                                            {
                                                                app.panels.quests.dialogue_stage = si;
                                                            }
                                                        }
                                                        let dirty = app.panels.dialogues.dirty_count();
                                                        if dirty > 0 {
                                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                                if ui
                                                                    .add(theme::filled_button(format!("Save Dialogue ({dirty})"), theme::ACCENT))
                                                                    .on_hover_text(format!("Save edited lines to {bank_key} in mod/romfs"))
                                                                    .clicked()
                                                                {
                                                                    let mut panel = std::mem::take(&mut app.panels.dialogues);
                                                                    panel.save_now(app);
                                                                    app.panels.dialogues = panel;
                                                                }
                                                            });
                                                        }
                                                    });
                                                    ui.add_space(6.0);

                                                    let stage_idx = app.panels.quests.dialogue_stage.min(3);
                                                    let want_min = stage_defs[stage_idx].2;
                                                    let talk = talks_arr
                                                        .iter()
                                                        .find(|t| t["min"].as_u64() == Some(want_min))
                                                        .or_else(|| talks_arr.get(stage_idx));

                                                    if let Some(talk) = talk {
                                                        let variants = talk["variants"].as_array().cloned().unwrap_or_default();
                                                        let labels: Vec<Option<String>> = (0..variants.len())
                                                            .map(|i| talk["labels"][i].as_str().map(str::to_owned))
                                                            .collect();
                                                        for (vi, variant) in variants.iter().enumerate() {
                                                            let (branch_title, branch_col) = match labels[vi].as_deref() {
                                                                None => (
                                                                    match stage_idx {
                                                                        0 => "Quest Offer Prompt (asks player Yes / No)",
                                                                        1 => "In-Progress Reminder",
                                                                        2 => "Turn-In Prompt (asks player Yes / No)",
                                                                        _ => "Post-Completion Dialogue",
                                                                    }
                                                                    .to_string(),
                                                                    stage_defs[stage_idx].3,
                                                                ),
                                                                Some(l) if l.contains("\u{306f}\u{3044}\u{306e}\u{5834}\u{5408}") => (
                                                                    if stage_idx == 0 {
                                                                        "If Player Accepts (Yes)"
                                                                    } else {
                                                                        "If Player Turns In (Yes)"
                                                                    }
                                                                    .to_string(),
                                                                    theme::OK,
                                                                ),
                                                                Some(l) if l.contains("\u{3044}\u{3044}\u{3048}\u{306e}\u{5834}\u{5408}") => (
                                                                    if stage_idx == 0 {
                                                                        "If Player Rejects (No)"
                                                                    } else {
                                                                        "If Player Declines (No)"
                                                                    }
                                                                    .to_string(),
                                                                    theme::ERR,
                                                                ),
                                                                Some(l) => (format!("Branch: {l}"), theme::TEXT_DIM),
                                                            };
                                                            ui.add_space(4.0);
                                                            ui.horizontal(|ui| {
                                                                pill(ui, &branch_title, branch_col);
                                                            });
                                                            ui.add_space(4.0);

                                                            for (li, line) in variant.as_array().cloned().unwrap_or_default().iter().enumerate() {
                                                                let Some(e_idx) = line["e"].as_u64().map(|v| v as usize) else { continue };
                                                                let speaker = line["s"]
                                                                    .as_u64()
                                                                    .and_then(|s| app.panels.dialogues.line_text(s as usize))
                                                                    .unwrap_or_default();
                                                                let Some(mut text) = app.panels.dialogues.line_text(e_idx) else { continue };
                                                                let k = line["k"].as_u64().unwrap_or(0);
                                                                let asks = k == 2 || k == 3;
                                                                let orig = app.panels.dialogues.original_text(e_idx);
                                                                let modified = orig.as_deref().is_some_and(|o| o != text);

                                                                egui::Frame::new()
                                                                    .fill(theme::BG_INPUT)
                                                                    .stroke(egui::Stroke::new(1.0, if modified { theme::ACCENT_DIM } else { theme::BORDER }))
                                                                    .corner_radius(5.0)
                                                                    .inner_margin(egui::Margin::symmetric(8, 6))
                                                                    .show(ui, |ui| {
                                                                        ui.set_width(ui.available_width());
                                                                        ui.horizontal(|ui| {
                                                                            ui.label(theme::faint_label(format!("Line {}", li + 1)));
                                                                            if asks {
                                                                                pill(ui, "Asks Yes / No", theme::ACCENT);
                                                                            }
                                                                            if modified {
                                                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                                                    if crate::ui::widgets::btn_danger_small(ui, "Revert").clicked()
                                                                                        && let Some(o) = orig.clone() {
                                                                                            app.panels.dialogues.set_line_text(e_idx, o.clone());
                                                                                            text = o;
                                                                                        }
                                                                                    ui.label(egui::RichText::new("\u{25cf}").color(theme::ACCENT).size(10.0));
                                                                                });
                                                                            }
                                                                        });
                                                                        let width = ui.available_width().min(540.0);
                                                                        let shown = crate::ui::talk_preview::show(app, ui, false, &speaker, &text, 0, width, asks);
                                                                        for note in &shown.notes {
                                                                            ui.label(egui::RichText::new(note).color(theme::WARN).size(11.0));
                                                                        }
                                                                        let before = text.clone();
                                                                        ui.add(
                                                                            egui::TextEdit::multiline(&mut text)
                                                                                .id_salt(("q_dlg", row, g.region, g.rc_id, stage_idx, vi, li, e_idx))
                                                                                .desired_rows(2)
                                                                                .desired_width(f32::INFINITY)
                                                                                .font(egui::TextStyle::Monospace),
                                                                        );
                                                                        if text != before {
                                                                            app.panels.dialogues.set_line_text(e_idx, text);
                                                                        }
                                                                    });
                                                                ui.add_space(4.0);
                                                            }
                                                        }
                                                    } else {
                                                        ui.label(theme::faint_label("No lines defined for this stage."));
                                                    }
                                                }
                                                Ok(false) => {
                                                    ui.label(theme::faint_label(format!("Text bank {bank_key} not found.")));
                                                }
                                                Err(other) => {
                                                    ui.label(egui::RichText::new(format!("{other} has unsaved dialogue edits. Save them first to edit {bank_key}.")).color(theme::WARN));
                                                    if crate::ui::widgets::btn(ui, "Save those edits to mod").clicked() {
                                                        let mut panel = std::mem::take(&mut app.panels.dialogues);
                                                        panel.save_now(app);
                                                        app.panels.dialogues = panel;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                });
                            ui.add_space(6.0);
                        }
                        if let Some((reg, rc)) = unassign {
                            if let Err(e) = app.panels.quests.set_npc_quest_id(&dirs, reg, rc, 255) {
                                app.panels.quests.status = e;
                                app.panels.quests.status_bad = true;
                            } else {
                                app.panels.quests.status = format!("Unassigned r{reg:03} NPC #{rc}. Click Save to Mod to apply.");
                                app.panels.quests.status_bad = false;
                            }
                        }
                    }

                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add(egui::Button::new("+ Choose Quest Giver\u{2026}"))
                            .on_hover_text("Browse NPCs by town, 3D portrait, speaker name, and dialogue")
                            .clicked()
                        {
                            app.panels.quests.picker_open = true;
                        }
                        ui.label(theme::faint_label(
                            "Or select any NPC directly in the 3D Level Editor and assign a quest in its inspector.",
                        ));
                    });
                });

                // 4. Quest Catalogue Texts (2-column grid for clean scanning)
                card(cols.next_left(), "Descriptions & Objectives", |ui| {
                    let pairs: [((&str, &str, &str), (&str, &str, &str)); 3] = [
                        (
                            ("summary", "Request Summary", "Shown in the Quest Catalogue overview"),
                            ("objective", "Active Objective", "Shown while the quest is in progress"),
                        ),
                        (
                            ("rumor", "Before Accepting (Rumor)", "Hint shown before talking to the quest giver"),
                            ("turn_in", "Ready to Turn In", "Objective text once completion condition is met"),
                        ),
                        (
                            ("completed", "Completed Summary", "Final summary after turning in the quest"),
                            ("banner", "Completion Banner", "Toast/banner shown when objective is fulfilled"),
                        ),
                    ];
                    let col_w = ((ui.available_width() - 12.0) * 0.5).max(200.0);
                    for (left, right) in pairs {
                        ui.columns(2, |cols| {
                            for (ci, (fname, label, hint)) in [left, right].into_iter().enumerate() {
                                cols[ci].label(egui::RichText::new(label).color(theme::TEXT_DIM).size(11.5).strong()).on_hover_text(hint);
                                let buf = match fname {
                                    "summary" => &mut app.panels.quests.drafts.summary,
                                    "objective" => &mut app.panels.quests.drafts.objective,
                                    "rumor" => &mut app.panels.quests.drafts.rumor,
                                    "turn_in" => &mut app.panels.quests.drafts.turn_in,
                                    "completed" => &mut app.panels.quests.drafts.completed,
                                    _ => &mut app.panels.quests.drafts.banner,
                                };
                                if cols[ci]
                                    .add(egui::TextEdit::multiline(buf).desired_rows(3).desired_width(col_w))
                                    .changed()
                                {
                                    let v = buf.clone();
                                    app.panels.quests.set_ui_str(row, fname, &v);
                                }
                            }
                        });
                        ui.add_space(6.0);
                    }
                });
                cols.finish(ui);
                ui.add_space(12.0);
            });
    });

    // Visual Quest Giver Picker modal
    if app.panels.quests.picker_open {
        let cur_row = app.panels.quests.selected;
        let quest_title = app.panels.quests.param_str(cur_row, "name");
        let mut open = true;
        let mut picked: Option<(usize, usize, String)> = None;
        let all_areas = app.panels.quests.all_areas.clone();
        let region_names = app.panels.quests.region_names.clone();

        crate::ui::window::AppWindow::modal("quests_giver_picker", "Choose quest giver")
        .subtitle(if quest_title.trim().is_empty() { format!("Quest {cur_row:02}") } else { quest_title.clone() })
        .size(780.0, 580.0)
        .fixed_height(580.0)
        .dismiss_outside(true)
        .show(ui.ctx(), &mut open, |ui| {
            // Top filter bar: Town / Area + Search + Placed-on-maps toggle
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::dim_label("Town / Area:"));
                let area_text = app
                    .panels
                    .quests
                    .picker_area
                    .clone()
                    .unwrap_or_else(|| "All Towns / Areas".to_string());
                egui::ComboBox::from_id_salt("qg_picker_area")
                    .selected_text(area_text)
                    .width(210.0)
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(app.panels.quests.picker_area.is_none(), "All Towns / Areas").clicked() {
                            app.panels.quests.picker_area = None;
                        }
                        for area in &all_areas {
                            let sel = app.panels.quests.picker_area.as_deref() == Some(area.as_str());
                            if ui.selectable_label(sel, area).clicked() {
                                app.panels.quests.picker_area = Some(area.clone());
                            }
                        }
                    });

                ui.add(
                    egui::TextEdit::singleline(&mut app.panels.quests.picker_search)
                        .hint_text("Search by name, town, or what they say\u{2026}")
                        .desired_width(240.0),
                );
                ui.checkbox(&mut app.panels.quests.picker_placed_only, "Placed on maps only")
                    .on_hover_text("Hide unused NPC slots that don't stand on any map");
            });
            ui.add_space(4.0);

            let area_f = app.panels.quests.picker_area.clone();
            let q = app.panels.quests.picker_search.trim().to_lowercase();
            let placed_only = app.panels.quests.picker_placed_only;

            // Filter NPCs
            let matches: Vec<NpcInfo> = app
                .panels
                .quests
                .all_npcs
                .iter()
                .filter(|n| {
                    if placed_only && n.levels.is_empty() {
                        return false;
                    }
                    if let Some(ref af) = area_f
                        && !n.areas.iter().any(|a| a == af) {
                            return false;
                        }
                    if !q.is_empty() {
                        let hit = n.speaker.to_lowercase().contains(&q)
                            || n.sample_line.to_lowercase().contains(&q)
                            || n.areas.iter().any(|a| a.to_lowercase().contains(&q))
                            || n.levels.iter().any(|l| l.to_lowercase().contains(&q))
                            || n.model.to_lowercase().contains(&q)
                            || n.rc_id.to_string().contains(&q);
                        if !hit {
                            return false;
                        }
                    }
                    true
                })
                .cloned()
                .collect();

            let total_matches = matches.len();
            let cap = 120usize;
            ui.label(theme::faint_label(if total_matches > cap {
                format!("Showing first {cap} of {total_matches} matching NPCs \u{2014} pick a Town or type a search to narrow down.")
            } else {
                format!("{total_matches} matching NPC(s)")
            }));
            ui.separator();

            egui::ScrollArea::vertical()
                .id_salt("qg_picker_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    for npc in matches.iter().take(cap) {
                        let is_this = npc.quest_id as usize == cur_row;
                        let stroke_col = if is_this {
                            QUEST_PURPLE
                        } else {
                            theme::BORDER
                        };
                        egui::Frame::new()
                            .fill(theme::BG_PANEL)
                            .stroke(egui::Stroke::new(if is_this { 1.5 } else { 1.0 }, stroke_col))
                            .corner_radius(6.0)
                            .inner_margin(egui::Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    npc_portrait(app, ui, &npc.model, 48.0);
                                    ui.add_space(6.0);
                                    ui.vertical(|ui| {
                                        let disp = npc.display_name();
                                        let area = npc.primary_area(&region_names);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.label(egui::RichText::new(&disp).strong().size(13.0).color(theme::TEXT));
                                            pill(ui, &area, theme::INFO);
                                            if npc.quest_id < 90 {
                                                let lbl = if is_this {
                                                    "Assigned here".to_string()
                                                } else {
                                                    format!("Gives Q#{:02}", npc.quest_id)
                                                };
                                                pill(ui, &lbl, if is_this { theme::OK } else { QUEST_PURPLE });
                                            } else if !npc.has_talks {
                                                pill(ui, "No dialogue", theme::TEXT_FAINT);
                                            }
                                        });
                                        if !npc.sample_line.is_empty() {
                                            ui.label(
                                                egui::RichText::new(format!("\u{201c}{}\u{201d}", npc.sample_line))
                                                    .italics()
                                                    .size(11.5)
                                                    .color(theme::TEXT_DIM),
                                            );
                                        } else {
                                            ui.label(theme::faint_label("(silent / script-controlled NPC)"));
                                        }
                                        let lvl_preview = if npc.levels.is_empty() {
                                            "unplaced".to_string()
                                        } else {
                                            npc.levels.iter().take(2).cloned().collect::<Vec<_>>().join(", ")
                                        };
                                        ui.label(theme::faint_label(format!(
                                            "{lvl_preview}  \u{b7}  r{:03} #{}  \u{b7}  {}",
                                            npc.region, npc.rc_id, npc.model
                                        )));
                                    });
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if is_this {
                                            pill(ui, "Assigned", theme::OK);
                                        } else if ui.add(egui::Button::new("Assign")).clicked() {
                                            picked = Some((npc.region, npc.rc_id, npc.display_name()));
                                        }
                                    });
                                });
                            });
                    }
                });
        });

        if !open {
            app.panels.quests.picker_open = false;
        }
        if let Some((reg, rc, name)) = picked {
            if let Err(e) = app.panels.quests.set_npc_quest_id(&dirs, reg, rc, cur_row as u8) {
                app.panels.quests.status = e;
                app.panels.quests.status_bad = true;
            } else {
                app.panels.quests.status = format!("Assigned {name} as Quest #{cur_row:02} giver. Click Save to Mod to apply.");
                app.panels.quests.status_bad = false;
            }
            app.panels.quests.picker_open = false;
        }
    }

    if let Some(lvl) = open_level {
        app.panels.editor.request(&app.dirs.root, &lvl);
        app.section = crate::app::Section::Editor;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "+ New Quest" once wrote over quest 21, "A Right Riddle", and a second new quest could replace the first.
    #[test]
    fn a_new_quest_replaces_no_other() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
        if !root.join("game_data/packs/gamecmn/quest_param.bxon").is_file() {
            return;
        }
        let mut p = QuestsPanel::default();
        p.ensure_loaded(&crate::utils::Dirs::at(root));
        // the user's own mod may hold new quests already
        let free = p.unused_slots();
        assert!(!free.contains(&21) && free.len() <= 2, "{free:?}");
        let names = |p: &QuestsPanel| (0..90).map(|r| p.param_str(r, "name")).collect::<Vec<_>>();
        let before = names(&p);
        for (i, slot) in free.iter().enumerate() {
            assert_eq!(p.unused_slots().first(), Some(slot));
            p.create_quest_in_slot(*slot, &format!("Mine {i}"));
        }
        assert!(p.unused_slots().is_empty());
        let after = names(&p);
        for r in (0..90).filter(|r| !free.contains(r)) {
            assert_eq!(before[r], after[r]);
        }
    }
}
