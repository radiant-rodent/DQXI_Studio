//! Monster encounters of a level node (monster zones, spawn points, encounter areas), edited in place.
//!
//! A node names monster groups (rows of `gamecmn/encount_table`, by their u32 id at row +0x5C) in up to three lists,
//! read as the three story parts, each entry with a day group (A) and a night group (B: the game takes it when the
//! time-of-day phase is 3, code 0x62AA7C / 0x2F265C).
//!
//! Each group row has:
//! - 6 weighted main/roaming slots (`+0x00..+0x3B`), where bytes `+4..+7` are weights for rolling 1..4 enemy groups in battle;
//! - 5 weighted backup companion slots (`+0x3C..+0x59`), rolled when 2..4 groups are chosen after nearby 3D roaming
//!   monsters within 5 m are pulled in (code `0x39D1BC`/`0x39CD34` in 3D, `0x39CBBC`/`0x39C954` in 2D).
//!
//! Group edits are shared by every level that uses the group. They are kept in `editor_projects/encounter_tables.json`
//! and written into encount_table.bxon on Save to mod (`tools/asset_replace.py`, `tools/encounters.py`), like the loot
//! tables. Rows come from `game_assets/maps/encounters.json` (`python -m tools.encounters`).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use eframe::egui;

use super::editor::Prop;
use crate::ui::icons::{self, Icon};
use crate::ui::theme;

pub const NONE: i64 = 0xFFFF_FFFF;
const INFO_MODAL_KEY: &str = "enc_monster_info_row";
const PICKER_WIDTH: f32 = 176.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub monster: u32,
    pub min: u8,
    pub max: u8,
    pub cond: [u8; 4],
    pub weight: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Companion {
    pub monster: u32,
    pub min: u8,
    pub max: u8,
    pub weight: u8,
}

#[derive(Clone, Debug, PartialEq)]
struct GroupData {
    slots: Vec<Slot>,
    companions: Vec<Companion>,
}

#[derive(Clone, Debug)]
struct EncRow {
    id: u32,
    slots: Vec<Slot>,
    companions: Vec<Companion>,
    records: usize,
    levels: Vec<String>,
    free: bool,
}

struct Store {
    root: PathBuf,
    rows: Vec<EncRow>,
    by_id: HashMap<u32, usize>,
    /// edited groups: id -> GroupData (persisted, shared by all levels)
    overrides: BTreeMap<u32, GroupData>,
    status: String,
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();

fn n(v: &serde_json::Value, k: &str) -> u64 {
    v.get(k).and_then(|x| x.as_u64()).unwrap_or(0)
}

fn slot_from(s: &serde_json::Value) -> Slot {
    let mut cond = [0u8; 4];
    if let Some(a) = s.get("cond").and_then(|c| c.as_array()) {
        for (i, c) in a.iter().take(4).enumerate() {
            cond[i] = c.as_u64().unwrap_or(0) as u8;
        }
    }
    Slot { monster: n(s, "monster") as u32, min: n(s, "min") as u8, max: n(s, "max") as u8, cond, weight: n(s, "weight") as u8 }
}

fn companion_from(v: &serde_json::Value) -> Companion {
    let bytes = v.get("bytes").and_then(|b| b.as_array());
    let min = v
        .get("min")
        .and_then(|x| x.as_u64())
        .unwrap_or_else(|| bytes.and_then(|a| a.first()).and_then(|x| x.as_u64()).unwrap_or(1)) as u8;
    let max = v
        .get("max")
        .and_then(|x| x.as_u64())
        .unwrap_or_else(|| bytes.and_then(|a| a.get(1)).and_then(|x| x.as_u64()).unwrap_or(1)) as u8;
    let weight = v
        .get("weight")
        .and_then(|x| x.as_u64())
        .unwrap_or_else(|| bytes.and_then(|a| a.get(2)).and_then(|x| x.as_u64()).unwrap_or(1)) as u8;
    Companion {
        monster: n(v, "monster") as u32,
        min: min.max(1),
        max: max.max(min.max(1)),
        weight,
    }
}

fn parse_overrides(doc: &serde_json::Value, rows: &[EncRow], by_id: &HashMap<u32, usize>) -> BTreeMap<u32, GroupData> {
    let mut overrides = BTreeMap::new();
    let Some(map) = doc.get("rows").and_then(|r| r.as_object()) else {
        return overrides;
    };
    for (k, v) in map {
        let Ok(id) = k.parse::<u32>() else { continue };
        let retail = by_id.get(&id).and_then(|&idx| rows.get(idx));
        if let Some(a) = v.as_array() {
            // Legacy format: array of main slots; keep retail backup companions intact.
            overrides.insert(
                id,
                GroupData {
                    slots: a.iter().map(slot_from).collect(),
                    companions: retail.map(|r| r.companions.clone()).unwrap_or_default(),
                },
            );
        } else if let Some(obj) = v.as_object() {
            let slots = obj
                .get("slots")
                .and_then(|s| s.as_array())
                .map(|a| a.iter().map(slot_from).collect())
                .unwrap_or_else(|| retail.map(|r| r.slots.clone()).unwrap_or_default());
            let companions = obj
                .get("companions")
                .and_then(|c| c.as_array())
                .map(|a| a.iter().map(companion_from).collect())
                .unwrap_or_else(|| retail.map(|r| r.companions.clone()).unwrap_or_default());
            overrides.insert(id, GroupData { slots, companions });
        }
    }
    overrides
}

pub fn ensure_loaded(root: &Path) {
    let _ = STORE.get_or_init(|| {
        let doc = std::fs::read_to_string(root.join("game_assets/maps/encounters.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        let rows: Vec<EncRow> = doc
            .as_ref()
            .and_then(|d| d.get("rows"))
            .and_then(|r| r.as_array())
            .map(|a| {
                a.iter()
                    .map(|r| EncRow {
                        id: n(r, "id") as u32,
                        slots: r.get("slots").and_then(|s| s.as_array()).map(|s| s.iter().map(slot_from).collect()).unwrap_or_default(),
                        companions: r
                            .get("extra")
                            .and_then(|e| e.as_array())
                            .map(|e| e.iter().map(companion_from).collect())
                            .unwrap_or_default(),
                        records: n(r, "records") as usize,
                        levels: r
                            .get("levels")
                            .and_then(|l| l.as_array())
                            .map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                            .unwrap_or_default(),
                        free: r.get("free").and_then(|f| f.as_bool()).unwrap_or(false),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let by_id: HashMap<u32, usize> = rows.iter().enumerate().map(|(i, r)| (r.id, i)).collect();
        let overrides = std::fs::read_to_string(root.join("editor_projects/encounter_tables.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .map(|doc| parse_overrides(&doc, &rows, &by_id))
            .unwrap_or_default();
        Mutex::new(Store { root: root.to_path_buf(), rows, by_id, overrides, status: String::new() })
    });
}

fn store() -> Option<std::sync::MutexGuard<'static, Store>> {
    STORE.get()?.lock().ok()
}

impl Store {
    fn retail(&self, id: u32) -> Option<&EncRow> {
        self.rows.get(*self.by_id.get(&id)?)
    }
    fn group(&self, id: u32) -> Option<GroupData> {
        self.overrides
            .get(&id)
            .cloned()
            .or_else(|| self.retail(id).map(|r| GroupData { slots: r.slots.clone(), companions: r.companions.clone() }))
    }
    fn set(&mut self, id: u32, data: GroupData) {
        if self.retail(id).is_some_and(|r| r.slots == data.slots && r.companions == data.companions) {
            self.overrides.remove(&id);
        } else {
            self.overrides.insert(id, data);
        }
        self.save();
    }
    fn save(&mut self) {
        let rows: serde_json::Map<String, serde_json::Value> = self
            .overrides
            .iter()
            .map(|(id, data)| {
                let slots: Vec<serde_json::Value> = data
                    .slots
                    .iter()
                    .map(|s| serde_json::json!({"monster": s.monster, "min": s.min, "max": s.max, "cond": s.cond, "weight": s.weight}))
                    .collect();
                let companions: Vec<serde_json::Value> = data
                    .companions
                    .iter()
                    .map(|c| serde_json::json!({"monster": c.monster, "min": c.min, "max": c.max, "weight": c.weight}))
                    .collect();
                (id.to_string(), serde_json::json!({"slots": slots, "companions": companions}))
            })
            .collect();
        let path = self.root.join("editor_projects/encounter_tables.json");
        let text = serde_json::to_string_pretty(&serde_json::json!({"format": "DQXI_ENCOUNTER_EDITS", "rows": rows})).unwrap_or_default();
        self.status = match std::fs::create_dir_all(path.parent().unwrap_or(&self.root)).and_then(|_| std::fs::write(&path, text)) {
            Ok(_) => String::new(),
            Err(e) => format!("cannot save {}: {e}", path.display()),
        };
    }
    /// a group no file of the game names and no edit has taken yet
    fn free_row(&self) -> Option<u32> {
        self.rows.iter().find(|r| r.free && !self.overrides.contains_key(&r.id)).map(|r| r.id)
    }
}

fn monsters_of(slots: &[Slot]) -> String {
    let mut names: Vec<String> = Vec::new();
    for s in slots {
        let name = super::editor::monster_name(s.monster);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    if names.is_empty() {
        "no monsters".into()
    } else {
        names.join(", ")
    }
}

fn display_monster_name(monsters: &super::monsters::MonstersPanel, id: u32) -> String {
    monsters.monster_display_name(id as usize).unwrap_or_else(|| super::editor::monster_name(id))
}

fn group_monsters_summary(monsters: &super::monsters::MonstersPanel, ids: impl Iterator<Item = u32>) -> String {
    let mut names: Vec<String> = Vec::new();
    for id in ids {
        let name = display_monster_name(monsters, id);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    if names.is_empty() { "no monsters".into() } else { names.join(", ") }
}

pub fn describe(id: i64) -> String {
    if id == NONE {
        return "none".into();
    }
    let Ok(id) = u32::try_from(id) else { return "none".into() };
    match store().and_then(|s| s.group(id)) {
        Some(group) => monsters_of(&group.slots),
        None => format!("unknown group {id}"),
    }
}

/// Is this prop one of the encounter-id fields map_tool writes ("story 1 · A", "story 3 #2 · B")?
pub fn is_encounter_prop(p: &Prop) -> bool {
    p.name.starts_with("story ") && (p.name.ends_with("\u{b7} A") || p.name.ends_with("\u{b7} B"))
}

pub fn is_encounter_kind(kind: &str) -> bool {
    matches!(kind, "monster_zone" | "monster_spawn" | "encounter_area")
}

/// Scene tree label: the monsters of the first group the node names.
pub fn node_summary(props: &[Prop]) -> Option<String> {
    let p = props.iter().find(|p| is_encounter_prop(p) && p.value != NONE)?;
    Some(describe(p.value))
}

const PARTS: [(&str, &str); 3] = [
    ("Act 1", "before the Fall"),
    ("Act 2", "after the Fall"),
    ("Act 3", "post-game"),
];

/// One entry of a part: indices into props of its day group, night group and condition byte.
struct Entry {
    part: usize,
    variant: Option<usize>,
    day: usize,
    night: usize,
    when: Option<usize>,
}

fn entries(props: &[Prop]) -> Vec<Entry> {
    let mut out = Vec::new();
    for (i, p) in props.iter().enumerate() {
        if !(p.name.starts_with("story ") && p.name.ends_with("\u{b7} A")) {
            continue;
        }
        let tag = p.name.trim_end_matches("\u{b7} A").trim();
        let mut it = tag.trim_start_matches("story ").split(" #");
        let part = it.next().and_then(|x| x.parse::<usize>().ok()).unwrap_or(1).clamp(1, 3) - 1;
        let variant = it.next().and_then(|x| x.parse::<usize>().ok());
        let night = props.iter().position(|q| q.name == format!("{tag} \u{b7} B"));
        let when = props.iter().position(|q| q.name == format!("{tag} \u{b7} when"));
        if let Some(night) = night {
            out.push(Entry { part, variant, day: i, night, when });
        }
    }
    out
}

fn open_monster_info(ctx: &egui::Context, monster: u32) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(INFO_MODAL_KEY), monster));
}

/// The Inspector section: story-part tabs, then a day and a night group per entry, each editable in place.
pub fn section(app: &mut crate::app::ViewerApp, ui: &mut egui::Ui, kind: &str, props: &mut [Prop], original: &[Prop]) -> bool {
    app.panels.monsters.ensure_loaded(&app.dirs);
    let mut changed = false;
    let list = entries(props);
    let parts: Vec<usize> = (0..3).filter(|p| list.iter().any(|e| e.part == *p)).collect();
    if parts.is_empty() {
        return false;
    }
    let tab_id = ui.make_persistent_id("enc_part_tab");
    let mut tab: usize = ui.data_mut(|d| d.get_temp(tab_id).unwrap_or(parts[0]));
    if !parts.contains(&tab) {
        tab = parts[0];
    }
    egui::CollapsingHeader::new(egui::RichText::new("Monsters").strong()).default_open(true).show(ui, |ui| {
        ui.label(theme::faint_label(match kind {
            "monster_zone" => "Monsters walk around inside this box (drawn when selected). Drag Position / Size to move or resize it.",
            "monster_spawn" => "Monsters appear at this spot. Drag Position to move it.",
            _ => "A large area that names monster groups. What it does in the game is not traced yet.",
        }));
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let seg_tips: Vec<String> = parts
                .iter()
                .map(|&p| format!("{}\nRead from the group ids (3x0.., 3x1.., 3x2..) and their monsters; not proven in the game", PARTS[p].1))
                .collect();
            let seg_items: Vec<(&str, bool, bool, &str)> = parts
                .iter()
                .enumerate()
                .map(|(i, &p)| (PARTS[p].0, tab == p, true, seg_tips[i].as_str()))
                .collect();
            if let Some(clicked_idx) = icons::segmented(ui, &seg_items) {
                tab = parts[clicked_idx];
            }
            ui.label(theme::faint_label(PARTS[tab].1));
        });
        changed |= share_phases(ui, props, tab);
        ui.add_space(4.0);
        let in_part: Vec<&Entry> = list.iter().filter(|e| e.part == tab).collect();
        for e in in_part {
            if let Some(v) = e.variant {
                let when = e.when.map(|w| props[w].value).unwrap_or(7);
                ui.label(egui::RichText::new(format!("Variant {v}")).strong()).on_hover_text(format!(
                    "This part has several entries; the game uses the one whose condition bits ({when}) match a game-state value (code 0x62FA90). Which state that is is not traced."
                ));
            }
            for (label, idx, hint) in [
                ("Day", e.day, "used in the morning, day and evening"),
                ("Night", e.night, "used when the time of day is night (code 0x62AA7C)"),
            ] {
                let orig = original.get(idx).map(|p| p.value).unwrap_or(props[idx].value);
                let day = if label == "Night" { Some(props[e.day].value) } else { None };
                changed |= group_card(app, ui, label, hint, &mut props[idx], orig, day);
                ui.add_space(4.0);
            }
        }
        if let Some(msg) = store().map(|s| s.status.clone()).filter(|m| !m.is_empty()) {
            ui.label(egui::RichText::new(msg).color(theme::ERR).size(11.0));
        }
    });
    ui.data_mut(|d| d.insert_temp(tab_id, tab));

    let info_id = egui::Id::unique(INFO_MODAL_KEY);
    if let Some(row) = ui.ctx().data(|d| d.get_temp::<u32>(info_id)) {
        let mut open = true;
        let root = app.dirs.root.clone();
        let jump = app.panels.monsters.show_info_modal(ui.ctx(), &root, row as usize, &mut open);
        if jump {
            open = false;
            app.open_monster(row as usize);
        }
        if !open {
            ui.ctx().data_mut(|d| d.remove::<u32>(info_id));
        }
    }

    changed
}

/// "Use in all acts": an act whose list is empty spawns nothing (the sewer's zones only filled Act 3). Points the empty
/// lists' heads at the shown act's entries: count + self-relative pointer, no new bytes.
fn share_phases(ui: &mut egui::Ui, props: &mut [Prop], tab: usize) -> bool {
    let find = |props: &[Prop], phase: usize, what: &str| props.iter().position(|p| p.name == format!("phase {} list {what}", phase + 1));
    let heads: Vec<Option<(usize, usize)>> = (0..3).map(|k| Some((find(props, k, "count")?, find(props, k, "pointer")?))).collect();
    let Some((src_count, src_ptr)) = heads[tab] else { return false };
    let count = props[src_count].value;
    let ptr = props[src_ptr].value;
    if count == 0 {
        return false;
    }
    let shared = |props: &[Prop], k: usize| -> bool {
        heads[k].is_some_and(|(c, p)| {
            props[c].value == count && (props[p].value + 8 * k as i64) & 0xFFFF_FFFF == (ptr + 8 * tab as i64) & 0xFFFF_FFFF
        })
    };
    let empty: Vec<usize> = (0..3).filter(|&k| k != tab && heads[k].is_some_and(|(c, _)| props[c].value == 0)).collect();
    let linked: Vec<usize> = (0..3).filter(|&k| k != tab && shared(props, k)).collect();
    if !linked.is_empty() {
        let names: Vec<&str> = linked.iter().map(|k| PARTS[*k].0).collect();
        ui.label(theme::faint_label(format!("{} use these same monsters.", names.join(" and "))));
    }
    if empty.is_empty() {
        return false;
    }
    let names: Vec<&str> = empty.iter().map(|k| PARTS[*k].0).collect();
    ui.label(egui::RichText::new(format!("{} have no monsters here: nothing appears in this place then.", names.join(" and "))).color(theme::WARN).size(11.0));
    if !crate::ui::widgets::btn(ui, &format!("Use these monsters in {} too", names.join(" and ")))
        .on_hover_text("Points the empty acts' lists at this act's entries (same groups, no new data). Save to mod writes it; reload the level to see them as tabs.")
        .clicked()
    {
        return false;
    }
    for k in empty {
        let Some((c, p)) = heads[k] else { continue };
        props[c].value = count;
        // target = head_src + 4 + ptr_src = head_k + 4 + ptr_k, heads 8 bytes apart
        props[p].value = (ptr + 8 * tab as i64 - 8 * k as i64) & 0xFFFF_FFFF;
    }
    true
}

fn draw_dot(ui: &mut egui::Ui, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 14.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

fn draw_share_bar(ui: &mut egui::Ui, frac: f32, width: f32, fill: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 18.0), egui::Sense::hover());
    let track = egui::Rect::from_center_size(rect.center(), egui::vec2(width, 5.0));
    ui.painter().rect_filled(track, 2.5, theme::BG_INPUT);
    if frac > 0.0 {
        let fw = (width * frac.clamp(0.0, 1.0)).max(3.0);
        let bar = egui::Rect::from_min_size(track.min, egui::vec2(fw, track.height()));
        ui.painter().rect_filled(bar, 2.5, fill);
    }
}

fn disclosure_toggle(ui: &mut egui::Ui, open: bool, label: &str, color: egui::Color32) -> egui::Response {
    let font = egui::FontId::proportional(11.5);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font.clone(), color);
    let total_w = 14.0 + galley.size().x + 4.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(total_w, 20.0), egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if ui.is_rect_visible(rect) {
        let ink = if resp.hovered() { theme::TEXT } else { color };
        let tri_c = egui::pos2(rect.left() + 6.0, rect.center().y);
        let pts = if open {
            vec![
                tri_c + egui::vec2(-3.5, -2.0),
                tri_c + egui::vec2(3.5, -2.0),
                tri_c + egui::vec2(0.0, 2.5),
            ]
        } else {
            vec![
                tri_c + egui::vec2(-2.0, -3.5),
                tri_c + egui::vec2(2.5, 0.0),
                tri_c + egui::vec2(-2.0, 3.5),
            ]
        };
        ui.painter().add(egui::Shape::convex_polygon(pts, ink, egui::Stroke::NONE));
        let draw_galley = if resp.hovered() {
            ui.painter().layout_no_wrap(label.to_string(), font, ink)
        } else {
            galley
        };
        ui.painter().galley(
            egui::pos2(rect.left() + 14.0, rect.center().y - draw_galley.size().y * 0.5),
            draw_galley,
            ink,
        );
    }
    resp
}

/// Rebalances `weights` (0..=100) so `weights[edited] == target_pct` and the sum equals 100
/// (or 0 if a single slot is set to 0), preserving relative ratios among the other slots.
fn rebalance_weights_to_100(weights: &mut [u8], edited: usize, target_pct: u8) {
    let n = weights.len();
    if n == 0 || edited >= n {
        return;
    }
    let target = target_pct.min(100);
    if n == 1 {
        weights[0] = if target == 0 { 0 } else { 100 };
        return;
    }
    weights[edited] = target;
    let rem = (100 - target) as u32;
    if rem == 0 {
        for (i, w) in weights.iter_mut().enumerate() {
            if i != edited {
                *w = 0;
            }
        }
        return;
    }
    let others: Vec<usize> = (0..n).filter(|&i| i != edited).collect();
    let other_sum: u32 = others.iter().map(|&i| weights[i] as u32).sum();
    if other_sum == 0 {
        let base = (rem / others.len() as u32) as u8;
        let extra = (rem % others.len() as u32) as usize;
        for (pos, &i) in others.iter().enumerate() {
            weights[i] = base + if pos < extra { 1 } else { 0 };
        }
        return;
    }
    let mut assigned: u32 = 0;
    let mut remainders: Vec<(u32, usize)> = Vec::with_capacity(others.len());
    for &i in &others {
        let num = weights[i] as u32 * rem;
        let q = num / other_sum;
        let r = num % other_sum;
        weights[i] = q as u8;
        assigned += q;
        remainders.push((r, i));
    }
    remainders.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for &(_, i) in remainders.iter().take((rem - assigned) as usize) {
        weights[i] += 1;
    }
}

fn monster_card_shell(
    app: &mut crate::app::ViewerApp,
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    root: &Path,
    monster: &mut u32,
    thumb_size: f32,
    picker_salt: &str,
    remove_tip: &str,
    line2: impl FnOnce(&mut egui::Ui),
) -> (bool, bool) {
    let mut monster_changed = false;
    let mut removed = false;
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let tex = app.panels.monsters.monster_thumb(ctx, root, *monster as usize);
                let tip = app.panels.monsters.quick_hover_text(*monster as usize);
                if super::monsters::draw_thumb_clickable(ui, tex.as_ref(), thumb_size).on_hover_text(tip).clicked() {
                    open_monster_info(ctx, *monster);
                }

                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let icons_w = 50.0;
                        let avail = ui.available_width();
                        let picker_w = (avail - icons_w - 6.0).clamp(110.0, PICKER_WIDTH);
                        monster_changed |= monster_picker(app, ui, monster, picker_salt, picker_w);

                        let (fam, lvl) = app.panels.monsters.monster_meta(*monster as usize);
                        let meta = if lvl > 0 && !fam.is_empty() {
                            format!("Lv.{lvl} \u{b7} {fam}")
                        } else if lvl > 0 {
                            format!("Lv.{lvl}")
                        } else {
                            fam.to_string()
                        };
                        let meta_max = (ui.available_width() - icons_w).max(0.0);
                        if !meta.is_empty() && meta_max >= 42.0 {
                            ui.scope(|ui| {
                                ui.set_max_width(meta_max);
                                ui.add(egui::Label::new(theme::faint_label(meta)).truncate());
                            });
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            if icons::icon_button_sized(ui, Icon::Delete, egui::vec2(22.0, 22.0), false, true, None, remove_tip).clicked() {
                                removed = true;
                            }
                            if icons::icon_button_sized(
                                ui,
                                Icon::Eye,
                                egui::vec2(22.0, 22.0),
                                false,
                                true,
                                None,
                                "Monster info (stats, drops, resistances, skills)",
                            )
                            .clicked()
                            {
                                open_monster_info(ctx, *monster);
                            }
                        });
                    });

                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(4.0, 3.0);
                        line2(ui);
                    });
                });
            });
        });
    (monster_changed, removed)
}

fn count_and_chance_controls(
    ui: &mut egui::Ui,
    min: &mut u8,
    max: &mut u8,
    weight: u8,
    total_weight: u32,
    chance_label: &str,
    chance_tip: String,
    bar_color: egui::Color32,
) -> (bool, Option<u8>) {
    let mut changed = false;
    ui.label(theme::faint_label("Count"));
    let mut lo = *min as i64;
    let mut hi = *max as i64;
    let r1 = ui.add_sized([28.0, 20.0], egui::DragValue::new(&mut lo).range(1..=8).speed(0.05));
    ui.label(theme::faint_label("\u{2013}"));
    let r2 = ui.add_sized([28.0, 20.0], egui::DragValue::new(&mut hi).range(1..=8).speed(0.05));
    for r in [&r1, &r2] {
        r.clone().on_hover_text(
            "How many of this monster appear in its battle group (min\u{2013}max). Clamped in battle by monster size (normal \u{2264} 4, large \u{2264} 2, giant \u{2264} 1).",
        );
    }
    if r1.changed() || r2.changed() {
        *min = lo as u8;
        *max = hi.max(lo) as u8;
        changed = true;
    }

    icons::vsep(ui);
    ui.label(theme::faint_label(chance_label));
    let pct = if total_weight == 0 {
        0
    } else {
        (weight as u32 * 100 + total_weight / 2) / total_weight
    };
    let mut edit_pct = pct as i64;
    let tip = format!(
        "{chance_tip}\nType or drag 0\u{2013}100%; other slots rebalance automatically (raw weight {weight}/{}).",
        total_weight
    );
    let new_pct = if ui
        .add_sized([42.0, 20.0], egui::DragValue::new(&mut edit_pct).range(0..=100).speed(0.5).suffix("%"))
        .on_hover_text(tip)
        .changed()
    {
        Some(edit_pct.clamp(0, 100) as u8)
    } else {
        None
    };
    draw_share_bar(ui, pct as f32 / 100.0, 28.0, bar_color);
    (changed, new_pct)
}

/// One day or night group: its monsters (editable), backup companions, plus swap / split / reset.
fn group_card(app: &mut crate::app::ViewerApp, ui: &mut egui::Ui, label: &str, hint: &str, prop: &mut Prop, orig: i64, day: Option<i64>) -> bool {
    let mut changed = false;
    let salt = prop.offset.clone();
    let is_night = day.is_some();
    let same_as_day = day.is_some_and(|d| d == prop.value && prop.value != NONE);
    let dot_color = if is_night { theme::INFO } else { theme::ACCENT };

    let slot_count_preview = if prop.value == NONE || same_as_day {
        None
    } else {
        u32::try_from(prop.value).ok().and_then(|id| store().and_then(|s| s.group(id)).map(|g| g.slots.len()))
    };

    egui::Frame::new()
        .fill(theme::BG_PANEL)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(7.0)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                draw_dot(ui, dot_color);
                ui.label(egui::RichText::new(label).color(theme::TEXT).size(13.5).strong()).on_hover_text(hint);
                if prop.value == NONE {
                    ui.label(theme::faint_label("empty"));
                } else if same_as_day {
                    ui.label(theme::dim_label("same as Day"));
                } else if let Some(cnt) = slot_count_preview {
                    ui.label(theme::faint_label(format!("{cnt} slot{}", if cnt == 1 { "" } else { "s" })));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if prop.value != orig
                        && icons::icon_button_sized(
                            ui,
                            Icon::Undo,
                            egui::vec2(22.0, 22.0),
                            false,
                            true,
                            Some(theme::ACCENT),
                            "Reset to retail group for this spot",
                        )
                        .clicked()
                    {
                        prop.value = orig;
                        changed = true;
                    }
                    if let Some(day_id) = day.filter(|d| *d != prop.value && *d != NONE)
                        && crate::ui::widgets::btn_small(ui, "Same as Day").on_hover_text("Use the Day group at night too").clicked() {
                            prop.value = day_id;
                            changed = true;
                        }
                    changed |= swap_picker(app, ui, prop, &salt);
                });
            });
            ui.add_space(4.0);

            if prop.value == NONE {
                egui::Frame::new()
                    .fill(theme::BG_RAISED)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(5.0)
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(theme::faint_label("No monsters spawn here."));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if crate::ui::widgets::btn_small(ui, "+ Add monsters here").on_hover_text("Take a free group for this spot and add a monster").clicked()
                                    && let Some(mut s) = store() {
                                        match s.free_row() {
                                            Some(free) => {
                                                s.set(
                                                    free,
                                                    GroupData {
                                                        slots: vec![Slot { monster: 3, min: 1, max: 2, cond: [1, 0, 0, 0], weight: 1 }],
                                                        companions: Vec::new(),
                                                    },
                                                );
                                                prop.value = free as i64;
                                                changed = true;
                                            }
                                            None => s.status = "no free group left (all 117 are in use)".into(),
                                        }
                                    }
                            });
                        });
                    });
                return;
            }

            let Ok(id) = u32::try_from(prop.value) else { return };
            let Some(st) = store() else { return };
            let Some(mut group) = st.group(id) else {
                ui.label(theme::faint_label(format!("group {id} is not in the table")));
                return;
            };
            let edited = st.overrides.contains_key(&id);
            let (records, levels) = st.retail(id).map(|r| (r.records, r.levels.len())).unwrap_or((0, 0));
            let free = st.retail(id).is_some_and(|r| r.free);
            drop(st);

            if same_as_day {
                egui::Frame::new()
                    .fill(theme::BG_RAISED)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(5.0)
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(theme::faint_label("Uses the same monster group as Day \u{2014} edits above apply to both."));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if crate::ui::widgets::btn_small(ui, "Split for Night")
                                    .on_hover_text("Copy into a free group so Night can have different monsters")
                                    .clicked()
                                    && let Some(mut s) = store() {
                                        match s.free_row() {
                                            Some(free_id) => {
                                                s.set(free_id, group.clone());
                                                prop.value = free_id as i64;
                                                changed = true;
                                            }
                                            None => s.status = "no free group left".into(),
                                        }
                                    }
                            });
                        });
                    });
                return;
            }

            let mut group_changed = false;
            let total: u32 = group.slots.iter().map(|s| s.weight as u32).sum();
            let mut remove: Option<usize> = None;
            let mut edited_slot_pct: Option<(usize, u8)> = None;
            let ctx = ui.ctx().clone();
            let root = app.dirs.root.clone();

            for (k, s) in group.slots.iter_mut().enumerate() {
                let chance_tip = format!("Field spawn chance: weight {} of {}.", s.weight, total);
                let (m_chg, rm) = monster_card_shell(
                    app,
                    ui,
                    &ctx,
                    &root,
                    &mut s.monster,
                    42.0,
                    &format!("{salt}_{k}"),
                    "Remove this monster from the group",
                    |ui| {
                        let (cnt_chg, new_pct) = count_and_chance_controls(
                            ui,
                            &mut s.min,
                            &mut s.max,
                            s.weight,
                            total,
                            "Chance",
                            chance_tip,
                            theme::ACCENT,
                        );
                        group_changed |= cnt_chg;
                        if let Some(p) = new_pct {
                            edited_slot_pct = Some((k, p));
                        }
                        icons::vsep(ui);
                        ui.label(theme::faint_label("Battle"));
                        group_changed |= group_count_picker(ui, &mut s.cond, &format!("{salt}_gc_{k}"));
                    },
                );
                group_changed |= m_chg;
                if rm {
                    remove = Some(k);
                }
                ui.add_space(4.0);
            }
            if let Some((idx, pct)) = edited_slot_pct {
                let mut weights: Vec<u8> = group.slots.iter().map(|s| s.weight).collect();
                rebalance_weights_to_100(&mut weights, idx, pct);
                for (s, w) in group.slots.iter_mut().zip(weights) {
                    s.weight = w;
                }
                group_changed = true;
            }
            if let Some(k) = remove {
                group.slots.remove(k);
                group_changed = true;
            }

            ui.horizontal(|ui| {
                if group.slots.len() < 6 && crate::ui::widgets::btn_small(ui, "+ Add monster").clicked() {
                    let cond = group.slots.first().map(|s| s.cond).unwrap_or([1, 0, 0, 0]);
                    let monster = group.slots.last().map(|s| s.monster).unwrap_or(3);
                    let weight = if group.slots.is_empty() {
                        100
                    } else {
                        (total / group.slots.len() as u32).clamp(1, 99) as u8
                    };
                    group.slots.push(Slot { monster, min: 1, max: 2, cond, weight });
                    group_changed = true;
                }
                ui.label(theme::faint_label(format!("{}/6", group.slots.len())));

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if edited && crate::ui::widgets::btn_small(ui, "Undo edits").on_hover_text("Put this group's monsters back to retail").clicked()
                        && let Some(mut s) = store() {
                            s.overrides.remove(&id);
                            s.save();
                        }
                    let shared = records > 1 || levels > 1;
                    if shared && !free {
                        if crate::ui::widgets::btn_small(ui, "Make unique")
                            .on_hover_text("Copy this group into a free one and use the copy for this spot only")
                            .clicked()
                            && let Some(mut s) = store() {
                                match s.free_row() {
                                    Some(free_id) => {
                                        let copy = group.clone();
                                        s.set(free_id, copy);
                                        prop.value = free_id as i64;
                                        changed = true;
                                    }
                                    None => s.status = "no free group left".into(),
                                }
                            }
                        let note = format!("Shared \u{b7} {records} spot{}", if records == 1 { "" } else { "s" });
                        let tip = format!(
                            "Shared by {records} spot{} in {levels} level{}.\nEditing changes every spot that uses this group. Click 'Make unique' to edit a copy instead.",
                            if records == 1 { "" } else { "s" },
                            if levels == 1 { "" } else { "s" },
                        );
                        ui.label(theme::faint_label(note)).on_hover_text(tip);
                    }
                });
            });

            ui.add_space(4.0);
            ui.separator();
            ui.add_space(2.0);

            let comp_open_id = ui.make_persistent_id(("enc_comp_open", &salt));
            let mut comp_open: bool = ui.data_mut(|d| d.get_temp(comp_open_id).unwrap_or(false));
            let comp_total: u32 = group.companions.iter().map(|c| c.weight as u32).sum();
            let comp_summary = group_monsters_summary(&app.panels.monsters, group.companions.iter().map(|c| c.monster));

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let hdr_color = if group.companions.is_empty() { theme::TEXT_FAINT } else { theme::TEXT_DIM };
                if disclosure_toggle(ui, comp_open, &format!("Backup companions ({}/5)", group.companions.len()), hdr_color).clicked() {
                    comp_open = !comp_open;
                }
                if !comp_open && !group.companions.is_empty() {
                    let comp_div = comp_total.max(1);
                    for c in group.companions.iter().take(5) {
                        let tex = app.panels.monsters.monster_thumb(&ctx, &root, c.monster as usize);
                        let cname = display_monster_name(&app.panels.monsters, c.monster);
                        let cpct = if comp_total == 0 { 0 } else { (c.weight as u32 * 100 + comp_div / 2) / comp_div };
                        let ctip = format!("{cname}  \u{d7}{}\u{2013}{} ({cpct}%)\nClick for monster info", c.min, c.max);
                        if super::monsters::draw_thumb_clickable(ui, tex.as_ref(), 20.0).on_hover_text(ctip).clicked() {
                            open_monster_info(&ctx, c.monster);
                        }
                    }
                    ui.add(egui::Label::new(theme::faint_label(comp_summary)).truncate());
                } else if !comp_open {
                    ui.label(theme::faint_label("\u{b7} none"));
                }
            });

            if comp_open {
                ui.add_space(4.0);
                ui.label(theme::faint_label(
                    "Pulled into battle when 2\u{2013}4 groups roll and fewer nearby roaming monsters are within 5 m.",
                ));
                ui.add_space(2.0);
                let mut remove_comp: Option<usize> = None;
                let mut edited_comp_pct: Option<(usize, u8)> = None;
                for (k, c) in group.companions.iter_mut().enumerate() {
                    let chance_tip = format!("Companion roll weight: {} of {}.", c.weight, comp_total);
                    let (m_chg, rm) = monster_card_shell(
                        app,
                        ui,
                        &ctx,
                        &root,
                        &mut c.monster,
                        36.0,
                        &format!("{salt}_c_{k}"),
                        "Remove companion slot",
                        |ui| {
                            let (cnt_chg, new_pct) = count_and_chance_controls(
                                ui,
                                &mut c.min,
                                &mut c.max,
                                c.weight,
                                comp_total,
                                "Roll",
                                chance_tip,
                                theme::INFO,
                            );
                            group_changed |= cnt_chg;
                            if let Some(p) = new_pct {
                                edited_comp_pct = Some((k, p));
                            }
                        },
                    );
                    group_changed |= m_chg;
                    if rm {
                        remove_comp = Some(k);
                    }
                    ui.add_space(4.0);
                }
                if let Some((idx, pct)) = edited_comp_pct {
                    let mut weights: Vec<u8> = group.companions.iter().map(|c| c.weight).collect();
                    rebalance_weights_to_100(&mut weights, idx, pct);
                    for (c, w) in group.companions.iter_mut().zip(weights) {
                        c.weight = w;
                    }
                    group_changed = true;
                }
                if let Some(k) = remove_comp {
                    group.companions.remove(k);
                    group_changed = true;
                }
                ui.horizontal(|ui| {
                    if group.companions.len() < 5 && crate::ui::widgets::btn_small(ui, "+ Add companion").clicked() {
                        let monster = group.slots.first().map(|s| s.monster).unwrap_or(3);
                        let weight = if group.companions.is_empty() {
                            100
                        } else {
                            (comp_total / group.companions.len() as u32).clamp(1, 99) as u8
                        };
                        group.companions.push(Companion { monster, min: 1, max: 1, weight });
                        group_changed = true;
                    }
                    ui.label(theme::faint_label(format!("{}/5", group.companions.len())));
                });
            }
            ui.data_mut(|d| d.insert_temp(comp_open_id, comp_open));

            if group_changed
                && let Some(mut s) = store() {
                    s.set(id, group);
                }
        });
    changed
}

fn group_count_label(cond: [u8; 4]) -> String {
    let active: Vec<usize> = cond.iter().enumerate().filter(|&(_, &w)| w > 0).map(|(i, _)| i + 1).collect();
    if active.is_empty() {
        return "skip (0)".into();
    }
    if active.len() == 1 {
        return if active[0] == 1 { "Solo".into() } else { format!("{} groups", active[0]) };
    }
    let lo = active[0];
    let hi = active[active.len() - 1];
    if hi - lo + 1 == active.len() {
        format!("{lo}\u{2013}{hi} grps")
    } else {
        let parts: Vec<String> = active.iter().map(|g| g.to_string()).collect();
        format!("{} grps", parts.join("/"))
    }
}

fn group_count_tooltip(cond: [u8; 4]) -> String {
    let total: u32 = cond.iter().map(|&w| w as u32).sum();
    let desc = if total == 0 {
        "none (all 0 — skipped by game)".to_string()
    } else {
        cond.iter()
            .enumerate()
            .filter(|&(_, &w)| w > 0)
            .map(|(i, &w)| {
                let pct = (w as u32 * 100 + total / 2) / total;
                let g = i + 1;
                if g == 1 {
                    format!("1 group ({pct}%)")
                } else {
                    format!("{g} groups ({pct}%)")
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "Battle group count: {desc}\nClick to edit 1\u{2013}4 group weights.\nWhen 2\u{2013}4 groups roll, nearby roaming monsters (within 5m) join first; remaining groups roll from Backup companions."
    )
}

fn group_count_picker(ui: &mut egui::Ui, cond: &mut [u8; 4], salt: &str) -> bool {
    let mut changed = false;
    let color = if *cond == [0, 0, 0, 0] {
        theme::ERR
    } else if cond[1] > 0 || cond[2] > 0 || cond[3] > 0 {
        theme::INFO
    } else {
        theme::TEXT_DIM
    };
    let btn = ui
        .add(egui::Button::new(egui::RichText::new(group_count_label(*cond)).color(color).size(11.5)).min_size(egui::vec2(72.0, 20.0)))
        .on_hover_text(group_count_tooltip(*cond));
    egui::Popup::from_toggle_button_response(&btn)
        .id(ui.make_persistent_id(("enc_gc_pop", salt)))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(245.0)
        .show(|ui| {
            ui.label(egui::RichText::new("Battle group count").strong());
            ui.label(theme::faint_label("Weighted roll for total monster groups in battle (1\u{2013}4):"));
            ui.add_space(4.0);
            let sum: u32 = cond.iter().map(|&w| w as u32).sum::<u32>().max(1);
            egui::Grid::new(("enc_gc_grid", salt)).num_columns(3).spacing([8.0, 4.0]).show(ui, |ui| {
                for (i, label) in [(0usize, "1 group (solo)"), (1, "2 groups"), (2, "3 groups"), (3, "4 groups")] {
                    ui.label(label);
                    let mut v = cond[i] as i64;
                    if ui.add(egui::DragValue::new(&mut v).range(0..=255).speed(0.1)).changed() {
                        cond[i] = v as u8;
                        if *cond == [0, 0, 0, 0] {
                            cond[i] = 1;
                        }
                        changed = true;
                    }
                    let pct = (cond[i] as u32 * 100 + sum / 2) / sum;
                    ui.label(theme::faint_label(format!("{pct}%")));
                    ui.end_row();
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(theme::faint_label("Presets:"));
                for (lbl, preset) in [("Solo", [1, 0, 0, 0]), ("2 grps", [0, 1, 0, 0]), ("1\u{2013}2", [1, 1, 0, 0]), ("1\u{2013}3", [1, 1, 1, 0])] {
                    if crate::ui::widgets::btn_small(ui, &lbl).clicked() {
                        *cond = preset;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// Searchable list of every monster group; sets `prop` to the chosen id.
fn swap_picker(app: &mut crate::app::ViewerApp, ui: &mut egui::Ui, prop: &mut Prop, salt: &str) -> bool {
    let mut changed = false;
    let filter_id = ui.make_persistent_id(("enc_swap_filter", salt));
    let open_id = ui.make_persistent_id(("enc_swap_open", salt));
    let mut filter: String = ui.data_mut(|d| d.get_temp(filter_id).unwrap_or_default());
    let was_open: bool = ui.data_mut(|d| d.get_temp(open_id).unwrap_or(false));
    let mut is_open = false;

    egui::ComboBox::from_id_salt(("enc_swap", salt))
        .selected_text("Swap\u{2026}")
        .width(84.0)
        .truncate()
        .height(340.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            const POPUP_W: f32 = 280.0;
            is_open = true;
            ui.set_width(POPUP_W);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            let search_resp = ui.add(
                egui::TextEdit::singleline(&mut filter)
                    .hint_text("Type monster name or group id\u{2026}")
                    .desired_width(POPUP_W),
            );
            if !was_open {
                search_resp.request_focus();
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                ui.close();
            }
            let raw_groups: Option<Vec<(i64, Vec<Slot>)>> = store().map(|st| {
                st.rows
                    .iter()
                    .map(|r| {
                        let slots = st.overrides.get(&r.id).map(|g| g.slots.clone()).unwrap_or_else(|| r.slots.clone());
                        (r.id as i64, slots)
                    })
                    .collect()
            });
            let needle = filter.trim().to_lowercase();
            let labels: Vec<(i64, String)> = std::iter::once((NONE, "none (no monsters)".to_string()))
                .chain(raw_groups.into_iter().flatten().map(|(id, slots)| {
                    (id, group_monsters_summary(&app.panels.monsters, slots.iter().map(|s| s.monster)))
                }))
                .filter(|(id, l)| needle.is_empty() || l.to_lowercase().contains(&needle) || id.to_string().contains(&needle))
                .collect();
            if search_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                && let Some((id, _)) = labels.first() {
                    prop.value = *id;
                    changed = true;
                    ui.close();
                }
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .auto_shrink([false, false])
                .show_rows(ui, 22.0, labels.len(), |ui, range| {
                    ui.set_width(ui.available_width());
                    for i in range {
                        let (id, label) = &labels[i];
                        if ui
                            .add(egui::Button::selectable(*id == prop.value, label).truncate())
                            .on_hover_text(format!("{label}\ngroup {id}"))
                            .clicked()
                        {
                            prop.value = *id;
                            changed = true;
                            ui.close();
                        }
                    }
                });
        });

    if was_open && !is_open {
        filter.clear();
    }
    ui.data_mut(|d| {
        d.insert_temp(filter_id, filter);
        d.insert_temp(open_id, is_open);
    });
    changed
}

/// Searchable monster list (`gamecmn/enemy_base` rows with 2D sprite preview).
fn monster_picker(app: &mut crate::app::ViewerApp, ui: &mut egui::Ui, monster: &mut u32, salt: &str, width: f32) -> bool {
    let mut changed = false;
    let filter_id = ui.make_persistent_id(("enc_mon_filter", salt));
    let open_id = ui.make_persistent_id(("enc_mon_open", salt));
    let mut filter: String = ui.data_mut(|d| d.get_temp(filter_id).unwrap_or_default());
    let was_open: bool = ui.data_mut(|d| d.get_temp(open_id).unwrap_or(false));
    let mut is_open = false;

    egui::ComboBox::from_id_salt(("enc_mon", salt))
        .selected_text(display_monster_name(&app.panels.monsters, *monster))
        .width(width)
        .truncate()
        .height(340.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            const POPUP_W: f32 = 310.0;
            is_open = true;
            ui.set_width(POPUP_W);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            let search_resp = ui.add(
                egui::TextEdit::singleline(&mut filter)
                    .hint_text("Type to search monster or #id\u{2026}")
                    .desired_width(POPUP_W),
            );
            if !was_open {
                search_resp.request_focus();
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                ui.close();
            }
            let needle = filter.trim().to_lowercase();
            let id_needle = needle.strip_prefix('#').unwrap_or(&needle);
            let mut entries = app.panels.monsters.picker_entries();
            if entries.is_empty() {
                entries = super::editor::monster_list()
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| !e.name.is_empty())
                    .map(|(i, e)| super::monsters::MonsterEntry {
                        row: i,
                        name: e.name.clone(),
                        model: e.model.clone(),
                        family: "",
                        level: 0,
                    })
                    .collect();
            }
            let hits: Vec<super::monsters::MonsterEntry> = entries
                .into_iter()
                .filter(|e| {
                    needle.is_empty()
                        || e.name.to_lowercase().contains(&needle)
                        || e.model.to_lowercase().contains(&needle)
                        || e.family.to_lowercase().contains(&needle)
                        || (!id_needle.is_empty() && e.row.to_string().contains(id_needle))
                })
                .collect();
            if search_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                && let Some(first) = hits.first() {
                    *monster = first.row as u32;
                    changed = true;
                    ui.close();
                }
            let ctx = ui.ctx().clone();
            let root = app.dirs.root.clone();
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .auto_shrink([false, false])
                .show_rows(ui, 32.0, hits.len(), |ui, range| {
                    ui.set_width(ui.available_width());
                    for idx in range {
                        let entry = &hits[idx];
                        let tex = app.panels.monsters.monster_thumb(&ctx, &root, entry.row);
                        ui.horizontal(|ui| {
                            ui.set_width(ui.available_width());
                            super::monsters::draw_thumb(ui, tex.as_ref(), 26.0);
                            let mut job = egui::text::LayoutJob::default();
                            job.append(
                                &entry.name,
                                0.0,
                                egui::TextFormat::simple(egui::FontId::proportional(12.5), theme::TEXT),
                            );
                            let meta = if entry.level > 0 && !entry.family.is_empty() {
                                format!("  Lv.{} \u{b7} {} \u{b7} #{}", entry.level, entry.family, entry.row)
                            } else if entry.level > 0 {
                                format!("  Lv.{} \u{b7} #{}", entry.level, entry.row)
                            } else {
                                format!("  #{}", entry.row)
                            };
                            job.append(
                                &meta,
                                0.0,
                                egui::TextFormat::simple(egui::FontId::proportional(11.0), theme::TEXT_FAINT),
                            );
                            let full_label = format!("{}{meta}", entry.name);
                            ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                                if ui
                                    .add(egui::Button::selectable(entry.row as u32 == *monster, job).truncate())
                                    .on_hover_text(full_label)
                                    .clicked()
                                {
                                    *monster = entry.row as u32;
                                    changed = true;
                                    ui.close();
                                }
                            });
                        });
                    }
                });
        });

    if was_open && !is_open {
        filter.clear();
    }
    ui.data_mut(|d| {
        d.insert_temp(filter_id, filter);
        d.insert_temp(open_id, is_open);
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn companion_parses_both_encounters_and_override_formats() {
        let from_encounters = serde_json::json!({"monster": 525, "bytes": [2, 3, 4]});
        assert_eq!(companion_from(&from_encounters), Companion { monster: 525, min: 2, max: 3, weight: 4 });

        let from_override = serde_json::json!({"monster": 644, "min": 1, "max": 2, "weight": 5});
        assert_eq!(companion_from(&from_override), Companion { monster: 644, min: 1, max: 2, weight: 5 });
    }

    #[test]
    fn group_count_labels_summarize_weights() {
        assert_eq!(group_count_label([1, 0, 0, 0]), "Solo");
        assert_eq!(group_count_label([0, 2, 0, 0]), "2 groups");
        assert_eq!(group_count_label([1, 1, 0, 0]), "1\u{2013}2 grps");
        assert_eq!(group_count_label([1, 2, 3, 4]), "1\u{2013}4 grps");
        assert_eq!(group_count_label([0, 1, 0, 1]), "2/4 grps");
        assert_eq!(group_count_label([0, 0, 0, 0]), "skip (0)");
    }

    #[test]
    fn parse_overrides_accepts_legacy_array_and_object_formats() {
        let retail_comp = vec![Companion { monster: 644, min: 1, max: 1, weight: 1 }];
        let rows = vec![
            EncRow {
                id: 100,
                slots: vec![Slot { monster: 3, min: 1, max: 2, cond: [1, 0, 0, 0], weight: 1 }],
                companions: retail_comp.clone(),
                records: 1,
                levels: vec![],
                free: false,
            },
            EncRow {
                id: 200,
                slots: vec![],
                companions: vec![],
                records: 0,
                levels: vec![],
                free: true,
            },
        ];
        let by_id: HashMap<u32, usize> = rows.iter().enumerate().map(|(i, r)| (r.id, i)).collect();
        let doc = serde_json::json!({
            "format": "DQXI_ENCOUNTER_EDITS",
            "rows": {
                "100": [{"monster": 525, "min": 1, "max": 3, "cond": [0, 1, 0, 0], "weight": 2}],
                "200": {
                    "slots": [{"monster": 245, "min": 2, "max": 4, "cond": [1, 1, 0, 0], "weight": 3}],
                    "companions": [{"monster": 525, "min": 1, "max": 2, "weight": 4}]
                }
            }
        });
        let parsed = parse_overrides(&doc, &rows, &by_id);
        let g100 = parsed.get(&100).expect("row 100");
        assert_eq!(g100.slots, vec![Slot { monster: 525, min: 1, max: 3, cond: [0, 1, 0, 0], weight: 2 }]);
        assert_eq!(g100.companions, retail_comp);

        let g200 = parsed.get(&200).expect("row 200");
        assert_eq!(g200.slots, vec![Slot { monster: 245, min: 2, max: 4, cond: [1, 1, 0, 0], weight: 3 }]);
        assert_eq!(g200.companions, vec![Companion { monster: 525, min: 1, max: 2, weight: 4 }]);
    }

    #[test]
    fn rebalance_weights_sets_exact_percent_and_sums_to_100() {
        let mut w = vec![2, 3, 2, 3];
        rebalance_weights_to_100(&mut w, 0, 50);
        assert_eq!(w[0], 50);
        assert_eq!(w.iter().map(|&x| x as u32).sum::<u32>(), 100);

        rebalance_weights_to_100(&mut w, 0, 0);
        assert_eq!(w[0], 0);
        assert_eq!(w.iter().map(|&x| x as u32).sum::<u32>(), 100);

        rebalance_weights_to_100(&mut w, 0, 100);
        assert_eq!(w, vec![100, 0, 0, 0]);

        let mut from_zero = vec![100, 0, 0];
        rebalance_weights_to_100(&mut from_zero, 0, 40);
        assert_eq!(from_zero, vec![40, 30, 30]);

        let mut single = vec![5];
        rebalance_weights_to_100(&mut single, 0, 0);
        assert_eq!(single, vec![0]);
        rebalance_weights_to_100(&mut single, 0, 50);
        assert_eq!(single, vec![100]);
    }
}
