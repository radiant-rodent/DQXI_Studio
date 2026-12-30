//! Level editor MVP: load a decoded map, view its environment mesh, inspect
//! placement records, edit transforms, undo/redo, and export a patched BXON.

use dqxi_formats::paths::Shown;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::app::{paint_mesh_viewport_scene, Instances, ViewerApp};
use crate::math::{Mat4, Vec3};
use crate::render::camera::Camera;
use crate::render::gpu::RenderOptions;
use crate::render::mesh::Mesh;
use crate::theme;
use crate::utils::{human_count, human_size};

#[path = "play_spot.rs"]
pub mod play_spot;
#[path = "level_tools.rs"]
pub(crate) mod level_tools;
#[path = "level_map.rs"]
pub(crate) mod level_map;
#[path = "level_events.rs"]
pub(crate) mod level_events;
#[path = "level_card.rs"]
pub(crate) mod level_card;
#[path = "actor_anim.rs"]
pub(crate) mod actor_anim;
#[path = "collision_edit.rs"]
pub(crate) mod collision_edit;
#[path = "light_edit.rs"]
pub(crate) mod light_edit;
#[path = "mat_edit.rs"]
pub(crate) mod mat_edit;

#[derive(Clone, Debug, Deserialize, Serialize, Default)]
pub struct FieldOffsets {
    #[serde(default)]
    pub position: [String; 3],
    #[serde(default)]
    pub position_shadow: [String; 3],
    #[serde(default)]
    pub scale: [String; 3],
    #[serde(default)]
    pub rotation: [String; 3],
}

/// The level an exit leads to, by its destination map id.
fn exit_dest(obj: &SceneObject) -> Option<String> {
    map_name(obj.props.iter().find(|p| p.name == "destination map")?.value)
}

/// Level name of every map id: the game's rows, then the levels added with their own id (data/new_ids.rs).
fn all_maps() -> Vec<String> {
    let mut list = MAPS.get().cloned().unwrap_or_default();
    for m in &crate::data::new_ids::current().maps {
        let i = m.id as usize;
        if list.len() <= i {
            list.resize(i + 1, String::new());
        }
        list[i] = m.name.clone();
    }
    list
}

/// Moves, deleted flags, vertex deltas and added meshes of the collision editor (one undo step).
type CollisionState = collision_edit::CollisionSnapshot;

/// A model drawn at the actors that use it, loaded in the background.
enum ModelState {
    Loading,
    Ready(Arc<Mesh>),
    Failed,
}

/// What an actor's entity id means, from `game_assets/maps/entity_models.json` (tools/entity_table.py).
#[derive(Clone, Debug, Default)]
pub struct Entity {
    pub model: String,
    pub name: String,
    pub jp: String,
}

static ENTITIES: crate::data::reload_cell::ReloadCell<Vec<Entity>> = crate::data::reload_cell::ReloadCell::new();
/// Region of every level (low byte of its level_map row) and each region's actor id -> model table
/// (param/region/r<region+1>/npc_list: id = row, word 7 = index into res_model3d's name list).
static LEVEL_REGIONS: crate::data::reload_cell::ReloadCell<std::collections::HashMap<String, i32>> = crate::data::reload_cell::ReloadCell::new();
static NPC_TABLES: crate::data::reload_cell::ReloadCell<std::collections::HashMap<i32, Vec<Entity>>> = crate::data::reload_cell::ReloadCell::new();
/// Rows of fieldcmn/fixed_drop_param: (item id, count). A gimmick record's drop row points here (docs/reference/GIMMICK_DECOMP.md).
static FIXED_DROPS: crate::data::reload_cell::ReloadCell<Vec<(u32, u32)>> = crate::data::reload_cell::ReloadCell::new();
static ITEM_NAMES: std::sync::RwLock<Option<std::collections::HashMap<u32, String>>> = std::sync::RwLock::new(None);

/// Forgets the item-name cache (after a game version switch).
pub(crate) fn reset_item_names() {
    if let Ok(mut g) = ITEM_NAMES.write() {
        *g = None;
    }
}
/// Region of the open level (-1 = unknown), set every frame.
static CUR_REGION: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
thread_local! {
    /// level open in the editor; object labels look up character names through it
    static CUR_LEVEL: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}
/// `game_assets/maps/npc_talks.json` (tools/npc_talk.py): what every region character says, and the events
/// the area scripts start for them.
static NPC_TALKS: crate::data::reload_cell::ReloadCell<serde_json::Value> = crate::data::reload_cell::ReloadCell::new();
/// Level name of every map id (row of syscmn/level_map.json), from the same file.
static MAPS: crate::data::reload_cell::ReloadCell<Vec<String>> = crate::data::reload_cell::ReloadCell::new();

/// Readable name of a level (`game_assets/maps/level_labels.json`, tools/level_labels.py).
#[derive(Clone, Debug, Default)]
pub struct LevelLabel {
    pub title: String,
    /// Project dock folder, "b011 · Cobblestone"
    pub group: String,
    /// "3D room, 5 talking NPCs, 1 exit"
    pub summary: String,
    pub details: Vec<String>,
    /// level whose background mesh this level shows (itself, a sibling variant, or none)
    pub geometry: Option<String>,
    /// no objects and no 3D room: nothing to see or edit
    pub empty: bool,
    /// actor entity id -> the character's name (speaker of its talk), from tools/level_labels.py
    pub actor_names: std::collections::HashMap<u32, String>,
    /// actor entity id -> the first thing it says, for the many characters the game gives no name
    pub actor_lines: std::collections::HashMap<u32, String>,
}

static LEVEL_LABELS: crate::data::reload_cell::ReloadCell<std::collections::HashMap<String, LevelLabel>> = crate::data::reload_cell::ReloadCell::new();

/// After a level got another room.
fn reload_labels(root: &Path) {
    LEVEL_LABELS.clear();
    load_labels(root);
}

pub(crate) fn load_labels(root: &Path) -> &'static std::collections::HashMap<String, LevelLabel> {
    LEVEL_LABELS.get_or_init(|| {
        let doc = std::fs::read_to_string(root.join("game_assets/maps/level_labels.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        let Some(levels) = doc.as_ref().and_then(|d| d.get("levels")).and_then(|v| v.as_object()) else {
            return Default::default();
        };
        let rooms = dqxi_formats::level_write::Rooms::read(root);
        let s = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        // two towns the game's list of place names leaves out; their people say where they live
        let named = |group: String| [("b017", "Lonalulu"), ("b020", "Angri-La")].iter().fold(group, |g, (code, name)| g.replace(&format!("unnamed area {code}"), name));
        levels
            .iter()
            .map(|(id, v)| {
                let geometry = rooms.of(id);
                // lists made before 2026-12-29 name the level of the 2D map as the 3D room
                let mut summary = s(v, "summary");
                if geometry.is_none() && let Some(rest) = summary.strip_prefix("room of ") {
                    let rest = rest.split_once(", ").map_or(String::new(), |(_, r)| format!(", {r}"));
                    summary = format!("no 3D room{rest}");
                }
                (
                    id.clone(),
                    LevelLabel {
                        title: s(v, "title"),
                        group: named(s(v, "group")),
                        summary,
                        details: v
                            .get("details")
                            .and_then(|d| d.as_array())
                            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
                            .unwrap_or_default(),
                        geometry,
                        empty: v.get("empty").and_then(|e| e.as_bool()).unwrap_or(false),
                        actor_names: id_map(v, "actor_names"),
                        actor_lines: id_map(v, "actor_lines"),
                    },
                )
            })
            .collect()
    })
}

/// Other records of the same character on this map across story level groups. The game keeps one record per story
/// state, each in its own level group (top byte of key 60) that the area script switches on and off
/// (SetLevelGroupEnable, docs/reference/CUSTOM_ROOM.md). Showing all copies (both at the same spot and elsewhere on the map)
/// ensures the user knows moving one copy only affects its own story phase.
fn copies_section(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let panel = &app.panels.editor;
    let (Some(sel), Some(scene)) = (panel.selected_object, panel.scene.as_ref()) else { return };
    let Some(obj) = scene.objects.get(sel) else { return };
    let prop = |o: &SceneObject, n: &str| o.props.iter().find(|p| p.name == n).map(|p| p.value);
    let Some(id) = prop(obj, "entity id") else { return };
    let group = |o: &SceneObject| prop(o, "key 60").map(|v| (v >> 24) & 0xFF);
    let near = |o: &SceneObject| (o.position[0] - obj.position[0]).hypot(o.position[2] - obj.position[2]) < 1.0;
    let layer_filter = panel.layer_filter;
    let copies: Vec<(usize, Option<i64>, bool)> = scene
        .objects
        .iter()
        .enumerate()
        .filter(|(i, o)| {
            *i != sel
                && !o.deleted
                && o.kind == "actor"
                && prop(o, "entity id") == Some(id)
                && (layer_filter.is_none() || actor_layer(o).map_or(true, |m| m & layer_filter.unwrap_or(3) != 0))
        })
        .map(|(i, o)| (i, group(o), near(o)))
        .collect();
    if copies.is_empty() {
        return;
    }
    let own_group = group(obj).map(|g| g.to_string()).unwrap_or_else(|| "?".into());
    let near_only: Vec<usize> = copies.iter().filter(|(_, _, is_near)| *is_near).map(|(i, _, _)| *i).collect();
    let move_targets: Vec<usize> = if !near_only.is_empty() { near_only.clone() } else { copies.iter().map(|(i, _, _)| *i).collect() };
    let all_selected = move_targets.iter().all(|i| panel.multi.contains(i));
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(0x2b, 0x26, 0x1a))
        .stroke(egui::Stroke::new(1.0, theme::ACCENT_DIM))
        .inner_margin(egui::Margin::same(6))
        .corner_radius(4.0)
        .show(ui, |ui| {
            let mut groups: Vec<String> = Vec::new();
            for (_, g, _) in &copies {
                let s = g.map(|g| g.to_string()).unwrap_or_else(|| "?".into());
                if !groups.contains(&s) {
                    groups.push(s);
                }
            }
            ui.label(egui::RichText::new(format!(
                "Story phase: Group {own_group}  ({} copies of this NPC on this map)",
                copies.len() + 1
            )).color(theme::WARN).strong());
            ui.label(theme::faint_label(format!(
                "Edits here only affect Group {own_group}. In other story phases, the game uses the copies in Group {} instead.",
                groups.join(", ")
            )));
            let mut select: Option<(usize, Option<i64>)> = None;
            let mut together = false;
            ui.horizontal_wrapped(|ui| {
                for (i, g, is_near) in &copies {
                    let lbl = match g {
                        Some(g) if *is_near => format!("Group {g} (here)"),
                        Some(g) => format!("Group {g}"),
                        None => "Other copy".into(),
                    };
                    if crate::ui::widgets::btn_small(ui, &lbl).on_hover_text("Switch to and focus this story phase's copy").clicked() {
                        select = Some((*i, *g));
                    }
                }
                let btn_label = if !near_only.is_empty() {
                    "Move same-spot copies together"
                } else {
                    "Move all story copies together"
                };
                if ui
                    .add_enabled(!all_selected, egui::Button::new(btn_label))
                    .on_hover_text("Adds the other copies to the selection so a Move drag shifts them together")
                    .clicked()
                {
                    together = true;
                }
            });
            let panel = &mut app.panels.editor;
            if let Some((i, g)) = select {
                if panel.group_filter.is_some() {
                    panel.group_filter = g;
                }
                panel.selected_object = Some(i);
                panel.multi.clear();
                panel.tree_scroll = true;
                panel.pending_focus = true;
            }
            if together {
                for i in &move_targets {
                    if !panel.multi.contains(i) {
                        panel.multi.push(*i);
                    }
                }
                if !panel.multi.contains(&sel) {
                    panel.multi.push(sel);
                }
            }
        });
    ui.add_space(4.0);
}

/// Level name of a map id (row of syscmn/level_map).
pub fn map_name(id: i64) -> Option<String> {
    let i = usize::try_from(id).ok()?;
    MAPS.get()
        .and_then(|m| m.get(i))
        .filter(|n| !n.is_empty())
        .cloned()
        .or_else(|| crate::data::new_ids::current().map_by_id(i as u32).map(|m| m.name.clone()))
}

/// Label of a level, once `ensure_maps` / the editor has loaded the table.
/// Readable name of an actor (by entity id) in the level that is open, if the game names it.
pub fn open_level_actor_name(id: u32) -> Option<String> {
    let label = CUR_LEVEL.with(|c| level_label(&c.borrow()));
    label.and_then(|l| l.actor_names.get(&id).cloned())
}

/// What an unnamed actor of the open level says first, quoted: "“Welcome to Gallopolis! …”".
/// Only for tooltips: a line of dialogue is not a name.
pub fn open_level_actor_line(id: u32) -> Option<String> {
    let label = CUR_LEVEL.with(|c| level_label(&c.borrow()));
    label.and_then(|l| l.actor_lines.get(&id)).map(|t| format!("\u{201c}{t}\u{201d}"))
}

/// `{"27": "text", ...}` of a level_labels.json entry as id -> text.
fn id_map(v: &serde_json::Value, key: &str) -> std::collections::HashMap<u32, String> {
    v.get(key)
        .and_then(|a| a.as_object())
        .map(|o| o.iter().filter_map(|(k, n)| Some((k.parse().ok()?, n.as_str()?.to_string()))).collect())
        .unwrap_or_default()
}

thread_local! {
    /// (level, object index -> what a placement box sits on), rebuilt when another level opens
    static BOX_NEAR: std::cell::RefCell<(String, std::collections::HashMap<usize, String>)> =
        std::cell::RefCell::new((String::new(), std::collections::HashMap::new()));
}

/// Placement boxes (68-byte records, purpose not decoded) are named by the object they overlap:
/// about half sit on an exit, a fifth on an actor. Done once per level.
fn update_box_near(scene: &Scene) {
    if BOX_NEAR.with(|b| b.borrow().0 == scene.id) {
        return;
    }
    let mut near = std::collections::HashMap::new();
    for (i, b) in scene.objects.iter().enumerate() {
        if b.kind != "placement" {
            continue;
        }
        let reach = b.scale.iter().fold(0.0f32, |m, v| m.max(v.abs())) + 1.0;
        let dist = |o: &SceneObject| {
            let d = [o.position[0] - b.position[0], o.position[1] - b.position[1], o.position[2] - b.position[2]];
            (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
        };
        let best = scene
            .objects
            .iter()
            .enumerate()
            .filter(|(_, o)| o.kind != "placement" && o.kind != "transform" && !o.deleted)
            .map(|(j, o)| (j, dist(o)))
            .filter(|(_, d)| *d <= reach)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((j, _)) = best {
            near.insert(i, object_label(j, &scene.objects[j]));
        }
    }
    BOX_NEAR.with(|b| *b.borrow_mut() = (scene.id.clone(), near));
}

pub fn level_label(map: &str) -> Option<&'static LevelLabel> {
    LEVEL_LABELS.get()?.get(map)
}

impl LevelLabel {
    /// "Faris, Abu": the named characters standing in the level ("" when none).
    pub fn characters_line(&self) -> String {
        let mut names: Vec<&str> = self.actor_names.values().map(|s| s.as_str()).collect();
        names.sort();
        names.dedup();
        match names.len() {
            0..=4 => names.join(", "),
            n => format!("{} +{}", names[..3].join(", "), n - 3),
        }
    }
}

/// Own characters look like the ones they were made from.
pub(super) fn own_looks(root: &Path) {
    let own = super::shopkeeper::read(root);
    let Some(tables) = NPC_TABLES.get().filter(|_| !own.is_empty()) else { return };
    let mut tables = tables.clone();
    for o in own {
        let rows = tables.entry(o.region - 1).or_default();
        if let (Ok(id), Some(like)) = (usize::try_from(o.id), usize::try_from(o.like).ok().and_then(|l| rows.get(l)).cloned())
            && let Some(row) = rows.get_mut(id)
        {
            *row = like;
        }
    }
    NPC_TABLES.clear();
    let _ = NPC_TABLES.set(tables);
}

/// The character has a model of its own in the area's list (r001 = 1).
pub(super) fn has_look(region: i32, id: i64) -> bool {
    let entity = || NPC_TABLES.get()?.get(&(region - 1))?.get(usize::try_from(id).ok()?);
    entity().is_some_and(|e| !e.model.is_empty())
}

/// The game gives the character something to say.
pub(super) fn has_talk(region: i32, id: i64) -> bool {
    NPC_TALKS.get().is_some_and(|t| t["regions"][region.to_string()]["characters"].get(id.to_string()).is_some())
}

/// Number of the open level's area (r001 = 1).
pub(super) fn open_region() -> Option<i32> {
    let r = CUR_REGION.load(std::sync::atomic::Ordering::Relaxed);
    (r >= 0).then_some(r + 1)
}

/// Which character of the area an actor is.
pub(super) fn person(o: &SceneObject) -> Option<i64> {
    if o.kind != "actor" {
        return None;
    }
    o.props.iter().find(|p| p.name == "entity id").map(|p| p.value)
}

pub(crate) fn load_entities(root: &Path) {
    super::loot_ui::ensure_loaded(root);
    super::encounters_ui::ensure_loaded(root);
    if ENTITIES.get().is_some() {
        return;
    }
    let doc = std::fs::read_to_string(root.join("game_assets/maps/entity_models.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let maps: Vec<String> = doc
        .as_ref()
        .and_then(|v| v.get("maps"))
        .and_then(|v| v.as_array())
        .map(|a| a.iter().map(|m| m.as_str().unwrap_or("").to_string()).collect())
        .unwrap_or_default();
    // the list is sized from the file, so it ends in empty names: trim them, its length is then the map count
    let mut maps = maps;
    while maps.last().is_some_and(|m| m.is_empty()) {
        maps.pop();
    }
    let _ = MAPS.set(maps);
    crate::data::new_ids::set_root(root);
    let regions: std::collections::HashMap<String, i32> = doc
        .as_ref()
        .and_then(|v| v.get("level_regions"))
        .and_then(|v| v.as_object())
        .map(|o| o.iter().filter_map(|(k, v)| v.as_i64().map(|n| (k.clone(), n as i32))).collect())
        .unwrap_or_default();
    let _ = LEVEL_REGIONS.set(regions);
    let tables: std::collections::HashMap<i32, Vec<Entity>> = doc
        .as_ref()
        .and_then(|v| v.get("npc_tables"))
        .and_then(|v| v.as_object())
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| {
                    let rows = v
                        .as_array()?
                        .iter()
                        .map(|m| {
                            let model = m.as_str().unwrap_or("").to_string();
                            Entity { name: model.clone(), model, jp: String::new() }
                        })
                        .collect();
                    Some((k.parse().ok()?, rows))
                })
                .collect()
        })
        .unwrap_or_default();
    let _ = NPC_TABLES.set(tables);
    own_looks(root);
    let drops: Vec<(u32, u32)> = doc
        .as_ref()
        .and_then(|v| v.get("fixed_drops"))
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .map(|r| {
                    let r = r.as_array();
                    let get = |i: usize| r.and_then(|r| r.get(i)).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                    (get(0), get(1))
                })
                .collect()
        })
        .unwrap_or_default();
    let _ = FIXED_DROPS.set(drops);
    let talks = std::fs::read_to_string(root.join("game_assets/maps/npc_talks.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .unwrap_or(serde_json::Value::Null);
    let _ = NPC_TALKS.set(talks);
    let items: std::collections::HashMap<u32, String> = std::fs::read_to_string(root.join("game_assets/maps/item_names.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .map(|o| o.into_iter().filter_map(|(k, v)| Some((k.parse().ok()?, v.as_str()?.to_string()))).collect())
        .unwrap_or_default();
    if let Ok(mut g) = ITEM_NAMES.write()
        && g.is_none() {
            *g = Some(items);
        }
    let list = doc
        .and_then(|v| v.get("monsters").cloned())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    let list = list
        .iter()
        .map(|m| {
            let raw_jp = m.get("jp").and_then(|v| v.as_str()).unwrap_or("");
            let cleaned_jp = clean_entity_name(raw_jp);
            let fallback_name = m.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let name = if !cleaned_jp.is_empty() && !has_cjk(&cleaned_jp) {
                cleaned_jp
            } else {
                fallback_name
            };
            Entity {
                model: m.get("model").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                name,
                jp: raw_jp.to_string(),
            }
        })
        .collect();
    let _ = ENTITIES.set(list);
}

fn clean_entity_name(raw: &str) -> String {
    raw.trim_start_matches('\u{e008}')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| ('\u{3000}'..='\u{9FFF}').contains(&c) || ('\u{FF00}'..='\u{FFEF}').contains(&c))
}

/// Every gamecmn/enemy_base row (index = row), for monster pickers.
pub fn monster_list() -> &'static [Entity] {
    ENTITIES.get().map(|v| v.as_slice()).unwrap_or(&[])
}

/// Name of a gamecmn/enemy_base row ("Slime"); "monster N" when the row has no name.
pub fn monster_name(row: u32) -> String {
    if let Some(m) = crate::data::new_ids::current().monsters.iter().find(|m| m.row == row as usize && !m.name.is_empty()) {
        return m.name.clone();
    }
    ENTITIES
        .get()
        .and_then(|l| l.get(row as usize))
        .filter(|e| !e.name.is_empty())
        .map(|e| e.name.clone())
        .unwrap_or_else(|| format!("monster {row}"))
}

pub(super) fn monster_items() -> Vec<(i64, String, String)> {
    let mut out: Vec<(i64, String, String)> = Vec::new();
    let reg = crate::data::new_ids::current();
    for m in &reg.monsters {
        let lbl = if m.name.is_empty() { format!("New monster #{}", m.row) } else { format!("{} (new)", m.name) };
        out.push((m.row as i64, lbl, format!("enemy_base row #{} (new)", m.row)));
    }
    if let Some(list) = ENTITIES.get() {
        for (row, e) in list.iter().enumerate() {
            if e.name.is_empty() {
                continue;
            }
            out.push((row as i64, e.name.clone(), format!("enemy_base row #{row} · {}", e.model)));
        }
    }
    out
}

pub fn item_name(item: u32) -> String {
    ITEM_NAMES.read().ok().and_then(|g| g.as_ref().and_then(|m| m.get(&item)).cloned()).unwrap_or_else(|| format!("item {item}"))
}

/// Re-read game_assets/maps/item_names.json (after the Items panel saved renamed or new items; tools/item_catalog.py).
pub fn reload_item_names(root: &std::path::Path) {
    let items: std::collections::HashMap<u32, String> = std::fs::read_to_string(root.join("game_assets/maps/item_names.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .map(|o| o.into_iter().filter_map(|(k, v)| Some((k.parse().ok()?, v.as_str()?.to_string()))).collect())
        .unwrap_or_default();
    if let Ok(mut g) = ITEM_NAMES.write() {
        *g = Some(items);
    }
}

/// What a drop row gives: fixed_drop_param row -> live item/gold/coins summary.
pub fn drop_contents(row: i64) -> Option<String> {
    if let Some(s) = super::loot_ui::describe_fixed_row(row) {
        return Some(s);
    }
    if row == 0xFFFF {
        return Some("nothing".into());
    }
    let (item, count) = *FIXED_DROPS.get()?.get(usize::try_from(row).ok()?)?;
    if item == 0xFFFF {
        return Some("no item (gold or empty row)".into());
    }
    Some(format!("{} x{count}", item_name(item)))
}

/// What a gimmick (chest / pot / drawer / dresser / sparkly spot / bookshelf) gives.
fn gimmick_contents(obj: &SceneObject) -> Option<String> {
    if let Some(row) = obj.props.iter().find(|p| p.name == "spirit row") {
        return Some(format!("a Tockle appears here (spirit row {})", row.value));
    }
    if let Some(row) = obj.props.iter().find(|p| p.name == "glitter row") {
        if let Some(s) = super::loot_ui::describe_glitter_row(row.value) {
            return Some(s);
        }
        return Some(match obj.props.iter().find(|p| p.name == "glitter item").map(|p| p.value).filter(|v| *v != 0xFFFF) {
            Some(item) => format!("{} (glitter row {})", item_name(item as u32), row.value),
            None => format!("random materials of the area (glitter row {})", row.value),
        });
    }
    if let Some(sign) = obj.props.iter().find(|p| p.name == "sign id") {
        return Some(if sign.value == 255 {
            "empty sign (default message)".into()
        } else {
            format!("sign text #{}", sign.value)
        });
    }
    if let Some(book) = obj.props.iter().find(|p| p.name == "book item") {
        return Some(super::loot_ui::describe_book_item(book.value));
    }
    drop_contents(obj.props.iter().find(|p| p.name == "drop row")?.value)
}

/// What kind of thing a silent, nameless actor of the open level is, from its model file:
/// "Person", "Animal", "Monster". None when the region table has no model for the id.
pub fn open_level_actor_kind(id: u32) -> Option<&'static str> {
    let region = CUR_REGION.load(std::sync::atomic::Ordering::Relaxed);
    let model = &NPC_TABLES.get()?.get(&region)?.get(id as usize)?.model;
    Some(match model.get(..3)? {
        "cha" => "Person",
        "ani" => "Animal",
        p if p.starts_with('m') && p[1..].chars().all(|c| c.is_ascii_digit()) => "Monster",
        _ => "Figure",
    })
}

/// The model an actor shows in the game: its id is a row of the level's region table (see `NPC_TABLES`).
fn monster_of(obj: &SceneObject) -> Option<&'static Entity> {
    let id = obj.props.iter().find(|p| p.name == "entity id")?.value;
    let region = CUR_REGION.load(std::sync::atomic::Ordering::Relaxed);
    let e = NPC_TABLES.get()?.get(&region)?.get(id as usize)?;
    if e.model.is_empty() {
        None
    } else {
        Some(e)
    }
}

/// A tagged game string the way the player reads it: ruby kept as the base text, line breaks and pages as breaks.
fn readable(tagged: &str) -> String {
    use crate::data::dialogues::{pieces, Piece};
    let Ok(list) = pieces(tagged) else { return tagged.to_string() };
    let mut out = String::new();
    for piece in list {
        match piece {
            Piece::Text(c) => out.push(c),
            Piece::Var(_) => out.push('\u{ff0a}'),
            Piece::Cr | Piece::Newline => {
                // `{CR}` is usually followed by a real newline: one break, not two
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            Piece::Page => out.push_str("\n\u{2500}\u{2500} next page \u{2500}\u{2500}\n"),
        }
    }
    out.trim().to_string()
}

fn time_names(mask: u64) -> String {
    if mask & 0xF == 0xF || mask == 0 {
        return "any time of day".into();
    }
    let names = ["morning", "daytime", "evening", "night"];
    let list: Vec<&str> = (0..4).filter(|b| mask & (1 << b) != 0).map(|b| names[b]).collect();
    list.join(" / ")
}

/// The Dialogue group of an NPC: every conversation the character can have, with the story condition that
/// selects it, the variants played in turn, and the lines (editable). Also lists events the area script starts
/// for this character instead (docs/reference/DIALOGUE_FORMAT.md).
/// Short name of a story chapter: a conversation's condition group is the chapter's scenario flag
/// (`syscmn/scenario_id_list`, tools/npc_talk.py `scenarios`).
pub(crate) fn chapter_name(talks: &serde_json::Value, group: u64) -> String {
    let c = &talks["scenarios"][group as usize];
    match c["title_en"].as_str().filter(|t| !t.is_empty()) {
        Some(en) => en.to_string(),
        None => c["title"].as_str().filter(|t| !t.is_empty()).map(str::to_owned).unwrap_or_else(|| format!("story flag {group}")),
    }
}

/// Stages a chapter's flag takes, in order, each with the game's own summary of what has just happened.
pub(crate) fn chapter_stages(talks: &serde_json::Value, group: u64) -> Vec<(u64, String)> {
    let mut out: Vec<(u64, String)> = talks["scenarios"][group as usize]["stages"]
        .as_object()
        .map(|o| o.iter().filter_map(|(k, v)| Some((k.parse().ok()?, v["text"].as_str().unwrap_or("").to_string()))).collect())
        .unwrap_or_default();
    out.sort();
    out
}

pub(crate) fn stage_label(stage: u64) -> String {
    match stage {
        0 => "the chapter has begun".to_string(),
        34 => "the chapter is over".to_string(),
        n => format!("stage {n}"),
    }
}

/// The conversation line open in the level view's dialogue window.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TalkFocus {
    /// (region, character id) the lines belong to
    pub(crate) actor: (i32, i64),
    pub(crate) title: String,
    /// (text entry, speaker entry, what follows: 3 = a Yes / No question) of every line of the block
    pub(crate) lines: Vec<(usize, Option<usize>, u64)>,
    pub(crate) index: usize,
    pub(crate) page: usize,
}

/// Page buttons under a talk window preview.
fn page_nav(ui: &mut egui::Ui, page: &mut usize, pages: usize) {
    if pages > 1 {
        *page = (*page).min(pages - 1);
        ui.horizontal(|ui| {
            if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowLeft, *page > 0, "Previous page").clicked() {
                *page -= 1;
            }
            ui.label(theme::faint_label(format!("box {} of {pages}", *page + 1)));
            if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowRight, *page + 1 < pages, "Next page").clicked() {
                *page += 1;
            }
        });
    } else {
        *page = 0;
    }
}

/// The dialogue window over the level view: the focused line in the game's talk window at a readable size, with
/// the text editable right under it.
fn talk_window(app: &mut ViewerApp, ctx: &egui::Context) {
    let Some(mut focus) = app.panels.editor.talk_focus.clone() else { return };
    if !app.panels.editor.talk_overlay || focus.lines.is_empty() {
        return;
    }
    focus.index = focus.index.min(focus.lines.len() - 1);
    let (entry, speaker, kind) = focus.lines[focus.index];
    let Some(mut text) = app.panels.dialogues.line_text(entry) else { return };
    let name = speaker.and_then(|s| app.panels.dialogues.line_text(s)).unwrap_or_default();
    let mut mode2d = app.panels.editor.talk_mode.unwrap_or(app.panels.editor.view2d.on);
    let mut open = true;
    let screen = ctx.content_rect();
    crate::ui::window::AppWindow::floating("level_talk_window", "Dialogue")
        .subtitle(focus.title.clone())
        .width(760.0)
        .placement(crate::ui::window::Placement::At(egui::pos2(screen.center().x - 380.0, screen.bottom() - 330.0)))
        .show(ctx, &mut open, |ui| {
            ui.horizontal(|ui| {
                if crate::ui::icons::icon_text_button(ui, crate::ui::icons::Icon::ArrowLeft, "line", false, None, focus.index > 0, true).clicked() {
                    focus.index -= 1;
                    focus.page = 0;
                }
                ui.label(theme::faint_label(format!("line {} of {}", focus.index + 1, focus.lines.len())));
                if crate::ui::icons::icon_text_button(ui, crate::ui::icons::Icon::ArrowRight, "line", true, None, focus.index + 1 < focus.lines.len(), true).clicked() {
                    focus.index += 1;
                    focus.page = 0;
                }
                ui.separator();
                ui.label(theme::faint_label("window of"));
                if ui.selectable_label(!mode2d, "3D mode").clicked() {
                    mode2d = false;
                }
                if ui.selectable_label(mode2d, "2D mode").clicked() {
                    mode2d = true;
                }
            });
            let shown = crate::ui::talk_preview::show(app, ui, mode2d, &name, &text, focus.page, 720.0, kind == 3);
            page_nav(ui, &mut focus.page, shown.pages);
            if kind == 3 {
                ui.label(egui::RichText::new("This line asks Yes / No. The answer picks the block that plays next (see the Inspector).").color(theme::INFO).size(11.5));
            }
            for note in &shown.notes {
                ui.label(egui::RichText::new(note).color(theme::WARN).size(11.5));
            }
            let before = text.clone();
            ui.add(egui::TextEdit::multiline(&mut text).id_salt("level_talk_edit").desired_rows(3).desired_width(720.0).font(egui::TextStyle::Monospace));
            if text != before {
                app.panels.dialogues.set_line_text(entry, text.clone());
            }
            ui.horizontal(|ui| {
                let original = app.panels.dialogues.original_text(entry);
                if ui.add_enabled(original.as_deref().is_some_and(|o| o != text), egui::Button::new("Revert line")).clicked()
                    && let Some(o) = original {
                        app.panels.dialogues.set_line_text(entry, o);
                    }
                let dirty = app.panels.dialogues.dirty_count();
                if ui.add_enabled(dirty > 0, egui::Button::new(format!("Save dialogue to mod ({dirty})"))).clicked() {
                    let mut panel = std::mem::take(&mut app.panels.dialogues);
                    panel.save_now(app);
                    app.panels.dialogues = panel;
                }
                ui.label(theme::faint_label("a new line = a line break \u{b7} {PAGE} starts a new box \u{b7} {ruby:base|reading} \u{b7} {PLAYER}"));
            });
        });
    // the 3D / 2D switch here only changes which window is previewed while the view itself stays as it is
    app.panels.editor.talk_mode = (mode2d != app.panels.editor.view2d.on).then_some(mode2d);
    if !open {
        app.panels.editor.talk_overlay = false;
    }
    if app.panels.editor.talk_focus.is_some() {
        app.panels.editor.talk_focus = Some(focus);
    }
}

/// A character whose area script starts a shop event uses a shared `ui/common_3d|2d/*_msg` bank (the same
/// text for every shop of that kind), not lines of its own. Only the hat shop is tied to an event so far.
/// Removed 2026-11-21: reading bytes 4..7 of the `npc_list` row as shop / inn / bank / StreetPass flags.
/// Byte 4 is set on 32 of ~6,300 characters, mostly the church priest model `cha03411a`, so it is not a shop flag
/// (priests showed the whole shop bank).
fn npc_service_bank(_root: &Path, _region: i32, _id: i64, events: &[(String, bool)]) -> Option<(&'static str, &'static str, &'static str)> {
    if events.iter().any(|(e, _)| e.starts_with("IE_Y01_020")) {
        return Some(("Hat Shop", "ui/common_3d/boushi_msg", "ui/common_2d/boushi_msg"));
    }
    None
}

/// Inline editor for a service NPC's UI text bank (`shop_msg`, `inn_msg`, `bank_msg`, `stpass_navi_msg`, `boushi_msg`)
/// directly inside the Level Editor Inspector.
fn service_dialogue_section(
    app: &mut ViewerApp,
    ui: &mut egui::Ui,
    region: i32,
    id: i64,
    label: &str,
    bank3d: &str,
    bank2d: &str,
    default_open: bool,
) {
    let salt = format!("svc_dialogue_{region}_{id}_{bank3d}");
    crate::ui::widgets::section_card(ui, &salt, &format!("Shared {label} text (same for every {label})"), default_open, |ui| {
            crate::ui::panels::dialogues::DialoguesPanel::prepare(app, ui.ctx());
            if !app.panels.dialogues.ready() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(theme::faint_label("loading text banks\u{2026}"));
                });
                return;
            }
            let mode_id = ui.make_persistent_id(("svc_bank_2d", region, id));
            let mut use_2d: bool = ui.data(|d| d.get_temp(mode_id).unwrap_or(app.panels.editor.view2d.on));
            ui.horizontal(|ui| {
                ui.label(theme::faint_label("Bank:"));
                if ui.selectable_label(!use_2d, "3D").clicked() {
                    use_2d = false;
                }
                if ui.selectable_label(use_2d, "2D").clicked() {
                    use_2d = true;
                }
                let bank_key = if use_2d { bank2d } else { bank3d };
                ui.label(theme::faint_label(bank_key));
            });
            ui.data_mut(|d| d.insert_temp(mode_id, use_2d));
            let bank_key = if use_2d { bank2d } else { bank3d };

            match app.panels.dialogues.open_bank_key(bank_key) {
                Ok(true) => {}
                Ok(false) => {
                    ui.label(theme::faint_label(format!("Text bank {bank_key} not found.")));
                    return;
                }
                Err(other) => {
                    ui.label(egui::RichText::new(format!("{other} has unsaved dialogue edits. Save them first to edit {bank_key}.")).color(theme::WARN));
                    if crate::ui::widgets::btn(ui, "Save those edits to the mod").clicked() {
                        let mut panel = std::mem::take(&mut app.panels.dialogues);
                        panel.save_now(app);
                        app.panels.dialogues = panel;
                    }
                    return;
                }
            }

            let filter_id = ui.make_persistent_id(("svc_filter", region, id));
            let mut filter: String = ui.data(|d| d.get_temp(filter_id).unwrap_or_default());
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut filter).hint_text("Filter service lines\u{2026}").desired_width(170.0));
                let dirty = app.panels.dialogues.dirty_count();
                if dirty > 0 && crate::ui::widgets::btn_small(ui, &format!("Save {dirty} edit(s) to mod")).clicked() {
                    let mut panel = std::mem::take(&mut app.panels.dialogues);
                    panel.save_now(app);
                    app.panels.dialogues = panel;
                }
            });
            ui.data_mut(|d| d.insert_temp(filter_id, filter.clone()));

            let total = app.panels.dialogues.entry_count();
            let needle = filter.trim().to_lowercase();
            let matches: Vec<usize> = (0..total)
                .filter(|&i| {
                    let Some(t) = app.panels.dialogues.line_text(i) else { return false };
                    if t.trim().is_empty() {
                        return false;
                    }
                    needle.is_empty() || t.to_lowercase().contains(&needle) || i.to_string().contains(&needle)
                })
                .collect();
            let all_focus_lines: Vec<(usize, Option<usize>, u64)> = matches.iter().map(|&e| (e, None, 0)).collect();
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::faint_label(format!("{} line(s) in {bank_key}", matches.len())));
                if !all_focus_lines.is_empty()
                    && crate::ui::widgets::btn_small(ui, "Open all in Dialogue window")
                        .on_hover_text("Open all lines of this service bank in the Dialogue window so you can step through them with < line / line >")
                        .clicked()
                {
                    app.panels.editor.talk_focus = Some(TalkFocus {
                        actor: (region, id),
                        title: format!("{label} ({})", matches.len()),
                        lines: all_focus_lines.clone(),
                        index: 0,
                        page: 0,
                    });
                    app.panels.editor.talk_overlay = true;
                }
            });

            // Auto-open in the Dialogue window when selecting a service NPC with no npc_ie lines
            if default_open && !all_focus_lines.is_empty() && app.panels.editor.talk_focus.as_ref().map(|f| f.actor) != Some((region, id)) {
                app.panels.editor.talk_focus = Some(TalkFocus {
                    actor: (region, id),
                    title: format!("{label} ({})", matches.len()),
                    lines: all_focus_lines.clone(),
                    index: 0,
                    page: 0,
                });
            }

            let show_all_id = ui.make_persistent_id(("svc_show_all", region, id));
            let mut show_all: bool = ui.data(|d| d.get_temp(show_all_id).unwrap_or(false));
            let limit = if show_all { matches.len() } else { 20.min(matches.len()) };

            for (pos, &e) in matches.iter().enumerate().take(limit) {
                let Some(mut text) = app.panels.dialogues.line_text(e) else { continue };
                let original = app.panels.dialogues.original_text(e);
                let modified = original.as_deref().is_some_and(|o| o != text);
                egui::Frame::new()
                    .fill(theme::BG_INPUT)
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(theme::faint_label(format!("#{e}")));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if modified {
                                    if crate::ui::widgets::btn_danger_small(ui, "Revert").clicked()
                                        && let Some(o) = original.clone() {
                                            app.panels.dialogues.set_line_text(e, o.clone());
                                            text = o;
                                        }
                                    ui.label(egui::RichText::new("\u{25cf}").color(theme::ACCENT).size(10.0));
                                }
                                let focused = app.panels.editor.talk_focus.as_ref().is_some_and(|f| f.lines.get(f.index).map(|l| l.0) == Some(e));
                                if ui
                                    .add(egui::Button::new("Level view").small().selected(focused))
                                    .on_hover_text("Show and edit this line (and step through all others) in the Dialogue window")
                                    .clicked()
                                {
                                    app.panels.editor.talk_focus = Some(TalkFocus {
                                        actor: (region, id),
                                        title: format!("{label} ({})", matches.len()),
                                        lines: all_focus_lines.clone(),
                                        index: pos,
                                        page: 0,
                                    });
                                    app.panels.editor.talk_overlay = true;
                                }
                            });
                        });
                        let resp = ui.add(
                            egui::TextEdit::multiline(&mut text)
                                .id_salt(("svc_line", region, id, e))
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .font(egui::TextStyle::Monospace),
                        );
                        if resp.changed() {
                            app.panels.dialogues.set_line_text(e, text);
                        }
                    });
                ui.add_space(4.0);
            }
            if matches.len() > limit
                && crate::ui::widgets::btn_small(ui, &format!("Show all {} lines\u{2026}", matches.len())).clicked() {
                    show_all = true;
                }
            ui.data_mut(|d| d.insert_temp(show_all_id, show_all));
        });
}

fn quest_giver_section(app: &mut ViewerApp, ui: &mut egui::Ui, region_1: usize, rc_id: usize) {
    let dirs = app.dirs.clone();
    app.panels.quests.ensure_loaded(&dirs);
    app.panels.quests.poll_save();
    let cur_qid = app.panels.quests.npc_quest_id(region_1, rc_id);
    let choices = app.panels.quests.quest_choices();
    let purple = egui::Color32::from_rgb(0xb4, 0x7c, 0xf2);

    crate::ui::widgets::section_card(ui, "quest_giver_group", "Quest Giver", true, |ui| {
            let cur_label = if cur_qid >= 90 {
                "None (regular NPC)".to_string()
            } else {
                choices
                    .iter()
                    .find(|(id, _)| *id == cur_qid)
                    .map(|(id, name)| format!("#{id:02}  {name}"))
                    .unwrap_or_else(|| format!("Quest #{cur_qid:02}"))
            };

            let mut new_qid = cur_qid;
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::dim_label("Gives Quest:"));
                egui::ComboBox::from_id_salt(("npc_quest_giver_cb", region_1, rc_id))
                    .selected_text(cur_label)
                    .width(210.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut new_qid, 255u8, "None (regular NPC)");
                        for (qid, qname) in &choices {
                            ui.selectable_value(&mut new_qid, *qid, format!("#{qid:02}  {qname}"));
                        }
                    });
            });

            if new_qid != cur_qid
                && let Err(e) = app.panels.quests.set_npc_quest_id(&dirs, region_1, rc_id, new_qid) {
                    app.status = format!("Could not update quest giver: {e}");
                }

            let mut jump_to_quest: Option<usize> = None;
            ui.horizontal_wrapped(|ui| {
                if cur_qid < 90 {
                    egui::Frame::new()
                        .fill(purple.gamma_multiply(0.16))
                        .stroke(egui::Stroke::new(1.0, purple.gamma_multiply(0.45)))
                        .corner_radius(10.0)
                        .inner_margin(egui::Margin::symmetric(7, 2))
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new(format!("Purple Quest Bubble \u{b7} Q#{cur_qid:02}")).color(purple).size(10.5).strong());
                        });
                    if crate::ui::widgets::btn_small(ui, "Open in Quests \u{2192}").clicked() {
                        jump_to_quest = Some(cur_qid as usize);
                    }
                }
                if app.panels.quests.npc_docs_has_changes()
                    && ui
                        .add(theme::filled_button("Save Quest Giver", theme::ACCENT))
                        .on_hover_text("Write npc_list quest assignment into mod/romfs")
                        .clicked()
                    {
                        let root = app.dirs.root.clone();
                        app.panels.quests.start_save(&root);
                    }
            });

            let (qstatus, qbad) = app.panels.quests.quest_status();
            if !qstatus.is_empty() && (app.panels.quests.npc_docs_has_changes() || cur_qid < 90) {
                ui.label(
                    egui::RichText::new(qstatus)
                        .size(11.0)
                        .color(if qbad { theme::ERR } else { theme::TEXT_FAINT }),
                );
            }

            if let Some(q) = jump_to_quest {
                app.panels.quests.select_quest(q);
                app.section = crate::app::Section::Quests;
            }
        });
}

/// `text`, or as much of its start as fits into `width` with an ellipsis.
fn cut_to_width(ui: &egui::Ui, text: &str, width: f32) -> String {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let fits = |s: &str| ui.painter().layout_no_wrap(s.to_owned(), font.clone(), theme::TEXT).size().x <= width;
    if fits(text) {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut low, mut high) = (0, chars.len());
    while low < high {
        let mid = (low + high + 1) / 2;
        let part: String = chars[..mid].iter().chain(&['\u{2026}']).collect();
        if fits(&part) { low = mid } else { high = mid - 1 }
    }
    let start: String = chars[..low].iter().collect();
    format!("{}\u{2026}", start.trim_end_matches([' ', '\u{b7}']))
}

fn dialogue_section(app: &mut ViewerApp, ui: &mut egui::Ui, obj: &SceneObject, level: &str) {
    let class = obj.props.iter().find(|p| p.name == "entity class").map(|p| p.value).unwrap_or(0);
    let Some(id) = obj.props.iter().find(|p| p.name == "entity id").map(|p| p.value) else { return };
    let region = CUR_REGION.load(std::sync::atomic::Ordering::Relaxed);
    // every NPC class is a row of the region character table: the high byte is only the display-mode mask
    // (0x100 3D, 0x200 2D mode, 0x300 both, docs/reference/CUSTOM_ROOM.md). Gating on 0x200 hid the dialogue of all 3D NPCs.
    if class & 0x300 == 0 || region < 0 {
        return;
    }
    super::shopkeeper::section(app, ui, region + 1, id, level);
    quest_giver_section(app, ui, (region + 1) as usize, id as usize);
    let Some(talks) = NPC_TALKS.get().filter(|v| !v.is_null()) else {
        crate::ui::widgets::section_card(ui, "insp_Dialogue", "Dialogue", true, |ui| {
            ui.label(theme::faint_label("Run the setup step \"What NPCs say\" (or dqxi tool tools.npc_talk) to export what NPCs say."));
        });
        return;
    };
    let region_key = (region + 1).to_string();
    let bank = talks["regions"][&region_key]["bank"].as_str().unwrap_or("").to_string();
    let character = &talks["regions"][&region_key]["characters"][id.to_string()];
    // events the area script starts for this character
    let area = level.rsplit_once('_').map(|(a, _)| a).unwrap_or(level).to_string();
    let events: Vec<(String, bool)> = talks["area_events"][&area]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|e| e["rg_id"].as_i64() == Some(id) && (e["region"].is_null() || e["region"].as_i64() == Some(region as i64)))
                .map(|e| (e["event"].as_str().unwrap_or("").to_string(), true))
                .collect()
        })
        .unwrap_or_default();
    crate::ui::widgets::section_card(ui, "dialogue_group", "Dialogue", true, |ui| {
        ui.label(theme::faint_label(format!("character #{id} of region {} \u{b7} {bank}", region + 1)));
        for (event, _) in &events {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("Triggers an event:").color(theme::WARN));
                ui.label(theme::mono(event.clone()));
                if crate::ui::widgets::btn_small(ui, "Open script").on_hover_text("Open the area script at this event function").clicked() {
                    let line = talks["event_info"][&area][event]["line"].as_u64().unwrap_or(0) as usize;
                    app.open_script_at(&area, line, event);
                }
            });
            // Pre-open the region text bank (when ready) so `say block <label>` previews show live English text
            crate::ui::panels::dialogues::DialoguesPanel::prepare(app, ui.ctx());
            if app.panels.dialogues.ready() {
                let _ = app.panels.dialogues.open_bank_key(&bank);
            }
            let named_blocks: Vec<(String, String, Vec<(usize, Option<usize>, u64)>, usize)> = character["talks"]
                .as_array()
                .map(|talks_arr| {
                    let mut out = Vec::new();
                    for (ci, talk) in talks_arr.iter().enumerate() {
                        let Some(variants) = talk["variants"].as_array() else { continue };
                        for (vi, variant) in variants.iter().enumerate() {
                            let Some(lbl) = talk["labels"][vi].as_str() else { continue };
                            let vlines: Vec<(usize, Option<usize>, u64)> = variant
                                .as_array()
                                .map(|a| {
                                    a.iter()
                                        .filter_map(|l| {
                                            Some((
                                                l["e"].as_u64()? as usize,
                                                l["s"].as_u64().map(|s| s as usize),
                                                l["k"].as_u64().unwrap_or(0),
                                            ))
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            let preview = vlines
                                .first()
                                .and_then(|(e, _, _)| app.panels.dialogues.line_text(*e))
                                .map(|t| {
                                    let clean = readable(&t).replace('\n', " ");
                                    let chars: Vec<char> = clean.chars().collect();
                                    if chars.len() > 54 {
                                        format!("{}\u{2026}", chars[..54].iter().collect::<String>())
                                    } else {
                                        clean
                                    }
                                })
                                .unwrap_or_default();
                            out.push((lbl.to_string(), preview, vlines, ci));
                        }
                    }
                    out
                })
                .unwrap_or_default();

            // what the event does, read from the decompiled script (tools/npc_talk.py event_info)
            let info = &talks["event_info"][&area][event];
            let editing = app.panels.editor.event_edit.as_ref().is_some_and(|e| e.area == area && e.event == *event);
            if editing {
                egui::Frame::new().fill(theme::BG_RAISED).corner_radius(4.0).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    crate::ui::panels::talk_edit::event_editor(app, ui, &area, event, region, id, &named_blocks);
                });
            } else if info.is_object() {
                let list = |key: &str| -> Vec<String> { info[key].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect()).unwrap_or_default() };
                let mut open_block: Option<(String, Vec<(usize, Option<usize>, u64)>)> = None;
                egui::Frame::new().fill(theme::BG_RAISED).corner_radius(4.0).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let rows: Vec<(&str, Vec<String>)> = if info["asks"].as_bool() == Some(true) {
                        vec![("If Yes", list("yes")), ("If No", list("no")), ("Either way", list("always"))]
                    } else {
                        vec![("Does", list("always"))]
                    };
                    for (title, steps) in rows {
                        if steps.is_empty() {
                            continue;
                        }
                        ui.label(egui::RichText::new(title).color(theme::INFO).strong().size(11.5));
                        for step in steps.iter().take(12) {
                            if let Some(blk_lbl) = step.strip_prefix("say block ") {
                                let trimmed = blk_lbl.trim();
                                if let Some((lbl, prev, vlines, ci)) = named_blocks.iter().find(|(l, _, _, _)| l == trimmed) {
                                    ui.horizontal_wrapped(|ui| {
                                        let shown = if prev.is_empty() {
                                            format!("  \u{2022} say block {lbl}")
                                        } else {
                                            format!("  \u{2022} say: \"{prev}\"")
                                        };
                                        ui.label(egui::RichText::new(shown).size(11.5).color(theme::TEXT))
                                            .on_hover_text(format!("Script block ID: {lbl} (Conversation {ci})"));
                                        if crate::ui::widgets::btn_small(ui, "Edit text").on_hover_text("Open this block in the Dialogue editor window").clicked() {
                                            open_block = Some((format!("Conversation {ci} \u{b7} {lbl}"), vlines.clone()));
                                        }
                                    });
                                    continue;
                                }
                            }
                            ui.label(egui::RichText::new(format!("  \u{2022} {step}")).size(11.5).color(theme::TEXT_DIM));
                        }
                        if steps.len() > 12 {
                            ui.label(theme::faint_label(format!("  \u{2026} {} more steps in the script", steps.len() - 12)));
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label(theme::faint_label(format!("script line {}", info["line"].as_u64().unwrap_or(0))));
                        let btn_label = if info["asks"].as_bool() == Some(true) {
                            "Edit answers, conditions & blocks"
                        } else {
                            "Edit conditions & blocks"
                        };
                        if crate::ui::widgets::btn_small(ui, &btn_label).on_hover_text("Edit if-conditions, switch which dialogue blocks play, or add/remove Yes/No steps").clicked() {
                            crate::ui::panels::talk_edit::open_event(app, &area, event);
                        }
                    });
                });
                if let Some((title, lines)) = open_block {
                    app.panels.editor.talk_focus = Some(TalkFocus {
                        actor: (region, id),
                        title,
                        lines,
                        index: 0,
                        page: 0,
                    });
                    app.panels.editor.talk_overlay = true;
                }
            }
        }
        // a character whose structure is being rewritten shows the structure editor instead of the game's list
        crate::ui::panels::talk_edit::ensure_loaded(app, region + 1);
        if app.panels.editor.talk_custom.contains_key(&(region + 1, id)) {
            crate::ui::panels::talk_edit::section(app, ui, talks, region, id);
            return;
        }
        let restructure = |app: &mut ViewerApp, ui: &mut egui::Ui, label: &str| {
            if crate::ui::widgets::btn(ui, &label).on_hover_text("Add, remove and reorder conversations, blocks and lines, or add a Yes / No question. The character's whole dialogue is then rewritten when you save.").clicked()
                && let Err(e) = crate::ui::panels::talk_edit::start(app, region + 1, id, character) {
                    app.status = format!("could not read the dialogue structure: {e}");
                }
        };
        let service = npc_service_bank(&app.dirs.root.clone(), region, id, &events);
        if let Some((svc_label, bank3d, bank2d)) = service {
            service_dialogue_section(app, ui, region, id, svc_label, bank3d, bank2d, false);
        }
        let Some(talks_list) = character["talks"].as_array().filter(|t| !t.is_empty()) else {
            ui.label(theme::faint_label("This character has no talk lines of its own (silent, or handled entirely by script)."));
            restructure(app, ui, "Add dialogue...");
            return;
        };
        restructure(app, ui, "Add or remove lines...");
        crate::ui::panels::dialogues::DialoguesPanel::prepare(app, ui.ctx());
        if !app.panels.dialogues.ready() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(theme::faint_label("loading text banks\u{2026}"));
            });
            return;
        }
        match app.panels.dialogues.open_bank_key(&bank) {
            Ok(true) => {}
            Ok(false) => {
                ui.label(theme::faint_label("text bank not found"));
                return;
            }
            Err(other) => {
                ui.label(egui::RichText::new(format!("{other} has unsaved dialogue edits. Save them before editing another region's NPCs.")).color(theme::WARN));
                if crate::ui::widgets::btn(ui, "Save those edits to the mod").clicked() {
                    let mut panel = std::mem::take(&mut app.panels.dialogues);
                    panel.save_now(app);
                    app.panels.dialogues = panel;
                }
                return;
            }
        }
        ui.label(theme::faint_label("The game plays the last conversation whose story condition and time of day match. A conversation with several variants plays them one after another when you talk again."));
        ui.checkbox(&mut app.panels.editor.talk_overlay, "Dialogue window in the level view")
            .on_hover_text("Shows the selected line in the game's own talk window over the level view, where you can edit it");
        if app.panels.editor.talk_overlay && app.panels.editor.talk_focus.as_ref().map_or(true, |f| f.lines.is_empty()) {
            ui.label(theme::faint_label("Nothing to preview yet: this character has no lines of their own. Press \"Level view\" on a line, or press \"Add or remove lines\"."));
        } else if !app.panels.editor.talk_overlay {
            ui.label(theme::faint_label("The window is off (closing it with the cross turns this off). Tick the box to bring it back."));
        }
        // a newly selected character: its first conversation with lines opens in the level view
        if app.panels.editor.talk_focus.as_ref().map(|f| f.actor) != Some((region, id)) {
            app.panels.editor.talk_focus = talks_list.iter().find_map(|talk| {
                let t = talk["t"].as_u64().unwrap_or(0);
                talk["variants"].as_array()?.iter().find_map(|variant| {
                    let lines: Vec<(usize, Option<usize>, u64)> = variant
                        .as_array()?
                        .iter()
                        .filter_map(|l| Some((l["e"].as_u64()? as usize, l["s"].as_u64().map(|s| s as usize), l["k"].as_u64().unwrap_or(0))))
                        .collect();
                    (!lines.is_empty()).then(|| TalkFocus { actor: (region, id), title: format!("Conversation {t}"), lines, index: 0, page: 0 })
                })
            });
        }
        let mode2d = app.panels.editor.view2d.on;
        // conditions saved to the mod earlier (tools/npc_talk.py set-cond) show up as edits again
        if app.panels.editor.talk_loaded.insert(region + 1) {
            let file = app.dirs.root.join("build").join("npc_conditions").join(format!("param_region_r{:03}_npc_ie.json", region + 1));
            if let Some(rows) = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Vec<serde_json::Value>>(&b).ok()) {
                for r in rows {
                    let (Some(c), Some(t)) = (r["char"].as_i64(), r["talk"].as_u64()) else { continue };
                    let v = ["group", "min", "time", "first"].map(|k| r[k].as_u64().unwrap_or(0) as u8);
                    app.panels.editor.talk_edits.insert((region + 1, c, t), v);
                    app.panels.editor.talk_saved.insert((region + 1, c, t), v);
                }
            }
        }
        let mut service_opened = false;
        for talk in talks_list {
            let t = talk["t"].as_u64().unwrap_or(0);
            let orig = [
                talk["group"].as_u64().unwrap_or(0) as u8,
                talk["min"].as_u64().unwrap_or(0) as u8,
                talk["time"].as_u64().unwrap_or(15) as u8,
                talk["first"].as_u64().unwrap_or(0) as u8,
            ];
            let edit_key = (region + 1, id, t);
            let mut cond = app.panels.editor.talk_edits.get(&edit_key).copied().unwrap_or(orig);
            let (group, min, time) = (cond[0] as u64, cond[1] as u64, cond[2] as u64);
            let variants = talk["variants"].as_array().cloned().unwrap_or_default();
            let when = if group == 0 && min == 0 {
                "always".to_string()
            } else if min == 0 {
                format!("from \u{201c}{}\u{201d}", chapter_name(talks, group))
            } else {
                format!("\u{201c}{}\u{201d}, {}", chapter_name(talks, group), stage_label(min))
            };
            let lines_total: usize = variants.iter().map(|v| v.as_array().map(|a| a.len()).unwrap_or(0)).sum();
            // a conversation that ends in a service menu (church, shop ...) says so, and the first one starts open
            let service = variants
                .iter()
                .flat_map(|v| v.as_array().cloned().unwrap_or_default())
                .find_map(|l| l["m"].as_u64().and_then(crate::ui::panels::service_talk::marker_name));
            let open_service = service.is_some() && !std::mem::replace(&mut service_opened, true);
            let title = format!(
                "{}Conversation {t}  \u{b7}  {when}  \u{b7}  {}{}",
                if cond != orig { "\u{25cf} " } else { "" },
                time_names(time),
                service.map(|(what, _)| format!("  \u{b7}  opens {what}")).unwrap_or_default()
            );
            // a header never wraps or cuts its title, it would push the panel wider
            let room = (ui.available_width() - 28.0).max(60.0);
            let shown = cut_to_width(ui, &title, room);
            let cut = shown != title;
            let header = egui::CollapsingHeader::new(egui::RichText::new(shown).color(theme::TEXT_DIM))
                .id_salt(("talk", id, t))
                .default_open(open_service)
                .show(ui, |ui| {
                    // rows of their own: a selection box does not wrap, it would push the panel wider
                    ui.label(theme::faint_label("Plays once the chapter"));
                    ui.horizontal(|ui| {
                        let chapters = talks["scenarios"].as_array().map(|a| a.len()).unwrap_or(0);
                        egui::ComboBox::from_id_salt(("talk_chapter", id, t)).selected_text(chapter_name(talks, cond[0] as u64)).width((ui.available_width() - 60.0).clamp(80.0, 210.0)).truncate().show_ui(ui, |ui| {
                            for g in 0..chapters {
                                let jp = talks["scenarios"][g]["title"].as_str().unwrap_or("");
                                ui.selectable_value(&mut cond[0], g as u8, format!("{g}  {}  {jp}", chapter_name(talks, g as u64)));
                            }
                        });
                        ui.add(egui::DragValue::new(&mut cond[0]).range(0..=255)).on_hover_text("The chapter's number: the id scripts pass to SetScenarioFlag / GetScenarioFlag");
                    });
                    ui.horizontal(|ui| {
                        ui.label(theme::faint_label("has reached"));
                        let stages = chapter_stages(talks, cond[0] as u64);
                        egui::ComboBox::from_id_salt(("talk_stage", id, t)).selected_text(stage_label(cond[1] as u64)).width((ui.available_width() - 80.0).clamp(80.0, 150.0)).truncate().show_ui(ui, |ui| {
                            for (stage, text) in &stages {
                                let short: String = text.chars().take(34).collect();
                                ui.selectable_value(&mut cond[1], *stage as u8, format!("{}  {short}", stage_label(*stage))).on_hover_text(text);
                            }
                        });
                        ui.add(egui::DragValue::new(&mut cond[1]).range(0..=255)).on_hover_text("The stage number inside the chapter");
                    });
                    ui.horizontal_wrapped(|ui| {
                        for (bit, name) in [(1u8, "morning"), (2, "day"), (4, "evening"), (8, "night")] {
                            let mut on = cond[2] & bit != 0;
                            if ui.checkbox(&mut on, name).changed() {
                                cond[2] = if on { cond[2] | bit } else { cond[2] & !bit };
                            }
                        }
                        if cond != orig && crate::ui::widgets::btn_small(ui, "Reset").clicked() {
                            cond = orig;
                        }
                    });
                    // what that condition means: the chapter and what has just happened at that stage
                    if cond[0] != 0 || cond[1] != 0 {
                        let (g, v) = (cond[0] as u64, cond[1] as u64);
                        let chapter = &talks["scenarios"][g as usize];
                        let stage = &chapter["stages"][v.to_string()];
                        egui::Frame::new().fill(theme::BG_RAISED).corner_radius(4.0).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let stages = chapter_stages(talks, g);
                            let nth = stages.iter().position(|(s, _)| *s == v).map(|i| format!(" ({} of {})", i + 1, stages.len())).unwrap_or_default();
                            ui.label(egui::RichText::new(format!(
                                "Chapter {g}: {}  {}  \u{b7}  {}{nth}",
                                chapter_name(talks, g),
                                chapter["title"].as_str().unwrap_or(""),
                                stage_label(v)
                            )).color(theme::INFO).size(11.5));
                            match stage["text"].as_str().filter(|t| !t.is_empty()) {
                                Some(text) => {
                                    ui.label(egui::RichText::new(format!("By then: {text}")).size(12.0).color(theme::TEXT));
                                }
                                None if v == 0 => {
                                    ui.label(theme::faint_label("From the start of this chapter."));
                                }
                                None => {
                                    ui.label(theme::faint_label("The game has no story summary for this stage."));
                                }
                            }
                            if let Some(area) = stage["set_by"]["area"].as_str() {
                                let function = stage["set_by"]["function"].as_str().unwrap_or("");
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(theme::faint_label(format!(
                                        "Reached in script {area} \u{b7} {function} (line {}){}",
                                        stage["set_by"]["line"].as_u64().unwrap_or(0),
                                        if function == "OnCutSceneEnd" { ": when a cutscene of the chapter ends" } else { "" }
                                    )));
                                    if function.starts_with("IE_") && crate::ui::widgets::btn_small(ui, "Open script").clicked() {
                                        let line = talks["event_info"][&area][function]["line"].as_u64().unwrap_or(0) as usize;
                                        app.open_script_at(&area, line, function);
                                    }
                                });
                            }
                        });
                    }
                    if let Some(r) = talk.get("redirect") {
                        ui.label(theme::faint_label(format!(
                            "Says the same as the conversation for story flag {} \u{2265} {}.",
                            r["group"].as_u64().unwrap_or(0),
                            r["index"].as_u64().unwrap_or(0)
                        )));
                    }
                    if lines_total == 0 {
                        ui.label(theme::faint_label("No lines of its own."));
                    }
                    let labels: Vec<Option<String>> = (0..variants.len()).map(|i| talk["labels"][i].as_str().map(str::to_owned)).collect();
                    let unlabelled = labels.iter().filter(|l| l.is_none()).count();
                    for (vi, variant) in variants.iter().enumerate() {
                        match &labels[vi] {
                            // a named block: the script switches to it (IEChangeBlock), e.g. after a Yes / No answer
                            Some(label) => {
                                let role = if label.contains("\u{3044}\u{3044}\u{3048}\u{306e}\u{5834}\u{5408}") {
                                    "  \u{b7}  plays after No"
                                } else if label.contains("\u{306f}\u{3044}\u{306e}\u{5834}\u{5408}") {
                                    "  \u{b7}  plays after Yes"
                                } else {
                                    "  \u{b7}  the script picks this block by name"
                                };
                                ui.label(egui::RichText::new(format!("Block {label}{role}")).color(theme::ACCENT).size(11.5));
                            }
                            None if unlabelled > 1 => {
                                ui.label(egui::RichText::new(format!("Variant {} of {unlabelled} (played in turn when you talk again)", labels[..vi].iter().filter(|l| l.is_none()).count() + 1)).color(theme::ACCENT).size(11.5));
                            }
                            None => {}
                        }
                        for (li, line) in variant.as_array().cloned().unwrap_or_default().iter().enumerate() {
                            if let Some(m) = line["m"].as_u64() {
                                // a step with no text: the game opens a service menu here
                                match crate::ui::panels::service_talk::marker_name(m) {
                                    Some((what, bank)) => {
                                        ui.label(egui::RichText::new(format!("Opens {what}")).color(theme::INFO).strong());
                                        if m == 8 {
                                            crate::ui::panels::service_talk::church_section(app, ui, (region, id), mode2d);
                                        } else {
                                            ui.label(theme::faint_label(format!("Its lines are the shared bank ui/common_3d|2d/{bank} (Dialogues section).")));
                                        }
                                    }
                                    None => {
                                        ui.label(theme::faint_label(format!("Then: command step {m} (not decoded: quests, gifts ...)")));
                                    }
                                }
                            }
                            let (Some(e), speaker) = (line["e"].as_u64(), line["s"].as_u64()) else { continue };
                            let name = speaker.and_then(|s| app.panels.dialogues.line_text(s as usize)).unwrap_or_default();
                            let Some(mut text) = app.panels.dialogues.line_text(e as usize) else { continue };
                            let page_id = ui.make_persistent_id(("talkline_page", id, t, vi, li));
                            let mut page: usize = ui.data(|d| d.get_temp(page_id).unwrap_or(0));
                            let variant_lines: Vec<(usize, Option<usize>, u64)> = variant
                                .as_array()
                                .map(|a| a.iter().filter_map(|l| Some((l["e"].as_u64()? as usize, l["s"].as_u64().map(|s| s as usize), l["k"].as_u64().unwrap_or(0)))).collect())
                                .unwrap_or_default();
                            let asks = line["k"].as_u64() == Some(3);
                            egui::Frame::new()
                                .fill(theme::BG_INPUT)
                                .corner_radius(4.0)
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        if !name.is_empty() {
                                            ui.label(egui::RichText::new(readable(&name)).color(theme::ACCENT).strong().size(12.0));
                                        }
                                        let original = app.panels.dialogues.original_text(e as usize);
                                        let modified = original.as_deref().is_some_and(|o| o != text);
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if modified {
                                                if crate::ui::widgets::btn_danger_small(ui, "Revert").on_hover_text("Back to the text of the game file").clicked()
                                                    && let Some(o) = original.clone() {
                                                        app.panels.dialogues.set_line_text(e as usize, o.clone());
                                                        text = o;
                                                    }
                                                ui.label(egui::RichText::new("\u{25cf}").color(theme::ACCENT).size(10.0));
                                            }
                                            let focused = app.panels.editor.talk_focus.as_ref().is_some_and(|f| f.lines.get(f.index).map(|l| l.0) == Some(e as usize));
                                            if ui.add(egui::Button::new("Level view").small().selected(focused)).on_hover_text("Show and edit this line in the dialogue window over the level view").clicked() {
                                                let index = variant_lines.iter().position(|l| l.0 == e as usize).unwrap_or(0);
                                                app.panels.editor.talk_focus = Some(TalkFocus {
                                                    actor: (region, id),
                                                    title: match &labels[vi] {
                                                        Some(label) => format!("Conversation {t} \u{b7} {label}"),
                                                        None if variants.len() > 1 => format!("Conversation {t}, variant {}", vi + 1),
                                                        None => format!("Conversation {t}"),
                                                    },
                                                    lines: variant_lines.clone(),
                                                    index,
                                                    page: 0,
                                                });
                                                app.panels.editor.talk_overlay = true;
                                            }
                                        });
                                    });
                                    // the line as the game shows it: its talk window, fonts and furigana
                                    let width = ui.available_width();
                                    let shown = crate::ui::talk_preview::show(app, ui, mode2d, &name, &text, page, width, asks);
                                    page_nav(ui, &mut page, shown.pages);
                                    if asks {
                                        // where the two answers lead: the blocks of this conversation named after them
                                        ui.horizontal_wrapped(|ui| {
                                            ui.label(egui::RichText::new("Asks Yes / No").color(theme::INFO).strong().size(11.5));
                                            for (answer, needle) in [("Yes", "\u{306f}\u{3044}\u{306e}\u{5834}\u{5408}"), ("No", "\u{3044}\u{3044}\u{3048}\u{306e}\u{5834}\u{5408}")] {
                                                let target = labels.iter().position(|l| l.as_deref().is_some_and(|l| l.contains(needle) && (answer == "No" || !l.contains("\u{3044}\u{3044}\u{3048}"))));
                                                match target {
                                                    Some(bi) => {
                                                        let label = labels[bi].clone().unwrap_or_default();
                                                        if crate::ui::widgets::btn_small(ui, &format!("{answer}: {label}")).on_hover_text("Open that block in the level view's dialogue window").clicked() {
                                                            let lines: Vec<(usize, Option<usize>, u64)> = variants
                                                                .get(bi)
                                                                .and_then(|v| v.as_array())
                                                                .map(|a| a.iter().filter_map(|l| Some((l["e"].as_u64()? as usize, l["s"].as_u64().map(|s| s as usize), l["k"].as_u64().unwrap_or(0)))).collect())
                                                                .unwrap_or_default();
                                                            if !lines.is_empty() {
                                                                app.panels.editor.talk_focus = Some(TalkFocus { actor: (region, id), title: format!("Conversation {t} \u{b7} {label}"), lines, index: 0, page: 0 });
                                                                app.panels.editor.talk_overlay = true;
                                                            }
                                                        }
                                                    }
                                                    None => {
                                                        ui.label(theme::faint_label(format!("{answer}: no block of its own here (the script decides)")));
                                                    }
                                                }
                                            }
                                        });
                                    }
                                    for note in &shown.notes {
                                        ui.label(egui::RichText::new(note).color(theme::WARN).size(11.0));
                                    }
                                    let before = text.clone();
                                    ui.add(
                                        egui::TextEdit::multiline(&mut text)
                                            .id_salt(("talkline", id, t, vi, li))
                                            .desired_rows(2)
                                            .desired_width(f32::INFINITY)
                                            .font(egui::TextStyle::Monospace),
                                    )
                                    .on_hover_text("The raw text with its tags: a new line is a line break ({CR} before it waits for a button), {PAGE} starts a new box, {ruby:base|reading}, {PLAYER}");
                                    if text != before {
                                        app.panels.dialogues.set_line_text(e as usize, text.clone());
                                    }
                                });
                            ui.data_mut(|d| d.insert_temp(page_id, page));
                            ui.add_space(4.0);
                        }
                    }
                });
            if cut {
                header.header_response.on_hover_text(title);
            }
            // the widgets above edit a copy: keep it (or drop it when it is back to the game's value)
            if cond != orig {
                app.panels.editor.talk_edits.insert(edit_key, cond);
            } else {
                app.panels.editor.talk_edits.remove(&edit_key);
            }
        }
        let ed = &app.panels.editor;
        let mine = |m: &std::collections::BTreeMap<(i32, i64, u64), [u8; 4]>| -> Vec<((i32, i64, u64), [u8; 4])> {
            m.iter().filter(|(k, _)| k.0 == region + 1).map(|(k, v)| (*k, *v)).collect()
        };
        let (now, saved) = (mine(&ed.talk_edits), mine(&ed.talk_saved));
        let pending = now.iter().filter(|(k, v)| ed.talk_saved.get(k) != Some(v)).count()
            + saved.iter().filter(|(k, _)| !ed.talk_edits.contains_key(k)).count();
        if pending > 0 {
            ui.horizontal(|ui| {
                ui.label(theme::faint_label(format!("{pending} conversation condition(s) changed")));
                if crate::ui::widgets::btn(ui, "Save conditions to mod").on_hover_text("Rewrites this region's npc_ie bank with the new story / time conditions").clicked() {
                    let rows: Vec<serde_json::Value> = app
                        .panels
                        .editor
                        .talk_edits
                        .iter()
                        .filter(|((r, _, _), _)| *r == region + 1)
                        .map(|((_, c, t), v)| serde_json::json!({"char": c, "talk": t, "group": v[0], "min": v[1], "time": v[2], "first": v[3]}))
                        .collect();
                    let file = app.dirs.root.join("build").join("npc_condition_edits.json");
                    let _ = std::fs::create_dir_all(app.dirs.root.join("build"));
                    let _ = std::fs::write(&file, serde_json::to_vec(&rows).unwrap_or_default());
                    // tools/npc_talk.py set-cond, in-process (dqxi_formats::npc_talk)
                    let out = dqxi_formats::tools::run(
                        &app.dirs.root,
                        "tools.npc_talk",
                        &["set-cond".into(), "--region".into(), (region + 1).to_string(), "--json".into(), file.to_string_lossy().into_owned()],
                        None,
                    );
                    if out.code == 0 {
                        let ed = &mut app.panels.editor;
                        ed.talk_saved.retain(|k, _| k.0 != region + 1);
                        for (k, v) in now.iter() {
                            ed.talk_saved.insert(*k, *v);
                        }
                    }
                    app.status = if out.code == 0 {
                        "Conversation conditions written to the mod (param/region pack)".to_string()
                    } else {
                        format!("conditions not saved: {}", out.stderr.trim())
                    };
                }
            });
        }
        talk_window(app, ui.ctx());
        let dirty = app.panels.dialogues.dirty_count();
        ui.horizontal(|ui| {
            if ui.add_enabled(dirty > 0, egui::Button::new(format!("Save dialogue to mod ({dirty})"))).clicked() {
                let mut panel = std::mem::take(&mut app.panels.dialogues);
                panel.save_now(app);
                app.panels.dialogues = panel;
            }
            if crate::ui::widgets::btn(ui, "Open in Dialogue editor").on_hover_text("Preview with the game's font and box size").clicked() {
                app.go(crate::app::Section::Dialogues);
            }
        });
        if let Some((msg, bad)) = app.panels.dialogues.status_line() {
            ui.label(egui::RichText::new(msg).size(11.0).color(if bad { theme::ERR } else { theme::TEXT_FAINT }));
        }
        if let Some((svc_label, bank3d, bank2d)) = service {
            ui.separator();
            service_dialogue_section(app, ui, region, id, svc_label, bank3d, bank2d, false);
        }
    });
}

/// A typed value of a record that the editor can show and (when `editable`) write back: `ty` is u8 / u16 / u32.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Prop {
    pub name: String,
    pub offset: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub value: i64,
    #[serde(default)]
    pub editable: bool,
    #[serde(default)]
    pub hint: String,
}

impl Prop {
    fn max(&self) -> i64 {
        match self.ty.as_str() {
            "u8" => 0xFF,
            "u16" => 0xFFFF,
            _ => 0xFFFF_FFFF,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SceneObject {
    pub id: String,
    pub kind: String,
    pub position: [f32; 3],
    pub scale: [f32; 3],
    #[serde(default)]
    pub rotation: [f32; 3],
    pub record_offset: String,
    /// what a gimmick is (Treasure chest, Sparkly spot), when the exporter knows
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub field_offsets: FieldOffsets,
    /// record size in bytes (68 placement, 120 transform); needed to place a duplicate
    #[serde(default)]
    pub shape: u32,
    /// removed from the level when the project is exported
    #[serde(default)]
    pub deleted: bool,
    /// a new record: the retail record (offset) it is a copy of
    #[serde(default)]
    pub new_from: Option<String>,
    /// typed record fields beyond the transform (actors: which entity it is, ...)
    #[serde(default)]
    pub props: Vec<Prop>,
    /// level work id (party layouts and their props; an actor's is the top byte of its key 60)
    #[serde(default)]
    pub work: Option<i64>,
    /// party layout slot (level3d +0x1F8): the party member's player id
    #[serde(default)]
    pub party_member: Option<i64>,
    /// party layout prop (level3d +0x200): 4 horse, 2 forge
    #[serde(default)]
    pub camp_prop: Option<i64>,
    /// a record that belongs with this one (an exit's +0x188 trigger volume); an import brings it along
    #[serde(default)]
    pub companion: Option<String>,
    /// a character's walk path (actor +0x10, dqxi_formats::npc_path), read from the level file when it opens
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npc_path: Option<dqxi_formats::npc_path::NpcPath>,
    /// position the walk path was last moved with (never written): moving the character moves its path along
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_anchor: Option<[f32; 3]>,
}

/// Party layouts are alternatives (a camp picks one at random, script/camp): only the first one is drawn.
fn hidden_layout(scene: &Scene, obj: &SceneObject) -> bool {
    if obj.party_member.is_none() && obj.camp_prop.is_none() {
        return false;
    }
    let first = scene.objects.iter().filter(|o| o.party_member.is_some()).filter_map(|o| o.work).min();
    first.is_some_and(|w| obj.work != Some(w))
}

fn actor_group(obj: &SceneObject) -> Option<i64> {
    if obj.kind != "actor" {
        return None;
    }
    obj.props.iter().find(|p| p.name == "key 60").map(|p| (p.value >> 24) & 0xFF)
}

fn actor_layer(obj: &SceneObject) -> Option<u32> {
    if obj.kind != "actor" {
        return None;
    }
    obj.props.iter().find(|p| p.name == "entity class").map(|p| ((p.value >> 8) & 0xFF) as u32)
}

fn actor_groups_of(scene: &Scene, layer_filter: Option<u32>) -> Vec<(i64, usize)> {
    let mut counts: std::collections::BTreeMap<i64, usize> = std::collections::BTreeMap::new();
    for o in &scene.objects {
        if o.deleted || o.kind != "actor" || hidden_layout(scene, o) {
            continue;
        }
        if let Some(f) = layer_filter
            && actor_layer(o).is_some_and(|m| m & f == 0) {
                continue;
            }
        if let Some(g) = actor_group(o) {
            *counts.entry(g).or_default() += 1;
        }
    }
    counts.into_iter().collect()
}

fn actor_filtered_out(panel: &EditorPanel, obj: &SceneObject, idx: usize) -> bool {
    if obj.kind != "actor" {
        return false;
    }
    if panel.selected_object == Some(idx) || panel.multi.contains(&idx) {
        return false;
    }
    if let Some(f) = panel.layer_filter
        && actor_layer(obj).is_some_and(|m| m & f == 0) {
            return true;
        }
    if let Some(g) = panel.group_filter
        && !panel.dim_other_groups && actor_group(obj) != Some(g) {
            return true;
        }
    false
}

fn actor_dimmed(panel: &EditorPanel, obj: &SceneObject, idx: usize) -> bool {
    if obj.kind != "actor" || !panel.dim_other_groups {
        return false;
    }
    if panel.selected_object == Some(idx) || panel.multi.contains(&idx) {
        return false;
    }
    panel.group_filter.is_some_and(|g| actor_group(obj) != Some(g))
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Scene {
    pub id: String,
    pub source: String,
    #[serde(default)]
    pub background_bch: Option<String>,
    #[serde(default)]
    pub objects: Vec<SceneObject>,
}

/// A level that is open but not in front: its edits, undo history and camera stay alive.
struct Parked {
    scene: Arc<Scene>,
    original: Vec<SceneObject>,
    pub(super) selected_object: Option<usize>,
    camera: Camera,
    mesh: Option<Arc<Mesh>>,
    undo: Vec<Vec<SceneObject>>,
    redo: Vec<Vec<SceneObject>>,
    dirty: bool,
    status: String,
    clean: Option<Clean>,
    unsaved_parts: Vec<&'static str>,
}

/// A level as it was opened or last saved: `EditorPanel::state_doc`, to see whether an undo brought it back there.
struct Clean {
    doc: serde_json::Value,
    /// the 2D view had this level loaded
    with_2d: bool,
}

/// The parts of a level's project file and what they are called in the list of unsaved work.
const PARTS: [(&str, &str); 9] = [
    ("edits", "objects"),
    ("ops", "objects"),
    ("objects", "objects"),
    ("collision", "collision"),
    ("collision_meshes", "collision"),
    ("lights", "lights"),
    ("day_cycle", "day and night colours"),
    ("materials", "materials"),
    ("level2d", "2D version"),
];

/// Unsaved edits of levels in the background, as the project file they would be saved to. Everything that reads a
/// level's project goes through `project`, so a level comes back with its edits when it is opened again.
#[derive(Default)]
pub struct Drafts(std::collections::HashMap<String, serde_json::Value>);

impl Drafts {
    /// The level's newest edits: the unsaved ones, else `editor_projects/<level>.json`, else null.
    pub fn project(&self, root: &Path, level: &str) -> serde_json::Value {
        if let Some(v) = self.0.get(level) {
            return v.clone();
        }
        std::fs::read_to_string(root.join("editor_projects").join(format!("{level}.json")))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(serde_json::Value::Null)
    }
}

struct Loaded {
    scene: Scene,
    /// the level's project file (null without one)
    saved: serde_json::Value,
    mesh: Option<Mesh>,
}

pub struct EditorPanel {
    /// the 2D-mode view of the level (ui/panels/editor2d.rs)
    pub view2d: crate::ui::panels::editor2d::View2D,
    maps: Vec<String>,
    selected_map: Option<String>,
    pub(super) scene: Option<Arc<Scene>>,
    original: Vec<SceneObject>,
    pub(super) selected_object: Option<usize>,
    pub camera: Camera,
    mesh: Option<Arc<Mesh>>,
    mesh_id: u64,
    loading: bool,
    pub(crate) status: String,
    rx: Receiver<Result<Loaded, String>>,
    dirty: bool,
    undo: Vec<Vec<SceneObject>>,
    redo: Vec<Vec<SceneObject>>,
    pub show_objects: bool,
    /// collision overlay (View > Collision)
    pub show_collision: bool,
    /// draw hero collision walls (`_chit.rcb`, attribute 0, red)
    pub show_coll_walls: bool,
    /// draw hero collision walkable floors (`_chit.rcb`, attribute != 0, teal)
    pub show_coll_floors: bool,
    /// also draw the monster walls (`_yhit.rcb`, what roaming symbols collide with)
    pub show_monster_walls: bool,
    /// draw user-added collision primitives (green)
    pub show_coll_added: bool,
    /// currently dragging the top-right Blender-style orientation gizmo to orbit
    orient_drag: bool,
    collision: Arc<Vec<crate::data::collision::Shape>>,
    collision_for: String,
    /// GPU wireframe of the retail collision shapes, rebuilt only when its key changes
    collision_gpu: Option<(u64, Arc<Vec<f32>>)>,
    /// the map's own (or a sibling's) background BCH for map animations, looked up once per level
    map_bch_for: Option<(String, Option<PathBuf>)>,
    pub collision_sel: Option<usize>,
    /// Active collision selection (existing shape or user-added primitive mesh)
    pub collision_pick: Option<collision_edit::CollisionPick>,
    /// Selected vertex indices on `collision_pick` (single vertex or vertex group)
    pub collision_verts: Vec<usize>,
    /// When clicking a vertex, also select coincident vertices at the same corner
    pub collision_weld: bool,
    /// Active 3D gizmo drag on a collision shape, mesh, or vertex group
    collision_gizmo: Option<collision_edit::CollisionGizmoDrag>,
    /// how far each collision shape has been moved (same order as `collision`), written by Save to mod
    collision_moves: Vec<[f32; 3]>,
    /// shapes removed from the level (Save to mod drops them from the collision file)
    collision_dropped: Vec<bool>,
    /// per-shape per-vertex delta overrides (same order as `collision`)
    collision_vertex_deltas: Vec<std::collections::BTreeMap<usize, [f32; 3]>>,
    /// user-added collision primitives (boxes, floors, walls, ramps); Save to mod appends them via `add_mesh`
    pub collision_meshes: Vec<collision_edit::CollisionMesh>,
    /// search filter for the Collision shape list in the Inspector
    pub collision_filter: String,
    /// `0` = All shapes, `1` = Added / Edited only
    pub collision_filter_mode: u8,
    /// Scene lighting editor state (BCH H3DLight overrides + live preview)
    pub lights: light_edit::LightState,
    /// Per-material UV transform & vertex glow/tint editor state
    pub materials: mat_edit::MatState,
    /// level slot the current level is cloned into (Level > Clone into slot)
    clone_target: String,
    /// edited conversation conditions: (region, character, conversation) -> [group, minimum, time mask, first-time byte]
    talk_edits: std::collections::BTreeMap<(i32, i64, u64), [u8; 4]>,
    /// the conditions last written to the mod (build/npc_conditions), to tell saved from pending edits
    talk_saved: std::collections::BTreeMap<(i32, i64, u64), [u8; 4]>,
    /// regions whose saved conditions were read back into talk_edits
    talk_loaded: std::collections::HashSet<i32>,
    /// characters whose dialogue structure is being rewritten (ui/panels/talk_edit.rs): (region, character id)
    pub(crate) talk_custom: std::collections::HashMap<(i32, i64), crate::ui::panels::talk_edit::Custom>,
    pub(crate) talk_custom_loaded: std::collections::HashSet<i32>,
    /// the event whose Yes / No steps are being edited
    pub(crate) event_edit: Option<crate::ui::panels::talk_edit::EventEdit>,
    /// the game's talk window (layout + fonts) for the dialogue previews
    pub talk_preview: crate::ui::talk_preview::TalkPreview,
    /// the line shown in the level view's dialogue window
    pub(crate) talk_focus: Option<TalkFocus>,
    /// show the dialogue window over the level view while an NPC is selected
    pub(crate) talk_overlay: bool,
    /// which mode's talk window the level-view dialogue window shows, when not the view's own
    talk_mode: Option<bool>,
    /// start of a Shift+drag box select in the viewport
    marquee: Option<egui::Pos2>,
    history_open: bool,
    /// nodes selected besides `selected_object` (Shift+click in the viewport); group move / delete act on all of them
    multi: Vec<usize>,
    multi_offset: [f32; 3],
    /// undo steps for collision edits (moves, deletes, added boxes); a drag counts as one step
    collision_undo: Vec<CollisionState>,
    collision_undo_open: bool,
    clone_open: bool,
    /// Level > New level window: a level with its own map id (tools/table_extend.py editor map)
    new_level_open: bool,
    new_level_title: String,
    pub show_bounds: bool,
    pub show_grid: bool,
    pub show_scene_dock: bool,
    /// Scene dock on the right, Inspector on the left
    pub swap_docks: bool,
    /// the level in front without unsaved edits; `None` until it is loaded
    clean: Option<Clean>,
    /// what differs from `clean`, in words
    unsaved_parts: Vec<&'static str>,
    /// something was clicked or typed since the last look at `clean`
    recheck: bool,
    /// show the Scene / Inspector dock as a free window instead of a side panel
    pub float_scene: bool,
    pub float_inspector: bool,
    pub show_inspector_dock: bool,
    pub show_axes: bool,
    pub wireframe: bool,
    pub flat: bool,
    pub snap: bool,
    pub snap_step: f32,
    /// Multiplier for 3D WASD/Space/Shift camera flight speed (default 1.0)
    pub fly_speed: f32,
    pub tool: Tool,
    pub show_labels: bool,
    tree_filter: String,
    /// show only the actors of this display-mode mask (entity class >> 8: 1 = 3D, 2 = 2D)
    layer_filter: Option<u32>,
    /// show only actors of this level group (top byte of key 60); None = all groups
    group_filter: Option<i64>,
    /// when a level group is selected, draw other groups as faint ghost dots instead of hiding them
    dim_other_groups: bool,
    collapsed: std::collections::HashSet<String>,
    tree_scroll: bool,
    pending_focus: bool,
    gizmo: Option<GizmoDrag>,
    /// Dragging a spawn point's walk-path waypoint or `spawn at` ring directly in 3D.
    walk_drag: Option<WalkPointDrag>,
    /// node whose inspector fields are currently being edited (one undo step per burst)
    edit_group: Option<usize>,
    /// Export/Save-to-mod workflow state (project JSON -> level3d.bxon -> PACK).
    tools: crate::ui::asset_jobs::AssetTools,
    /// other open levels, by id
    parked: std::collections::HashMap<String, Parked>,
    /// levels whose draft was saved in this session but not written to the mod
    not_in_mod: std::collections::BTreeSet<String>,
    /// levels (and "<level> events") that went into the mod since the project was opened
    saved_now: std::collections::BTreeSet<String>,
    /// levels of the mod that were not made here (`drafts::outside`): a save does not replace them unasked
    pub(crate) outside: std::collections::BTreeSet<String>,
    /// the ones of them the user said may be replaced
    replace_ok: std::collections::BTreeSet<String>,
    /// levels only the editor has
    not_in_game: std::collections::BTreeSet<String>,
    /// levels whose events are not in the mod, except the one in front
    events_wait: std::collections::BTreeSet<String>,
    /// name, map picture, music and the like brought back after a crash, until the level has loaded its own
    pub(crate) rescued: Option<crate::ui::recovery::Details>,
    /// the level file being written to the mod, and whether chest or monster group edits go with it
    staging: Option<(String, bool)>,
    /// their unsaved edits besides the objects (collision, lights, materials, 2D view)
    pub(crate) drafts: Drafts,
    /// real models drawn at actors (View > Models)
    pub show_models: bool,
    models: std::collections::HashMap<String, ModelState>,
    model_tx: std::sync::mpsc::Sender<(String, Result<Mesh, String>)>,
    model_rx: Receiver<(String, Result<Mesh, String>)>,
    /// model key -> (model name, source BCH) for animating it
    model_src: std::collections::HashMap<String, (String, PathBuf)>,
    /// idle actions of the placed characters (actor_anim.rs)
    pub(crate) actor_anims: actor_anim::ActorAnims,
    /// 3D map & prop material / visibility / embedded skeletal animations (data/scene_anim.rs)
    pub(crate) scene_anims: crate::data::scene_anim::SceneAnims,
    /// walkability check and level actions (level_tools.rs)
    pub(crate) level_tools: level_tools::LevelTools,
    /// bottom-screen map picture (level_map.rs)
    pub(crate) level_map: level_map::LevelMap,
    /// events, conditions, battle stage and music (level_events.rs)
    pub(crate) level_events: level_events::LevelEvents,
    /// the Level card of the inspector and its Save to mod sequence (level_card.rs)
    pub(crate) level_card: level_card::LevelCard,
    pub character_import: super::character_import::CharacterImportDialog,
}

impl Default for EditorPanel {
    fn default() -> Self {
        let model_channel = channel();
        Self {
            view2d: Default::default(),
            maps: Vec::new(),
            selected_map: None,
            scene: None,
            original: Vec::new(),
            selected_object: None,
            camera: Camera::default(),
            mesh: None,
            mesh_id: 0,
            loading: false,
            status: "Choose a map to begin.".into(),
            rx: channel().1,
            dirty: false,
            undo: Vec::new(),
            redo: Vec::new(),
            show_objects: true,
            show_collision: true,
            show_coll_walls: true,
            show_coll_floors: true,
            show_monster_walls: true,
            show_coll_added: true,
            orient_drag: false,
            collision: Arc::new(Vec::new()),
            collision_for: String::new(),
            collision_gpu: None,
            map_bch_for: None,
            collision_sel: None,
            collision_pick: None,
            collision_verts: Vec::new(),
            collision_weld: true,
            collision_gizmo: None,
            collision_moves: Vec::new(),
            collision_dropped: Vec::new(),
            collision_vertex_deltas: Vec::new(),
            collision_meshes: Vec::new(),
            collision_filter: String::new(),
            collision_filter_mode: 0,
            lights: light_edit::LightState::default(),
            materials: mat_edit::MatState::default(),
            clone_target: String::new(),
            talk_edits: std::collections::BTreeMap::new(),
            talk_saved: std::collections::BTreeMap::new(),
            talk_loaded: std::collections::HashSet::new(),
            talk_custom: Default::default(),
            talk_custom_loaded: Default::default(),
            event_edit: None,
            talk_preview: Default::default(),
            talk_focus: None,
            talk_overlay: true,
            talk_mode: None,
            marquee: None,
            history_open: false,
            multi: Vec::new(),
            multi_offset: [0.0; 3],
            collision_undo: Vec::new(),
            collision_undo_open: false,
            clone_open: false,
            new_level_open: false,
            new_level_title: String::new(),
            show_bounds: true,
            show_grid: true,
            show_scene_dock: true,
            swap_docks: false,
            float_scene: false,
            float_inspector: false,
            show_inspector_dock: true,
            show_axes: true,
            wireframe: false,
            flat: false,
            snap: true,
            snap_step: 0.25,
            fly_speed: 1.0,
            tool: Tool::Move,
            show_labels: false,
            tree_filter: String::new(),
            layer_filter: None,
            group_filter: None,
            dim_other_groups: false,
            collapsed: Default::default(),
            tree_scroll: false,
            pending_focus: false,
            gizmo: None,
            walk_drag: None,
            edit_group: None,
            tools: Default::default(),
            parked: Default::default(),
            clean: None,
            unsaved_parts: Vec::new(),
            recheck: false,
            not_in_mod: Default::default(),
            saved_now: Default::default(),
            outside: Default::default(),
            replace_ok: Default::default(),
            not_in_game: Default::default(),
            events_wait: Default::default(),
            rescued: None,
            staging: None,
            drafts: Default::default(),
            show_models: true,
            models: Default::default(),
            model_tx: model_channel.0,
            model_rx: model_channel.1,
            model_src: Default::default(),
            actor_anims: Default::default(),
            scene_anims: Default::default(),
            level_tools: Default::default(),
            level_map: Default::default(),
            level_events: Default::default(),
            level_card: Default::default(),
            character_import: Default::default(),
        }
    }
}

impl EditorPanel {
    /// The level open in the editor (file code, e.g. b004_001a).
    pub fn open_map(&self) -> Option<&str> {
        self.selected_map.as_deref()
    }

    /// The object selected in the level, for the Playtest panel's "start next to it": (level, position, readable label).
    pub fn test_target(&self) -> Option<(String, [f32; 3], String)> {
        let map = self.selected_map.clone()?;
        let o = self.scene.as_ref()?.objects.get(self.selected_object?)?;
        let label = if o.label.is_empty() { o.kind.replace('_', " ") } else { o.label.clone() };
        Some((map, o.position, label))
    }

    pub fn map_count(&self) -> usize {
        self.maps.len()
    }

    pub fn reset(&mut self) {
        self.tree_filter.clear();
        self.layer_filter = None;
        self.group_filter = None;
    }

    pub fn ensure_maps(&mut self, root: &Path) {
        load_entities(root);
        self.scan_maps(root);
    }

    /// Decoded levels; scanned lazily the first time the editor or project dock needs them.
    pub fn maps(&self) -> &[String] {
        &self.maps
    }

    /// Opens `map` the next time the editor is drawn.
    pub fn request(&mut self, root: &Path, map: &str) {
        if self.selected_map.as_deref() == Some(map) && self.scene.is_some() {
            return;
        }
        self.park_current(root);
        self.selected_map = Some(map.to_string());
        self.scene = None;
        self.loading = false;
    }

    /// Loads what belongs to the level in front besides its objects (collision, lights, materials) once per level.
    fn ensure_layers(&mut self, root: &Path) {
        let Some(level) = self.scene.as_ref().map(|s| s.id.clone()) else { return };
        if self.collision_for != level {
            let shapes = crate::data::collision::load(root, &level).unwrap_or_default();
            self.collision_moves = vec![[0.0; 3]; shapes.len()];
            self.collision_dropped = vec![false; shapes.len()];
            self.collision_vertex_deltas = vec![std::collections::BTreeMap::new(); shapes.len()];
            self.collision_meshes.clear();
            self.collision_undo.clear();
            self.collision = Arc::new(shapes);
            self.collision_for = level.clone();
            self.collision_sel = None;
            self.collision_pick = None;
            self.collision_verts.clear();
            self.collision_gizmo = None;
            self.level_tools.clear_walk();
            let project = self.drafts.project(root, &level);
            collision_edit::load_saved(&project, self);
        }
        self.lights.ensure_loaded(root, &level, &self.drafts);
        self.materials.ensure_loaded(root, &level, &self.drafts);
        let with_2d = self.view2d.holds(&level);
        if !self.dirty && self.clean.as_ref().is_none_or(|c| c.with_2d != with_2d) {
            self.clean = self.state_doc(root).map(|doc| Clean { doc, with_2d });
        }
    }

    /// Everything Save would write for the level in front, with the day and night colours all levels share.
    fn state_doc(&self, root: &Path) -> Option<serde_json::Value> {
        let (_, mut doc) = self.project_doc(root)?;
        doc["day_cycle"] = self.lights.day_cycle_entries().unwrap_or_default().into();
        Some(doc)
    }

    /// Undo, a reset or moving something back by hand can bring the level to where it was saved: then nothing is
    /// unsaved. Looks after a click or a key, one frame later, when its edit is done.
    pub fn check_unsaved(&mut self, ctx: &egui::Context, root: &Path) {
        if std::mem::take(&mut self.recheck) {
            self.compare_with_saved(root);
        }
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { .. } | egui::Event::PointerButton { pressed: false, .. }))) {
            self.recheck = true;
            ctx.request_repaint();
        }
    }

    fn compare_with_saved(&mut self, root: &Path) {
        if self.view2d.take_edited() {
            self.dirty = true;
        }
        if !self.dirty {
            self.unsaved_parts.clear();
            return;
        }
        let (Some(now), Some(clean)) = (self.state_doc(root), &self.clean) else { return };
        self.unsaved_parts = PARTS.iter().filter(|(key, _)| now[*key] != clean.doc[*key]).map(|(_, name)| *name).collect();
        self.unsaved_parts.dedup();
        if now == clean.doc {
            self.dirty = false;
            // an older copy from when this level was in the background
            if let Some(scene) = &self.scene {
                self.drafts.0.remove(&scene.id);
            }
        }
    }

    /// What is unsaved in a level, in words; empty before the first look.
    pub fn unsaved_parts(&self, level: &str) -> &[&'static str] {
        if self.scene.as_ref().is_some_and(|s| s.id == level) {
            return &self.unsaved_parts;
        }
        self.parked.get(level).map_or(&[], |p| &p.unsaved_parts)
    }

    /// Moves the level in front into the background, keeping its edits.
    fn park_current(&mut self, root: &Path) {
        if self.view2d.take_edited() {
            self.dirty = true;
        }
        if self.dirty && let Some((level, project)) = self.project_doc(root) {
            self.drafts.0.insert(level, project);
        }
        let (Some(map), Some(scene)) = (self.selected_map.clone(), self.scene.take()) else { return };
        self.parked.insert(
            map,
            Parked {
                scene,
                original: std::mem::take(&mut self.original),
                selected_object: self.selected_object.take(),
                camera: self.camera,
                mesh: self.mesh.take(),
                undo: std::mem::take(&mut self.undo),
                redo: std::mem::take(&mut self.redo),
                dirty: std::mem::replace(&mut self.dirty, false),
                status: std::mem::take(&mut self.status),
                clean: self.clean.take(),
                unsaved_parts: std::mem::take(&mut self.unsaved_parts),
            },
        );
        self.gizmo = None;
        self.edit_group = None;
    }

    /// Brings a parked level back; false when it was never opened.
    fn restore(&mut self, map: &str) -> bool {
        let Some(p) = self.parked.remove(map) else { return false };
        self.selected_map = Some(map.to_string());
        self.scene = Some(p.scene);
        self.original = p.original;
        self.selected_object = p.selected_object;
        self.camera = p.camera;
        self.mesh = p.mesh;
        self.mesh_id = crate::render::gpu::next_mesh_id();
        self.undo = p.undo;
        self.redo = p.redo;
        self.dirty = p.dirty;
        self.status = p.status;
        self.clean = p.clean;
        self.unsaved_parts = p.unsaved_parts;
        self.loading = false;
        true
    }

    /// Levels with edits that are not on disk yet (the one in front and the parked ones).
    pub fn unsaved_levels(&self) -> Vec<(String, usize)> {
        let mut out = Vec::new();
        if let Some(scene) = &self.scene {
            if self.dirty {
                out.push((scene.id.clone(), self.changed_objects().len()));
            }
        }
        for (id, p) in self.parked.iter().filter(|(_, p)| p.dirty) {
            out.push((id.clone(), changed_between(&p.scene.objects, &p.original).len()));
        }
        out.sort();
        out
    }

    /// Name, map picture, music and the like of the level in front that wait for a Save to mod. Events have a draft
    /// file of their own; everything else is gone when the app closes.
    pub fn unsaved_details(&self) -> Option<(String, Vec<&'static str>)> {
        if let Some(d) = &self.rescued {
            return Some((d.level.clone(), vec!["name, map or music"]));
        }
        let id = self.scene.as_ref()?.id.clone();
        let what: Vec<_> = level_card::pending(self).into_iter().filter(|w| *w != "events").collect();
        (!what.is_empty()).then_some((id, what))
    }

    /// Unsaved edits for the recovery file: the levels' project files, the day and night colours, and `unsaved_details`.
    #[allow(clippy::type_complexity)]
    pub(crate) fn rescue(&mut self, root: &Path) -> (std::collections::BTreeMap<String, serde_json::Value>, Option<serde_json::Value>, Option<crate::ui::recovery::Details>) {
        if self.view2d.take_edited() {
            self.dirty = true;
        }
        let mut levels: std::collections::BTreeMap<_, _> = self.parked.iter().filter(|(_, p)| p.dirty).map(|(id, _)| (id.clone(), self.drafts.project(root, id))).collect();
        if self.dirty {
            levels.extend(self.project_doc(root));
        }
        let day_cycle = self.lights.day_cycle_entries().filter(|e| !levels.is_empty() && !e.is_empty()).map(|e| serde_json::json!({ "entries": e }));
        (levels, day_cycle, self.rescued.clone().or_else(|| level_card::rescue(self)))
    }

    /// Edits from the recovery file become the level's draft; one that was there is copied to `old`.
    pub(crate) fn put_back(&mut self, root: &Path, old: &Path, level: &str, project: &serde_json::Value) -> Result<(), String> {
        crate::ui::recovery::keep(&root.join("editor_projects").join(format!("{level}.json")), old);
        write_project(root, level, &[], project)?;
        self.not_in_mod.insert(level.to_string());
        Ok(())
    }

    /// What was found at the start: drafts of an earlier session or an older version that the mod does not have.
    /// The look takes a moment; what was saved to the mod in the meantime is not waiting any more.
    pub fn drafts_found(&mut self, d: &dqxi_formats::drafts::Drafts) {
        (self.outside, self.not_in_game) = (d.outside.clone(), d.not_in_game.clone());
        self.not_in_mod.extend(d.levels.iter().filter(|l| !self.saved_now.contains(*l)).cloned());
        self.events_wait.extend(d.events.iter().filter(|l| !self.saved_now.contains(&format!("{l} events"))).cloned());
        // these went along with the first level
        if d.shared && self.saved_now.iter().all(|l| l.ends_with(" events")) {
            level_card::found_shared_drafts(&d.shared_what);
        }
    }

    /// Level edits that are safe in a draft but not in the mod.
    pub fn only_drafts(&self) -> Vec<String> {
        let unsaved = self.unsaved_levels();
        let mut out: Vec<String> = self
            .not_in_mod
            .iter()
            .filter(|id| !unsaved.iter().any(|(u, _)| u == *id) && !self.not_in_game.contains(*id))
            .map(|id| format!("{}: changes to the level", super::level_kind::readable_level(id, false)))
            .collect();
        if let Some(scene) = &self.scene
            && !self.not_in_game.contains(&scene.id)
            && level_card::pending(self).contains(&"events")
        {
            out.push(format!("{}: events", super::level_kind::readable_level(&scene.id, false)));
        }
        let front = self.scene.as_ref().map(|s| &s.id);
        out.extend(self.events_wait.iter().filter(|id| Some(*id) != front).map(|id| format!("{}: events", super::level_kind::readable_level(id, false))));
        if level_card::shared_drafts() {
            out.extend(level_card::shared_in_words());
        }
        out
    }

    /// The level in front has something the mod does not.
    fn front_waits(&self) -> bool {
        self.scene.as_ref().is_some_and(|s| self.dirty || self.not_in_mod.contains(&s.id) || !level_card::pending(self).is_empty() || level_card::shared_drafts())
    }

    /// Save All: every level with edits goes into its draft and from there into the mod.
    pub fn save_levels_to_mod(&mut self, root: &Path) {
        let front = self.scene.as_ref().map(|s| s.id.clone()).filter(|_| self.front_waits());
        self.save_all_levels(root);
        let failed: Vec<String> = self.unsaved_levels().into_iter().map(|(id, _)| id).collect();
        let front = front.filter(|id| !failed.contains(id));
        let mut others: Vec<String> = self.not_in_mod.iter().filter(|id| Some(*id) != front.as_ref() && !failed.contains(id)).cloned().collect();
        // chest and monster group edits go along with any level
        if front.is_none() && others.is_empty() && level_card::shared_drafts() {
            others.extend(self.parked.keys().find(|id| root.join("editor_projects").join(format!("{id}.json")).is_file()).cloned());
        }
        // chests and monster groups from an earlier session: any level with a draft takes them along
        if front.is_none() && others.is_empty() && level_card::shared_drafts() {
            others.extend(level_card::any_level(self, root));
        }
        if front.is_some() || !others.is_empty() || !self.events_wait.is_empty() {
            level_card::flush(self, root, front.into_iter().chain(others).collect());
        }
    }

    /// Writes the project file of every level that has unsaved edits.
    pub fn save_all_levels(&mut self, root: &Path) -> usize {
        let mut saved = 0;
        if self.dirty && self.save_project(root) {
            saved += 1;
        }
        let mut failed = Vec::new();
        for (id, p) in self.parked.iter_mut().filter(|(_, p)| p.dirty) {
            let project = self.drafts.project(root, id);
            match write_project(root, id, &p.scene.objects, &project) {
                Ok(_) => {
                    p.dirty = false;
                    // read again when it is opened
                    p.clean = None;
                    p.unsaved_parts.clear();
                    self.drafts.0.remove(id);
                    self.not_in_mod.insert(id.clone());
                    saved += 1;
                }
                Err(e) => failed.push(format!("{id}: {e}")),
            }
        }
        if saved > 0 {
            self.lights.save_day_cycle(root);
        }
        if !failed.is_empty() {
            self.status = failed.join("; ");
        }
        saved
    }

    /// Why levels are still unsaved after Save All.
    pub fn save_error(&self) -> Option<String> {
        (self.dirty || self.parked.values().any(|p| p.dirty)).then(|| self.status.clone())
    }

    pub fn revert_all(&mut self) {
        if self.scene.is_some() {
            self.begin_change();
            let original = self.original.clone();
            if let Some(s) = self.scene.as_mut().map(Arc::make_mut) {
                s.objects = original;
            }
        }
    }

    pub fn set_tool_by_name(&mut self, name: &str) {
        self.tool = match name {
            "select" => Tool::Select,
            "rotate" => Tool::Rotate,
            "scale" => Tool::Scale,
            _ => Tool::Move,
        };
    }

    fn can_undo_level(&self) -> bool {
        if self.view2d.on {
            return self.view2d.can_undo();
        }
        !self.undo.is_empty() || !self.collision_undo.is_empty() || !self.lights.undo.is_empty() || !self.materials.undo.is_empty()
    }

    fn can_redo_level(&self) -> bool {
        if self.view2d.on { self.view2d.can_redo() } else { !self.redo.is_empty() }
    }

    pub fn can_undo(&self) -> bool {
        self.can_undo_level() || self.events_shown() && self.level_events.undo_at().is_some()
    }

    pub fn can_redo(&self) -> bool {
        self.can_redo_level() || self.events_shown() && self.level_events.redo_at().is_some()
    }

    /// The event builder holds the events of the level in front.
    fn events_shown(&self) -> bool {
        self.scene.as_ref().is_some_and(|s| s.id == self.level_events.for_level)
    }

    fn level_steps(&self) -> usize {
        self.undo.len() + self.collision_undo.len() + self.lights.undo.len() + self.materials.undo.len() + self.view2d.steps()
    }

    /// Looks for an edit in the event builder and makes it an undo step.
    fn note_events(&mut self, control: Option<egui::Id>) {
        let steps = self.level_steps();
        if self.events_shown() && self.level_events.note(control, steps) {
            self.redo.clear();
            self.view2d.clear_redo();
        }
    }

    pub fn undo_action(&mut self) {
        self.note_events(None);
        let events = self.level_events.undo_at().filter(|_| self.events_shown());
        if events.is_some_and(|at| self.level_steps() <= at || !self.can_undo_level()) {
            self.level_events.step(true);
            return;
        }
        self.undo_level();
        self.level_events.level_stepped(self.level_steps());
    }

    pub fn redo_action(&mut self) {
        self.note_events(None);
        let events = self.level_events.redo_at().filter(|_| self.events_shown());
        if events.is_some_and(|at| self.level_steps() >= at || !self.can_redo_level()) {
            self.level_events.step(false);
            return;
        }
        self.redo_level();
        self.level_events.level_stepped(self.level_steps());
    }

    fn undo_level(&mut self) {
        if self.view2d.on {
            self.view2d.undo();
            return;
        }
        if self.materials.section_open && !self.materials.undo.is_empty() && self.selected_object.is_none() && self.collision_pick.is_none() {
            if self.materials.undo() {
                self.dirty = true;
            }
            return;
        }
        if self.lights.section_open && !self.lights.undo.is_empty() && self.selected_object.is_none() && self.collision_pick.is_none() {
            if self.lights.undo() {
                self.dirty = true;
            }
            return;
        }
        if (self.collision_pick.is_some() || self.undo.is_empty()) && !self.collision_undo.is_empty() {
            collision_edit::undo(self);
            return;
        }
        if let Some(prev) = self.undo.pop()
            && let Some(cur) = self.scene.as_mut().map(Arc::make_mut) {
                self.redo.push(cur.objects.clone());
                cur.objects = prev;
                self.dirty = true;
            }
        else if self.lights.undo() || self.materials.undo() {
            self.dirty = true;
        }
    }

    /// Jump back to the state *before* undo step `k` (0 = the oldest); the later states move to the redo stack.
    pub fn jump_to_step(&mut self, k: usize) {
        if k >= self.undo.len() {
            return;
        }
        let Some(cur) = self.scene.as_mut().map(Arc::make_mut) else { return };
        let later: Vec<Vec<SceneObject>> = self.undo.drain(k + 1..).collect();
        let target = self.undo.pop().unwrap_or_default();
        self.redo.push(cur.objects.clone());
        for state in later.into_iter().rev() {
            self.redo.push(state);
        }
        cur.objects = target;
        self.dirty = true;
    }

    /// Short description of what step `k` changed: nodes that differ between the state before it and the state after it.
    fn step_summary(&self, k: usize) -> String {
        let before = &self.undo[k];
        let after: &Vec<SceneObject> = if k + 1 < self.undo.len() { &self.undo[k + 1] } else { match self.scene.as_ref() { Some(s) => &s.objects, None => return String::new() } };
        let mut names = Vec::new();
        for (i, (a, b)) in before.iter().zip(after.iter()).enumerate() {
            if a.position != b.position || a.scale != b.scale || a.rotation != b.rotation || a.deleted != b.deleted || a.props != b.props {
                names.push(object_label(i, b));
            }
        }
        if after.len() > before.len() {
            names.push(format!("{} added", after.len() - before.len()));
        }
        match names.len() {
            0 => "no node change".into(),
            1 => names[0].clone(),
            n => format!("{} and {} more", names[0], n - 1),
        }
    }

    fn redo_level(&mut self) {
        if self.view2d.on {
            self.view2d.redo();
            return;
        }
        if let Some(next) = self.redo.pop()
            && let Some(cur) = self.scene.as_mut().map(Arc::make_mut) {
                self.undo.push(cur.objects.clone());
                cur.objects = next;
                self.dirty = true;
            }
    }

    pub fn level_open(&self) -> bool {
        self.scene.is_some()
    }

    fn scan_maps(&mut self, root: &Path) {
        if !self.maps.is_empty() {
            return;
        }
        load_labels(root);
        super::level_kind::ensure_loaded(root);
        let dir = root.join("game_assets/maps");
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.join("scene.json").is_file()
                    && let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        self.maps.push(name.to_string());
                    }
            }
        }
        self.maps.sort();
        if self.maps.is_empty() {
            self.status = "No decoded maps. Run: dqxi maps-export --all".into();
        }
    }

    /// Reloads the current level's 3D background mesh in place (keeps camera & edits).
    pub(super) fn reload_mesh(&mut self, root: &Path) {
        let Some(scene) = self.scene.as_ref() else { return };
        let path = scene
            .background_bch
            .as_deref()
            .and_then(|bch| background_obj(root, &scene.id, bch))
            .or_else(|| sibling_background(root, &scene.id));
        if let Some(p) = path
            && let Ok(m) = crate::render::mesh::load_obj(&p) {
                self.scene_anims.clear_skin(&format!("map:{}", scene.id));
                self.mesh = Some(Arc::new(m));
                self.mesh_id = crate::render::gpu::next_mesh_id();
            }
    }

    fn select(&mut self, root: &Path, pool: &crate::utils::Pool, map: &str) {
        if self.scene.is_some() && self.selected_map.as_deref() != Some(map) {
            self.park_current(root);
        }
        if self.restore(map) {
            return;
        }
        self.selected_map = Some(map.to_string());
        self.scene = None;
        self.mesh = None;
        self.selected_object = None;
        self.gizmo = None;
        self.edit_group = None;
        self.undo.clear();
        self.redo.clear();
        self.dirty = false;
        self.clean = None;
        self.unsaved_parts.clear();
        self.loading = true;
        self.status = format!("Loading {map}\u{2026}");
        let scene_path = root.join("game_assets/maps").join(map).join("scene.json");
        let root = root.to_path_buf();
        let map_name = map.to_string();
        let (tx, rx) = channel();
        self.rx = rx;
        pool.submit(move || {
            let result = (|| -> Result<Loaded, String> {
                let text = std::fs::read_to_string(&scene_path)
                    .map_err(|e| format!("read {}: {e}", scene_path.shown()))?;
                let mut scene: Scene = serde_json::from_str(&text)
                    .map_err(|e| format!("parse {}: {e}", scene_path.shown()))?;
                // characters' walk paths straight from the level file (scene.json files predate them)
                if let Ok(raw) = std::fs::read(root.join(scene.source.replace('\\', "/"))) {
                    attach_npc_paths(&raw, &mut scene.objects);
                }
                let mut mesh = scene
                    .background_bch
                    .as_deref()
                    .and_then(|bch| background_obj(&root, &map_name, bch))
                    .and_then(|path| crate::render::mesh::load_obj(&path).ok());
                if mesh.is_none() {
                    // b/c/d variants are overlays of the same room and usually have no background of their own:
                    // show the sibling's room, the way collision::load already does for the wall shapes
                    mesh = sibling_background(&root, &map_name).and_then(|path| crate::render::mesh::load_obj(&path).ok());
                }
                let saved = Drafts::default().project(&root, &map_name);
                Ok(Loaded { scene, saved, mesh })
            })();
            let _ = tx.send(result);
        });
    }

    fn poll(&mut self) {
        let Ok(result) = self.rx.try_recv() else { return };
        self.loading = false;
        match result {
            Ok(mut loaded) => {
                self.original = loaded.scene.objects.clone();
                restore_objects(&loaded.saved, &mut loaded.scene.objects);
                let count = loaded.scene.objects.len();
                self.status = match &loaded.mesh {
                    Some(mesh) => format!(
                        "{} objects  \u{b7}  {} tris  \u{b7}  {}",
                        human_count(count),
                        human_count(mesh.triangle_count),
                        human_size(mesh.vertices.len() as u64 * 4 + mesh.indices.len() as u64 * 4)
                    ),
                    None => format!(
                        "{} objects  \u{b7}  no 3D room",
                        human_count(count)
                    ),
                };
                if let Some(mesh) = &loaded.mesh {
                    self.camera.frame(&mesh.bounds);
                    self.mesh = Some(Arc::new(mesh.clone()));
                    self.mesh_id = crate::render::gpu::next_mesh_id();
                } else if let Some(bounds) = object_bounds(&loaded.scene.objects) {
                    // no background mesh: frame the markers and show an empty floor
                    self.camera.frame(&bounds);
                    self.mesh = Some(Arc::new(placeholder_mesh(&loaded.scene.id, bounds)));
                    self.mesh_id = crate::render::gpu::next_mesh_id();
                }
                // index or object id (e.g. g_0x88C)
                if let Ok(v) = std::env::var("DQXI_EDITOR_SELECT") {
                    self.selected_object = match v.parse::<usize>() {
                        Ok(i) => Some(i).filter(|i| *i < loaded.scene.objects.len()),
                        Err(_) => loaded.scene.objects.iter().position(|o| o.id == v),
                    };
                }
                // Default to 3D-mode actors when a map mixes 3D-only and 2D-only copies, and to the first
                // story level group when a map has multiple overlapping story groups (e.g. Cobblestone's 12 groups).
                let mixed_layers = loaded.scene.objects.iter().filter_map(actor_layer).any(|m| m != 3);
                self.layer_filter = if mixed_layers { Some(1) } else { None };
                let groups = actor_groups_of(&loaded.scene, self.layer_filter);
                self.group_filter = if groups.len() > 1 && self.selected_object.is_none() {
                    Some(groups[0].0)
                } else {
                    None
                };
                // scripted shots: DQXI_EDITOR_CAM="x,y,z,distance,azimuth,elevation"
                if let Ok(v) = std::env::var("DQXI_EDITOR_CAM") {
                    let f: Vec<f32> = v.split(',').filter_map(|t| t.trim().parse().ok()).collect();
                    if f.len() == 6 {
                        self.camera.target = Vec3::new(f[0], f[1], f[2]);
                        self.camera.distance = f[3];
                        self.camera.azimuth = f[4];
                        self.camera.elevation = f[5];
                    }
                }
                if std::env::var("DQXI_EDITOR_FOCUS").is_ok() {
                    let scene = loaded.scene.clone();
                    self.focus_selection(&scene);
                   
                }
                self.scene = Some(Arc::new(loaded.scene));
                self.clean = None;
            }
            Err(e) => {
                self.status = e;
            }
        }
    }

    fn edits(&self) -> Vec<(String, f32)> {
        match &self.scene {
            Some(scene) => edits_between(&scene.objects, &self.original),
            None => Vec::new(),
        }
    }

    /// Id and project file content of the level in front, with every layer. A layer that is not loaded for this level
    /// (the 2D view of a level only seen in 3D) keeps what the project has.
    fn project_doc(&self, root: &Path) -> Option<(String, serde_json::Value)> {
        let scene = self.scene.as_ref()?;
        let mut doc = objects_project(scene, &self.original);
        let old = self.drafts.project(root, &scene.id);
        if self.collision_for == scene.id {
            (doc["collision"], doc["collision_meshes"]) = collision_project(
                &self.collision,
                &self.collision_moves,
                &self.collision_dropped,
                &self.collision_vertex_deltas,
                &self.collision_meshes,
            );
        } else {
            for key in ["collision", "collision_boxes", "collision_meshes"] {
                if old[key].is_array() {
                    doc[key] = old[key].clone();
                }
            }
        }
        if self.lights.loaded_for == scene.id {
            doc["lights"] = self.lights.project_json().into();
        } else if old["lights"].is_array() {
            doc["lights"] = old["lights"].clone();
        }
        if self.materials.loaded_for == scene.id {
            doc["materials"] = self.materials.project_json(self.mesh.as_deref()).into();
        } else if old["materials"].is_array() {
            doc["materials"] = old["materials"].clone();
        }
        doc["level2d"] = self.view2d.project_section(&scene.id).unwrap_or_else(|| old["level2d"].clone());
        Some((scene.id.clone(), doc))
    }

    /// Writes the project file of the level in front; false when that did not work (`status` says why).
    fn save_project(&mut self, root: &Path) -> bool {
        let Some((id, doc)) = self.project_doc(root) else { return false };
        self.lights.save_day_cycle(root);
        let objects = self.scene.as_ref().map_or(&[][..], |s| &s.objects);
        match write_project(root, &id, objects, &doc) {
            Ok(path) => {
                self.drafts.0.remove(&id);
                self.not_in_mod.insert(id);
                self.dirty = false;
                self.unsaved_parts.clear();
                self.clean = self.state_doc(root).map(|doc| Clean { doc, with_2d: self.view2d.holds(&self.scene.as_ref().map_or("", |s| &s.id)) });
                self.status = format!("Saved project {path}");
                true
            }
            Err(e) => {
                self.status = e;
                false
            }
        }
    }

    fn export_patch(&mut self, root: &Path) {
        let Some(scene) = &self.scene else { return };
        if let Err(e) = validate_objects(&scene.objects) {
            self.status = e;
            return;
        }
        let source = root.join(&scene.source);
        let mut bytes = match std::fs::read(&source) {
            Ok(b) => b,
            Err(e) => {
                self.status = format!("Cannot read {}: {e}", source.shown());
                return;
            }
        };
        let edits = self.edits();
        if let Err(e) = apply_float_edits(&mut bytes, &edits) {
            self.status = e;
            return;
        }
        let out = root
            .join("game_assets/maps")
            .join(&scene.id)
            .join("level3d.patched.bxon");
        match std::fs::write(&out, &bytes) {
            Ok(()) => {
                self.dirty = false;
                self.status = format!(
                    "Exported {} float edits to {} (same size: {})",
                    edits.len(),
                    out.shown(),
                    bytes.len() == std::fs::metadata(&source).map(|m| m.len() as usize).unwrap_or(0)
                );
            }
            Err(e) => self.status = format!("Export failed: {e}"),
        }
    }
    /// Save to mod for a level that was made elsewhere, once the user said so. A copy of it is kept.
    pub(crate) fn replace_built_level(&mut self, root: &Path) {
        let Some(map) = self.scene.as_ref().map(|s| s.id.clone()) else { return };
        match dqxi_formats::drafts::keep_level(root, &map) {
            Ok(backup) => {
                self.replace_ok.insert(map);
                self.save_to_mod(root);
                self.status = format!("Saving to the mod\u{2026} The level as it was is in {backup}");
            }
            Err(e) => self.status = format!("Not saved, because no copy of the level could be made: {e}"),
        }
    }

    /// Writes the project and stages `mod/romfs/level3d/<map>.pack` in one go.
    pub fn save_to_mod(&mut self, root: &Path) {
        let Some(scene) = &self.scene else { return };
        let map = scene.id.clone();
        if !self.save_project(root) {
            return;
        }
        let project = root.join("editor_projects").join(format!("{map}.json"));
        if !project.is_file() {
            self.status = "project file was not written".into();
            return;
        }
        // level name, map picture, music, battle place and events go first, then the level file (level_card.rs)
        level_card::flush(self, root, vec![map]);
    }
}

fn object_bounds(objects: &[SceneObject]) -> Option<crate::render::mesh::Bounds> {
    let mut it = objects.iter().filter(|o| o.position.iter().all(|v| v.is_finite() && v.abs() < 1e6));
    let first = it.next()?;
    let mut min = Vec3::new(first.position[0], first.position[1], first.position[2]);
    let mut max = min;
    for o in it {
        min = Vec3::new(min.x.min(o.position[0]), min.y.min(o.position[1]), min.z.min(o.position[2]));
        max = Vec3::new(max.x.max(o.position[0]), max.y.max(o.position[1]), max.z.max(o.position[2]));
    }
    // never frame a single point from inside it
    let pad = Vec3::new(2.0, 2.0, 2.0);
    Some(crate::render::mesh::Bounds { min: min.sub(pad), max: max.add(pad) })
}

/// A zero-area triangle that makes the viewport draw its grid and axes for levels
/// that have no converted background mesh.
fn placeholder_mesh(name: &str, bounds: crate::render::mesh::Bounds) -> Mesh {
    use crate::render::mesh::STRIDE;
    let c = bounds.center();
    let mut vertices = vec![0.0f32; 3 * STRIDE];
    for v in 0..3 {
        vertices[v * STRIDE] = c.x;
        vertices[v * STRIDE + 1] = bounds.min.y;
        vertices[v * STRIDE + 2] = c.z;
        vertices[v * STRIDE + 4] = 1.0;
        vertices[v * STRIDE + 10] = 1.0;
        vertices[v * STRIDE + 11] = 1.0;
        vertices[v * STRIDE + 12] = 1.0;
        vertices[v * STRIDE + 13] = 1.0;
    }
    Mesh {
        name: name.to_string(),
        material: String::new(),
        color: [0.5, 0.5, 0.5],
        vertices,
        indices: vec![0, 1, 2],
        groups: Vec::new(),
        vertex_count: 3,
        triangle_count: 0,
        parts: 1,
        bounds,
        raw_bounds: bounds,
        non_finite: 0,
        outliers: 0,
    }
}

fn original_by_id(original: &[SceneObject]) -> std::collections::HashMap<&str, &SceneObject> {
    original.iter().map(|o| (o.id.as_str(), o)).collect()
}

/// Nodes that differ from the retail file: moved, added or deleted.
fn changed_between(objects: &[SceneObject], original: &[SceneObject]) -> Vec<usize> {
    let by_id = original_by_id(original);
    objects
        .iter()
        .enumerate()
        .filter(|(_, o)| match by_id.get(o.id.as_str()) {
            None => !o.deleted,
            Some(orig) => {
                o.deleted != orig.deleted
                    || o.position != orig.position
                    || o.scale != orig.scale
                    || o.rotation != orig.rotation
                    || o.props.iter().zip(orig.props.iter()).any(|(a, b)| a.value != b.value)
                    || o.npc_path != orig.npc_path
            }
        })
        .map(|(i, _)| i)
        .collect()
}

fn edits_between(objects: &[SceneObject], original: &[SceneObject]) -> Vec<(String, f32)> {
    let by_id = original_by_id(original);
    let mut out = Vec::new();
    for obj in objects.iter().filter(|o| !o.deleted && o.new_from.is_none()) {
        let Some(orig) = by_id.get(obj.id.as_str()) else { continue };
        for i in 0..3 {
            if (obj.position[i] - orig.position[i]).abs() > 1e-6 {
                if let Some(off) = obj.field_offsets.position.get(i) {
                    out.push((off.clone(), obj.position[i]));
                }
                if let Some(off) = obj.field_offsets.position_shadow.get(i)
                    && !off.is_empty() {
                        out.push((off.clone(), obj.position[i]));
                    }
            }
            if (obj.scale[i] - orig.scale[i]).abs() > 1e-6
                && let Some(off) = obj.field_offsets.scale.get(i) {
                    out.push((off.clone(), obj.scale[i]));
                }
            if (obj.rotation[i] - orig.rotation[i]).abs() > 1e-6
                && let Some(off) = obj.field_offsets.rotation.get(i) {
                    out.push((off.clone(), obj.rotation[i]));
                }
        }
    }
    out
}

/// A spawn point's walk path / fixed spawn position prop ("walk 2 z", "spawn at x"): (point index or None, axis).
fn walk_axis(name: &str) -> Option<(Option<usize>, usize)> {
    let axis = match name.rsplit(' ').next()? {
        "x" => 0,
        "y" => 1,
        "z" => 2,
        _ => return None,
    };
    if name.starts_with("spawn at ") {
        return Some((None, axis));
    }
    let n: usize = name.strip_prefix("walk ")?.split(' ').next()?.parse().ok()?;
    Some((Some(n.checked_sub(1)?), axis))
}

/// Walk path points of a monster spawn point (tools/map_tool.py "walk N x/y/z"), in order.
pub fn walk_points(obj: &SceneObject) -> Vec<[f32; 3]> {
    let mut pts: Vec<[f32; 3]> = Vec::new();
    for p in &obj.props {
        if let Some((Some(i), a)) = walk_axis(&p.name) {
            if pts.len() <= i {
                pts.resize(i + 1, [0.0; 3]);
            }
            pts[i][a] = f32::from_bits(p.value as u32);
        }
    }
    pts
}

/// Fixed spawn position of a monster spawn point ("spawn at x/y/z"), if it has one.
pub fn spawn_at(obj: &SceneObject) -> Option<[f32; 3]> {
    let mut out = [0.0; 3];
    let mut n = 0;
    for p in &obj.props {
        if let Some((None, a)) = walk_axis(&p.name) {
            out[a] = f32::from_bits(p.value as u32);
            n += 1;
        }
    }
    (n == 3).then_some(out)
}

/// Props the Walk path section shows instead of the generic list.
fn is_walk_prop(p: &Prop) -> bool {
    walk_axis(&p.name).is_some() || p.name == "walk mode" || p.name.starts_with("anchor ")
}

const ANCHOR: [&str; 3] = ["anchor x", "anchor y", "anchor z"];

/// Move walk paths and fixed spawn positions along with their spawn point: shift by position - anchor, then anchor =
/// position. The anchor props are never written, so a moved point saves its shifted path (and undo restores both).
pub fn sync_walk_anchors(objects: &mut [SceneObject]) -> bool {
    let mut moved = false;
    for obj in objects.iter_mut().filter(|o| o.kind == "monster_spawn") {
        let mut anchor = [0.0f32; 3];
        let mut n = 0;
        for p in &obj.props {
            if let Some(a) = ANCHOR.iter().position(|k| *k == p.name) {
                anchor[a] = f32::from_bits(p.value as u32);
                n += 1;
            }
        }
        if n != 3 {
            continue;
        }
        let d = [obj.position[0] - anchor[0], obj.position[1] - anchor[1], obj.position[2] - anchor[2]];
        if d.iter().all(|v| v.abs() < 1e-5) {
            continue;
        }
        moved = true;
        let pos = obj.position;
        for p in obj.props.iter_mut() {
            if let Some((_, a)) = walk_axis(&p.name) {
                p.value = (f32::from_bits(p.value as u32) + d[a]).to_bits() as i64;
            } else if let Some(a) = ANCHOR.iter().position(|k| *k == p.name) {
                p.value = pos[a].to_bits() as i64;
            }
        }
    }
    moved
}

/// Read the walk path (actor +0x10) of every retail character record from the level file.
pub fn attach_npc_paths(raw: &[u8], objects: &mut [SceneObject]) {
    for o in objects.iter_mut().filter(|o| o.kind == "actor" && o.shape == 100 && o.new_from.is_none()) {
        let Ok(off) = usize::from_str_radix(o.record_offset.trim_start_matches("0x"), 16) else { continue };
        o.npc_path = dqxi_formats::npc_path::read(raw, off, dqxi_formats::npc_path::Dim::D3);
        o.path_anchor = o.npc_path.as_ref().map(|_| o.position);
    }
}

/// A character's walk path moves with the character: shift by position - anchor, then anchor = position.
pub fn sync_npc_paths(objects: &mut [SceneObject]) -> bool {
    let mut moved = false;
    for o in objects.iter_mut() {
        let Some(path) = o.npc_path.as_mut() else { continue };
        let anchor = *o.path_anchor.get_or_insert(o.position);
        let d = [o.position[0] - anchor[0], o.position[1] - anchor[1], o.position[2] - anchor[2]];
        if d.iter().all(|v| v.abs() < 1e-6) {
            continue;
        }
        for p in &mut path.points {
            for a in 0..3 {
                p.pos[a] += d[a];
            }
        }
        o.path_anchor = Some(o.position);
        moved = true;
    }
    moved
}

/// Points drawn and dragged in the 3D view: a monster spawn's walk path or a character's walk path.
fn path_points(obj: &SceneObject) -> Vec<[f32; 3]> {
    if obj.kind == "monster_spawn" {
        return walk_points(obj);
    }
    match &obj.npc_path {
        Some(p) if obj.kind == "actor" && super::npc_walk::show_paths() => p.points.iter().map(|q| q.pos).collect(),
        _ => Vec::new(),
    }
}

/// Edited typed properties of retail records: (offset, type, value).
fn prop_edits_between(objects: &[SceneObject], original: &[SceneObject]) -> Vec<(String, String, i64)> {
    let by_id = original_by_id(original);
    let mut out = Vec::new();
    for obj in objects.iter().filter(|o| !o.deleted && o.new_from.is_none()) {
        let Some(orig) = by_id.get(obj.id.as_str()) else { continue };
        for (p, q) in obj.props.iter().zip(orig.props.iter()) {
            if p.editable && p.value != q.value {
                out.push((p.offset.clone(), p.ty.clone(), p.value));
            }
        }
    }
    out
}

/// One kind of object the Add menu offers: a record of another level (`game_assets/maps/donors.json`).
#[derive(Clone, Debug, Deserialize)]
pub struct Donor {
    pub title: String,
    pub level: String,
    pub object: SceneObject,
}

static DONORS: crate::data::reload_cell::ReloadCell<Vec<Donor>> = crate::data::reload_cell::ReloadCell::new();

fn donors(root: &Path) -> &'static [Donor] {
    DONORS.get_or_init(|| {
        std::fs::read_to_string(root.join("game_assets/maps/donors.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| serde_json::from_value::<Vec<Donor>>(v["donors"].clone()).ok())
            .unwrap_or_default()
    })
}

/// Structural changes for `tools/level_records.py`: duplicates first, then deletes.
fn ops_between(objects: &[SceneObject], original: &[SceneObject]) -> Vec<serde_json::Value> {
    let by_id = original_by_id(original);
    let mut ops = Vec::new();
    for o in objects.iter().filter(|o| !o.deleted) {
        // a record brought in from another level: "import:<level>:<offset there>:<a record of the target container>"
        if let Some(rest) = o.new_from.as_deref().and_then(|s| s.strip_prefix("import:")) {
            let mut parts = rest.split(':');
            let (level, offset, anchor) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            ops.push(serde_json::json!({
                "op": "import",
                "donor": level,
                "offset": offset,
                "anchor": if anchor.is_empty() { serde_json::Value::Null } else { serde_json::Value::String(anchor.to_string()) },
                "with": o.companion.iter().collect::<Vec<_>>(),
                "shape": o.shape,
                "set": {
                    "position": o.position,
                    "scale": o.scale,
                    "rotation": o.rotation,
                    "props": o.props.iter().filter(|p| p.editable).map(|p| (p.name.clone(), p.value)).collect::<std::collections::BTreeMap<_, _>>(),
                },
            }));
            if o.kind == "actor" && o.shape == 100
                && let Some(last) = ops.last_mut()
            {
                // the donor's path is in the donor level's coordinates: replace it (null = none)
                last["path"] = serde_json::to_value(&o.npc_path).unwrap_or_default();
            }
            continue;
        }
        if let Some(src) = &o.new_from {
            ops.push(serde_json::json!({
                "op": "duplicate",
                "offset": src,
                "shape": o.shape,
                "set": {
                    "position": o.position,
                    "scale": o.scale,
                    "rotation": o.rotation,
                    "props": o.props.iter().filter(|p| p.editable).map(|p| (p.name.clone(), p.value)).collect::<std::collections::BTreeMap<_, _>>(),
                },
            }));
            let source_path = objects.iter().chain(original.iter()).find(|s| &s.record_offset == src && s.new_from.is_none()).and_then(|s| s.npc_path.clone());
            if o.kind == "actor" && o.shape == 100 && o.npc_path != source_path
                && let Some(last) = ops.last_mut()
            {
                last["path"] = serde_json::to_value(&o.npc_path).unwrap_or_default();
            }
        }
    }
    for o in objects.iter().filter(|o| o.deleted && by_id.contains_key(o.id.as_str())) {
        ops.push(serde_json::json!({"op": "delete", "offset": o.record_offset}));
    }
    // characters' walk paths last (records moved by the operations above are followed)
    for o in objects.iter().filter(|o| !o.deleted && o.new_from.is_none() && o.kind == "actor") {
        if let Some(r) = by_id.get(o.id.as_str())
            && r.npc_path != o.npc_path
        {
            ops.push(serde_json::json!({"op": "npc_path", "offset": o.record_offset, "path": o.npc_path}));
        }
    }
    ops
}

/// Project file content (`editor_projects/<level>.json`) of a level's objects, plus the byte edits they imply; the
/// other layers are empty (`EditorPanel::project_doc` fills them).
fn objects_project(scene: &Scene, original: &[SceneObject]) -> serde_json::Value {
    let mut edits: Vec<serde_json::Value> = edits_between(&scene.objects, original)
        .into_iter()
        .map(|(offset, value)| serde_json::json!({"offset": offset, "value": value}))
        .collect();
    edits.extend(
        prop_edits_between(&scene.objects, original)
            .into_iter()
            .map(|(offset, ty, value)| {
                if ty == "f32" {
                    // float props carry their bits in `value`; the project file takes the float
                    serde_json::json!({"offset": offset, "type": ty, "value": f32::from_bits(value as u32) as f64})
                } else {
                    serde_json::json!({"offset": offset, "type": ty, "value": value})
                }
            }),
    );
    serde_json::json!({
        "format": "DQXI_LEVEL_EDIT",
        "map": scene.id,
        "source": scene.source,
        "objects": scene.objects,
        "edits": edits,
        "ops": ops_between(&scene.objects, original),
        "collision": [],
        "collision_boxes": [],
        "collision_meshes": [],
        "lights": [],
        "materials": [],
        "level2d": null,
    })
}

/// Puts the object edits of a project file (`objects_project`) back into the objects of the game's level.
fn restore_objects(project: &serde_json::Value, objects: &mut Vec<SceneObject>) {
    let at = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok();
    let list = |key: &str| project[key].as_array().cloned().unwrap_or_default();
    let edits: std::collections::HashMap<u32, serde_json::Value> = list("edits").into_iter().filter_map(|e| Some((at(e["offset"].as_str()?)?, e["value"].clone()))).collect();
    let saved: Vec<SceneObject> = list("objects").into_iter().filter_map(|o| serde_json::from_value(o).ok()).collect();
    let ops = list("ops");
    let op = |kind: &str, offset: &str| ops.iter().find(|o| o["op"] == kind && o["offset"] == offset);
    for o in objects.iter_mut() {
        let f = &o.field_offsets;
        for (values, offsets) in [(&mut o.position, &f.position), (&mut o.scale, &f.scale), (&mut o.rotation, &f.rotation)] {
            for (v, offset) in values.iter_mut().zip(offsets) {
                if let Some(new) = at(offset).and_then(|a| edits.get(&a)?.as_f64()) {
                    *v = new as f32;
                }
            }
        }
        for p in o.props.iter_mut().filter(|p| p.editable) {
            if let Some(new) = at(&p.offset).and_then(|a| edits.get(&a)) {
                p.value = if p.ty == "f32" { new.as_f64().map(|v| (v as f32).to_bits() as i64) } else { new.as_i64() }.unwrap_or(p.value);
            }
        }
        o.deleted = match saved.iter().find(|s| s.id == o.id) {
            Some(s) => s.deleted,
            None => op("delete", &o.record_offset).is_some(),
        };
        if o.kind == "actor"
            && let Some(path) = op("npc_path", &o.record_offset)
        {
            o.npc_path = serde_json::from_value(path["path"].clone()).unwrap_or_default();
        }
    }
    objects.extend(saved.into_iter().filter(|o| o.new_from.is_some()));
}

/// The `collision` and `collision_meshes` lists of a project file.
fn collision_project(
    shapes: &[crate::data::collision::Shape],
    collision: &[[f32; 3]],
    dropped: &[bool],
    vertex_deltas: &[std::collections::BTreeMap<usize, [f32; 3]>],
    meshes: &[collision_edit::CollisionMesh],
) -> (serde_json::Value, serde_json::Value) {
    let shapes: Vec<serde_json::Value> = collision
        .iter()
        .enumerate()
        .filter(|(i, d)| {
            d.iter().any(|v| v.abs() > 1e-6)
                || dropped.get(*i).copied().unwrap_or(false)
                || vertex_deltas.get(*i).is_some_and(|m| !m.is_empty())
        })
        // "file": chit (hero) or yhit (monsters); "shape": the index inside that file
        .map(|(i, d)| {
            let (file, index) = shapes.get(i).map(|s| (s.layer.file(), s.index)).unwrap_or(("chit", i));
            let vds: serde_json::Map<String, serde_json::Value> = vertex_deltas
                .get(i)
                .map(|m| {
                    m.iter()
                        .map(|(k, v)| (k.to_string(), serde_json::json!(v)))
                        .collect()
                })
                .unwrap_or_default();
            let mut obj = serde_json::json!({"file": file, "shape": index, "delta": d, "drop": dropped.get(i).copied().unwrap_or(false)});
            if !vds.is_empty() {
                obj["vertex_deltas"] = serde_json::Value::Object(vds);
            }
            obj
        })
        .collect();
    let meshes: Vec<serde_json::Value> = meshes
        .iter()
        .map(|m| {
            let mut files = Vec::new();
            if m.hero { files.push("chit"); }
            if m.monster { files.push("yhit"); }
            serde_json::json!({
                "name": m.name,
                "verts": m.vertices,
                "tris": m.triangles,
                "attribute": m.attribute,
                "files": files,
            })
        })
        .collect();
    (shapes.into(), meshes.into())
}

/// Writes a level's project file and returns its path.
fn write_project(root: &Path, level: &str, objects: &[SceneObject], project: &serde_json::Value) -> Result<String, String> {
    validate_objects(objects)?;
    let dir = root.join("editor_projects");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("{level}.json"));
    serde_json::to_string_pretty(project)
        .map_err(|e| e.to_string())
        .and_then(|text| std::fs::write(&path, text).map_err(|e| e.to_string()))
        .map_err(|e| format!("Save failed: {e}"))?;
    Ok(path.shown())
}

pub fn validate_objects(objects: &[SceneObject]) -> Result<(), String> {
    for obj in objects {
        if obj.position.iter().chain(obj.scale.iter()).chain(obj.rotation.iter()).any(|v| !v.is_finite()) {
            return Err(format!("{} has a non-finite transform", obj.id));
        }
        if obj.npc_path.as_ref().is_some_and(|p| p.points.iter().any(|q| !q.pos.iter().chain([q.facing, q.wait].iter()).all(|v| v.is_finite()))) {
            return Err(format!("{} has a walk path point that is not a number", obj.id));
        }
        if obj.scale.iter().any(|v| v.abs() > 1e7) || obj.position.iter().any(|v| v.abs() > 1e7) {
            return Err(format!("{} has an implausible transform", obj.id));
        }
    }
    Ok(())
}

pub fn apply_float_edits(bytes: &mut [u8], edits: &[(String, f32)]) -> Result<usize, String> {
    for (off, value) in edits {
        let parsed = u32::from_str_radix(off.trim_start_matches("0x"), 16)
            .map_err(|_| format!("invalid offset {off}"))? as usize;
        if parsed + 4 > bytes.len() {
            return Err(format!("offset 0x{parsed:X} outside {} byte buffer", bytes.len()));
        }
        bytes[parsed..parsed + 4].copy_from_slice(&value.to_le_bytes());
    }
    Ok(edits.len())
}

/// Background mesh of the level whose 3D room this one shows (`level_map`), when that is another one.
fn sibling_background(root: &Path, map: &str) -> Option<PathBuf> {
    let name = dqxi_formats::level_write::Rooms::read(root).of(map).filter(|n| n != map)?;
    background_obj(root, &name, &room_bch(root, &name)?)
}

/// `background_bch` of a level's scene.json.
fn room_bch(root: &Path, name: &str) -> Option<String> {
    let text = std::fs::read_to_string(root.join("game_assets/maps").join(name).join("scene.json")).ok()?;
    serde_json::from_str::<serde_json::Value>(&text).ok()?["background_bch"].as_str().map(str::to_owned)
}

fn sibling_background_bch(root: &Path, map: &str) -> Option<PathBuf> {
    let name = dqxi_formats::level_write::Rooms::read(root).of(map)?;
    let file = room_bch(root, &name).map(|rel| root.join(rel.replace('\\', "/")));
    file.into_iter().chain([root.join("game_data/packs/3d/bg").join(&name).join(format!("{name}.bch"))]).find(|p| p.is_file())
}

fn background_obj(root: &Path, map: &str, bch: &str) -> Option<PathBuf> {
    let custom = root.join("build/level_model").join(map).join("preview").join(format!("{map}.obj"));
    if custom.is_file() {
        return Some(custom);
    }
    let rel = Path::new(bch).strip_prefix("game_data").ok()?;
    let mut dir = root.join("game_assets/models").join(rel);
    dir.set_extension("");
    let stem = Path::new(bch).file_stem()?.to_string_lossy();
    let direct = dir.join(format!("{stem}.obj"));
    if direct.is_file() {
        return Some(direct);
    }
    // Asset conversion may have used a curated directory name; search the map folder.
    for candidate in [
        dir.join(format!("Map_{map}.obj")),
        dir.join(format!("Map_{map}_cs.obj")),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Godot-style editor UI: scene tree | viewport with tool gizmos | inspector
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Select,
    Move,
    Rotate,
    Scale,
}

impl Tool {
    fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Move => "Move",
            Tool::Rotate => "Rotate",
            Tool::Scale => "Scale",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Tool::Select => "1",
            Tool::Move => "2",
            Tool::Rotate => "3",
            Tool::Scale => "4",
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Tool::Select => "Click a marker to select it",
            Tool::Move => "Drag an arrow to move along that axis",
            Tool::Rotate => "Drag a ring to rotate around that axis",
            Tool::Scale => "Drag a handle to scale along that axis, or the centre cube to scale evenly",
        }
    }
}

/// A gizmo drag in progress: which handle, the value it started from and where.
#[derive(Clone, Copy)]
pub struct GizmoDrag {
    object: usize,
    tool: Tool,
    /// 0..3 = X/Y/Z, 3 = uniform (scale centre cube)
    axis: usize,
    start: [f32; 3],
    pointer: egui::Pos2,
}

#[derive(Clone, Copy)]
struct WalkPointDrag {
    object: usize,
    /// `None` = `spawn at` ring, `Some(k)` = 0-based walk path waypoint
    point: Option<usize>,
    start: [f32; 3],
    pointer: egui::Pos2,
}

const AXIS_COLORS: [egui::Color32; 3] = [
    egui::Color32::from_rgb(0xe8, 0x5a, 0x4f),
    egui::Color32::from_rgb(0x6b, 0xcb, 0x77),
    egui::Color32::from_rgb(0x4d, 0x8f, 0xf0),
];
const AXES: [Vec3; 3] = [Vec3 { x: 1.0, y: 0.0, z: 0.0 }, Vec3 { x: 0.0, y: 1.0, z: 0.0 }, Vec3 { x: 0.0, y: 0.0, z: 1.0 }];

fn kind_title(kind: &str) -> &'static str {
    match kind {
        "actor" => "Actors",
        "trigger" => "Arrival points",
        "exit" => "Exits",
        "gimmick" => "Gimmicks",
        "symbol" => "Symbols",
        "monster_zone" => "Monster zones",
        "monster_spawn" => "Monster spawn points",
        "encounter_area" => "Encounter areas",
        "placement" => "Area boxes",
        "transform" => "Transforms",
        _ => "Other",
    }
}

fn variant_suffix(v: u8) -> String {
    if v < 26 {
        ((b'a' + v) as char).to_string()
    } else {
        let hi = (b'a' + (v / 26).saturating_sub(1).min(25)) as char;
        let lo = (b'a' + (v % 26)) as char;
        format!("{hi}{lo}")
    }
}

// ---- 3D thumbnail cache for gimmick model variants (pots, barrels, signs, doors, gates) ----
const VARIANT_THUMB_PX: i32 = 96;

struct VariantThumbCache {
    textures: std::collections::HashMap<String, Option<egui::TextureHandle>>,
    loading: std::collections::HashSet<String>,
    meshes: Arc<std::sync::Mutex<Vec<(String, Mesh)>>>,
    pixels: Arc<std::sync::Mutex<Vec<(String, Vec<u8>)>>>,
}

impl VariantThumbCache {
    fn new() -> Self {
        Self {
            textures: std::collections::HashMap::new(),
            loading: std::collections::HashSet::new(),
            meshes: Arc::new(std::sync::Mutex::new(Vec::new())),
            pixels: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }
}

static VARIANT_THUMBS: std::sync::OnceLock<std::sync::Mutex<VariantThumbCache>> = std::sync::OnceLock::new();
static VARIANT_RENDERER: std::sync::Mutex<Option<crate::render::gpu::GlRenderer>> = std::sync::Mutex::new(None);

fn variant_thumb_dir(app: &ViewerApp) -> PathBuf {
    app.dirs.thumbs.join("gimmick_variants")
}

fn poll_variant_thumbs(app: &ViewerApp, ui: &mut egui::Ui) {
    let cache_lock = VARIANT_THUMBS.get_or_init(|| std::sync::Mutex::new(VariantThumbCache::new()));
    let (meshes, pixels, has_meshes) = {
        let Ok(mut cache) = cache_lock.lock() else { return };
        let ready: Vec<(String, Vec<u8>)> = cache
            .pixels
            .lock()
            .map(|mut p| std::mem::take(&mut *p))
            .unwrap_or_default();
        for (key, rgba) in ready {
            cache.loading.remove(&key);
            if rgba.len() == (VARIANT_THUMB_PX * VARIANT_THUMB_PX * 4) as usize {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [VARIANT_THUMB_PX as usize, VARIANT_THUMB_PX as usize],
                    &rgba,
                );
                let tex = ui.ctx().load_texture(format!("gimmick_var_{key}"), img, egui::TextureOptions::LINEAR);
                cache.textures.insert(key, Some(tex));
            } else {
                cache.textures.insert(key, None);
            }
        }
        let has_meshes = cache.meshes.lock().map(|m| !m.is_empty()).unwrap_or(false);
        (cache.meshes.clone(), cache.pixels.clone(), has_meshes)
    };
    if !has_meshes {
        return;
    }
    let dir = variant_thumb_dir(app);
    let rect = egui::Rect::from_min_size(ui.max_rect().min, egui::vec2(1.0, 1.0));
    ui.painter().add(egui::PaintCallback {
        rect,
        callback: Arc::new(eframe::egui_glow::CallbackFn::new(move |_info, painter| {
            let batch: Vec<(String, Mesh)> = meshes
                .lock()
                .map(|mut m| {
                    let take = m.len().min(4);
                    m.drain(..take).collect()
                })
                .unwrap_or_default();
            if batch.is_empty() {
                return;
            }
            let Ok(mut slot) = VARIANT_RENDERER.lock() else { return };
            if slot.is_none() {
                match crate::render::gpu::GlRenderer::new(painter.gl().clone()) {
                    Ok(r) => *slot = Some(r),
                    Err(_) => return,
                }
            }
            let Some(r) = slot.as_mut() else { return };
            let _ = std::fs::create_dir_all(&dir);
            for (key, mesh) in batch {
                let id = crate::render::gpu::next_mesh_id();
                if r.upload(id, &mesh).is_err() {
                    if let Ok(mut p) = pixels.lock() {
                        p.push((key, Vec::new()));
                    }
                    continue;
                }
                r.set_instances(Vec::new());
                r.set_vis_overrides(None);
                let mut cam = Camera::default();
                cam.azimuth = 26.0;
                cam.elevation = 18.0;
                cam.frame_for_aspect(&mesh.bounds, 1.0);
                let opts = crate::render::gpu::RenderOptions {
                    show_grid: false,
                    show_axes: false,
                    background: [0.11, 0.13, 0.17],
                    ..Default::default()
                };
                match r.render_offscreen(VARIANT_THUMB_PX, VARIANT_THUMB_PX, &cam, &opts) {
                    Ok(px) => {
                        let path = dir.join(format!("{key}.png"));
                        let _ = image::save_buffer(
                            &path,
                            &px,
                            VARIANT_THUMB_PX as u32,
                            VARIANT_THUMB_PX as u32,
                            image::ExtendedColorType::Rgba8,
                        );
                        if let Ok(mut p) = pixels.lock() {
                            p.push((key, px));
                        }
                    }
                    Err(_) => {
                        if let Ok(mut p) = pixels.lock() {
                            p.push((key, Vec::new()));
                        }
                    }
                }
            }
        })),
    });
    ui.ctx().request_repaint();
}

fn get_variant_thumb(app: &ViewerApp, ui: &mut egui::Ui, key: &str) -> Option<egui::TextureHandle> {
    get_file_thumb(app, ui, key, None)
}

/// The picture of a model file; without `obj` the model called `key`.
pub(crate) fn get_file_thumb(app: &ViewerApp, ui: &mut egui::Ui, key: &str, obj: Option<PathBuf>) -> Option<egui::TextureHandle> {
    let cache_lock = VARIANT_THUMBS.get_or_init(|| std::sync::Mutex::new(VariantThumbCache::new()));
    let Ok(mut cache) = cache_lock.lock() else { return None };
    if let Some(entry) = cache.textures.get(key) {
        return entry.clone();
    }
    if cache.loading.contains(key) {
        ui.ctx().request_repaint();
        return None;
    }
    let obj_path = obj.or_else(|| app.data.as_deref().and_then(|d| d.models.get(key)).map(|m| m.obj.clone()));
    // Check disk cache first so previously rendered thumbnails appear immediately, unless the model was exported again.
    let disk = variant_thumb_dir(app).join(format!("{key}.png"));
    let written = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let outdated = obj_path.as_ref().and_then(|o| written(&o.with_extension("mtl"))).zip(written(&disk)).is_some_and(|(m, d)| m > d);
    if disk.is_file()
        && !outdated
        && let Ok(img) = image::open(&disk) {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            let ci = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
            let tex = ui.ctx().load_texture(format!("gimmick_var_{key}"), ci, egui::TextureOptions::LINEAR);
            cache.textures.insert(key.to_string(), Some(tex.clone()));
            return Some(tex);
        }
    // Load the model on the background pool.
    let Some(obj_path) = obj_path else {
        if app.data.as_deref().is_some_and(|d| d.models.ready) {
            cache.textures.insert(key.to_string(), None);
        }
        return None;
    };
    cache.loading.insert(key.to_string());
    let meshes = cache.meshes.clone();
    let pixels = cache.pixels.clone();
    let key_owned = key.to_string();
    app.pool.submit(move || match crate::render::mesh::load_obj(&obj_path) {
        Ok(mesh) => {
            if let Ok(mut m) = meshes.lock() {
                m.push((key_owned, mesh));
            }
        }
        Err(_) => {
            if let Ok(mut p) = pixels.lock() {
                p.push((key_owned, Vec::new()));
            }
        }
    });
    ui.ctx().request_repaint();
    None
}

pub(crate) fn poll_model_thumbs(app: &ViewerApp, ui: &mut egui::Ui) {
    poll_variant_thumbs(app, ui);
}

pub(crate) fn get_model_thumb(app: &ViewerApp, ui: &mut egui::Ui, key: &str) -> Option<egui::TextureHandle> {
    if key.is_empty() {
        return None;
    }
    let resolved = if let Some(d) = app.data.as_deref() {
        if d.models.get(key).is_some() {
            key.to_string()
        } else {
            let hi = format!("{key}_h");
            if d.models.get(&hi).is_some() {
                hi
            } else {
                key.to_string()
            }
        }
    } else {
        key.to_string()
    };
    get_variant_thumb(app, ui, &resolved)
}

fn variant_picker_ui(
    app: &ViewerApp,
    ui: &mut egui::Ui,
    prefix: &str,
    max_idx: i64,
    value: &mut i64,
    orig_value: i64,
    hint: &str,
) -> bool {
    poll_variant_thumbs(app, ui);
    let mut changed = false;
    let count = (max_idx + 1).max(1) as usize;
    let cur = (*value).clamp(0, max_idx) as u8;
    let cur_key = format!("{prefix}{}", variant_suffix(cur));

    ui.horizontal(|ui| {
        ui.label(theme::dim_label("Style")).on_hover_text(hint);
        ui.label(theme::faint_label(format!("{cur_key} ({}/{count})", cur as usize + 1)));
        if ui
            .add_enabled(*value != orig_value, egui::Button::new("reset").small())
            .on_hover_text("Back to the style in the retail file")
            .clicked()
        {
            *value = orig_value;
            changed = true;
        }
    });

    let tile = 52.0f32;
    let draw_grid = |ui: &mut egui::Ui, value: &mut i64, changed: &mut bool| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
            for i in 0..count {
                let key = format!("{prefix}{}", variant_suffix(i as u8));
                let selected = *value == i as i64;
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(tile, tile), egui::Sense::click());
                let bg = if selected {
                    theme::BG_SELECT
                } else if resp.hovered() {
                    theme::BG_HOVER
                } else {
                    theme::BG_INPUT
                };
                let stroke = if selected {
                    egui::Stroke::new(2.0, theme::ACCENT)
                } else if resp.hovered() {
                    egui::Stroke::new(1.0, theme::TEXT_DIM)
                } else {
                    egui::Stroke::new(1.0, theme::BORDER)
                };
                ui.painter().rect(rect, 5.0, bg, stroke, egui::StrokeKind::Inside);
                if let Some(tex) = get_variant_thumb(app, ui, &key) {
                    let inner = rect.shrink(3.0);
                    ui.painter().image(
                        tex.id(),
                        inner,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                } else {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        format!("{}", i + 1),
                        egui::FontId::proportional(11.0),
                        theme::TEXT_FAINT,
                    );
                }
                if resp.on_hover_text(format!("{key}  \u{b7}  style #{} of {count}", i + 1)).clicked() && !selected {
                    *value = i as i64;
                    *changed = true;
                }
            }
        });
    };

    if count <= 8 {
        draw_grid(ui, value, &mut changed);
    } else {
        egui::ScrollArea::vertical()
            .id_salt(("var_picker", prefix))
            .max_height(176.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                draw_grid(ui, value, &mut changed);
            });
    }
    ui.add_space(2.0);
    changed
}

fn gimmick_model_key(obj: &SceneObject) -> Option<String> {
    if obj.kind != "gimmick" {
        return None;
    }
    let obj_type = obj.props.iter().find(|p| p.name == "object type").map(|p| p.value);
    let variant = obj
        .props
        .iter()
        .find(|p| p.name == "model variant" || p.name == "variant" || p.name == "interaction kind")
        .map(|p| p.value)
        .unwrap_or(0)
        .clamp(0, 255) as u8;
    match obj_type {
        Some(715 | 726) => Some("g3001a".into()), // Treasure chest (726 = dungeon/special chest in +0x230)
        Some(716) => Some(format!("g3002{}", variant_suffix(variant.min(47)))), // Door (a..av)
        Some(717) => Some(format!("g3003{}", variant_suffix(variant.min(61)))), // Double door (a..bj)
        Some(718) => Some(format!("g3004{}", variant_suffix(variant.min(21)))), // Gate (a..v)
        Some(719) => Some(format!("g3005{}", variant_suffix(variant.min(1)))),  // Barrel (a..b)
        Some(720) => Some(format!("g3006{}", variant_suffix(variant.min(6)))),  // Pot (a..g)
        Some(721) => Some(format!("g3007{}", variant_suffix(variant.min(17)))), // Wardrobe / Dresser (a..r)
        Some(722) => Some(format!("g3008{}", variant_suffix(variant.min(16)))), // Drawer (a..q)
        Some(735) => Some(format!("g3021{}", variant_suffix(variant.min(1)))),  // Signboard (a..b)
        _ if obj.label == "Tockle spot" => Some("ani00001aa_h".into()),
        _ => None,
    }
}

fn object_label(i: usize, obj: &SceneObject) -> String {
    let name = match obj.kind.as_str() {
        "actor" => "Actor",
        "trigger" => "Arrival point",
        "exit" => "Exit",
        "gimmick" => match obj.props.iter().find(|p| p.name == "object type").map(|p| p.value) {
            Some(715 | 726) => "Treasure chest",
            Some(716) => "Door",
            Some(717) => "Double door",
            Some(718) => "Gate",
            Some(719) => "Barrel",
            Some(720) => "Pot",
            Some(721) => "Dresser / Wardrobe",
            Some(722) => "Drawer",
            Some(735) => "Sign",
            _ if !obj.label.is_empty() => obj.label.as_str(),
            _ => "Gimmick",
        },
        "symbol" => "Symbol",
        "monster_zone" => "Monster zone",
        "monster_spawn" => "Monster spawn",
        "encounter_area" => "Encounter area",
        "placement" => "Area box",
        "transform" => "Transform",
        other => other,
    };
    let tag = if obj.deleted {
        "  (deleted)"
    } else if obj.new_from.is_some() {
        "  (new)"
    } else {
        ""
    };
    let text = match obj.kind.as_str() {
        "actor" if obj.party_member.is_some() => format!("{} (party layout, work {})", obj.label, obj.work.unwrap_or(0)),
        "gimmick" if obj.camp_prop.is_some() => format!("{} (party layout, work {})", obj.label, obj.work.unwrap_or(0)),
        "actor" => {
            let id = obj.props.iter().find(|p| p.name == "entity id").map(|p| p.value as u32);
            let label = CUR_LEVEL.with(|c| level_label(&c.borrow()));
            let named = id.and_then(|id| label.and_then(|l| l.actor_names.get(&id).cloned()));
            // NPC table rows only know a model file name (cha01504a): not a name anyone reads
            let who = named.or_else(|| {
                monster_of(obj).filter(|m| !m.name.is_empty() && m.name != m.model).map(|m| m.name.clone())
            });
            let view = match obj.props.iter().find(|p| p.name == "entity class").map(|p| (p.value >> 8) & 0xFF) {
                Some(1) => "  (3D only)",
                Some(2) => "  (2D mode only)",
                _ => "",
            };
            // no name in the game: what it is (Person, Animal), numbered like the other nodes
            let fallback = || match id.and_then(open_level_actor_kind) {
                Some(kind) => format!("{kind} {i:03}"),
                None => format!("Unnamed actor {i:03}"),
            };
            format!("{}{view}", who.unwrap_or_else(fallback))
        }
        "trigger" => match obj.props.iter().find(|p| p.name == "trigger id") {
            Some(p) => format!("{name} (entry {})", p.value & 0xFF),
            None => name.to_string(),
        },
        "exit" => match exit_dest(obj) {
            Some(d) => {
                let here = CUR_LEVEL.with(|c| c.borrow().chars().take(4).collect::<String>());
                format!("{name} to {}", super::level_kind::readable_level(&d, d.starts_with(&here)))
            }
            None => name.to_string(),
        },
        "gimmick" => match gimmick_contents(obj) {
            Some(d) => format!("{name}  \u{b7}  {d}"),
            None => name.to_string(),
        },
        "placement" => {
            let size = format!("{:.0} \u{d7} {:.0} \u{d7} {:.0}", obj.scale[0].abs(), obj.scale[1].abs(), obj.scale[2].abs());
            match BOX_NEAR.with(|b| b.borrow().1.get(&i).cloned()) {
                Some(near) => format!("Area box on {near}"),
                None => format!("Area box {size}"),
            }
        }
        "monster_zone" | "monster_spawn" | "encounter_area" => match super::encounters_ui::node_summary(&obj.props) {
            Some(d) => format!("{name}  \u{b7}  {d}"),
            None => name.to_string(),
        },
        _ => name.to_string(),
    };
    format!("{text}{tag}")
}

/// Chest contents or monster groups were edited: they reach the mod with the next level that is saved.
pub(super) fn shared_drafts_changed() {
    level_card::set_shared_drafts(true);
}

/// Picks up finished tool runs and starts the next step of a Save to mod.
pub(crate) fn poll_jobs(app: &mut ViewerApp, ctx: &egui::Context) {
    level_tools::poll_job(app, ctx);
    level_map::poll(app, ctx);
    level_events::poll(app, ctx);
    level_card::poll(app, ctx);
}

impl EditorPanel {
    /// A Save to mod (or another tool that may write files) is running.
    pub(crate) fn saving(&self) -> bool {
        level_card::flushing(self) || self.level_tools.job.running() || self.level_map.job.running() || level_events::busy(&self.level_events) || self.tools.job.running
    }

    /// Picks up a finished map job (its status line only does that while the level page is drawn); what to report.
    pub(crate) fn poll_map_job(&mut self) -> Option<String> {
        self.tools.job.poll().then(|| {
            self.tools.message = self.tools.job.message.clone();
            self.tools.error = self.tools.job.error.clone();
            match &self.tools.error {
                Some(error) => format!("map save failed: {error}"),
                None => self.tools.message.clone(),
            }
        })
    }

    /// What went wrong in the last Save to mod.
    pub(crate) fn mod_save_errors(&self) -> Vec<String> {
        let mut out = self.level_card.last_errors.clone();
        for m in [&self.level_tools.job_msg, &self.level_map.msg, &self.level_events.msg] {
            if m.starts_with("Failed") && !out.contains(m) {
                out.push(m.clone());
            }
        }
        out.extend(self.tools.job.error.clone().filter(|e| !out.iter().any(|o| o.ends_with(e.as_str()))));
        out
    }
}

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    poll_jobs(app, ui.ctx());
    {
        let root = app.dirs.root.clone();
        let pool = &app.pool;
        let panel = &mut app.panels.editor;
        panel.scan_maps(&root);
        if panel.selected_map.is_none()
            && let Ok(map) = std::env::var("DQXI_EDITOR_MAP")
                && panel.maps.iter().any(|m| m == &map) {
                    panel.select(&root, pool, &map);
                }
        panel.poll();
    }
    if let Some(map) = app.panels.editor.selected_map.clone()
        && app.panels.editor.scene.is_none() && !app.panels.editor.loading {
            let root = app.dirs.root.clone();
            app.panels.editor.select(&root, &app.pool, &map);
        }
    if app.panels.editor.loading {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    }
    let Some(scene) = app.panels.editor.scene.clone() else {
        start_page(app, ui);
        return;
    };
    // the region decides what an actor id means; recomputed every frame so switching levels is safe
    CUR_REGION.store(
        super::level_kind::region_override(&scene.id)
            .or_else(|| LEVEL_REGIONS.get().and_then(|m| m.get(&scene.id)).copied())
            .unwrap_or(-1),
        std::sync::atomic::Ordering::Relaxed,
    );
    CUR_LEVEL.with(|c| {
        if *c.borrow() != scene.id {
            *c.borrow_mut() = scene.id.clone();
        }
    });
    update_box_near(&scene);
    {
        let root = app.dirs.root.clone();
        app.panels.editor.ensure_layers(&root);
    }
    app.panels.editor.lights.tick(ui.ctx());
    let root = app.dirs.root.clone();
    // Pause / play preview animations: P in 3D (so Space can fly up), Space in 2D
    let pause_key = if app.panels.editor.view2d.on { egui::Key::Space } else { egui::Key::P };
    crate::ui::preview_clock::shortcut(ui.ctx(), pause_key);
    // F2 toggles 3D <-> 2D mode whenever the level has 2D data (or we are already in 2D)
    if !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| !i.modifiers.command && !i.modifiers.alt && i.key_pressed(egui::Key::F2)) {
        let has_2d = crate::ui::panels::editor2d::View2D::has_data(&root, &scene.id);
        if (has_2d || app.panels.editor.view2d.on) && !crate::ui::panels::editor2d::is_only_2d(&root, &scene.id) {
            app.panels.editor.view2d.on = !app.panels.editor.view2d.on;
        }
    }
    if app.panels.editor.view2d.on {
        let panel = &mut app.panels.editor;
        panel.view2d.ensure(ui.ctx(), &root, &scene.id, &panel.drafts);
        // the 2D view handles its own keys; its edits mark the level dirty so Save / Save to mod pick them up
        if app.panels.editor.view2d.take_edited() {
            app.panels.editor.dirty = true;
        }
    } else {
        editor_shortcuts(app, ui.ctx(), &scene);
    }

    let swapped = app.panels.editor.swap_docks;
    let dock_frame = || egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(8));
    if app.panels.editor.show_scene_dock && app.panels.editor.float_scene {
        let mut open = true;
        let mut dock = false;
        crate::ui::window::AppWindow::floating("editor_scene_float", "Scene")
            .size(280.0, 560.0)
            .min_size(200.0, 240.0)
            .placement(crate::ui::window::Placement::At(egui::pos2(270.0, 150.0)))
            .closable(false)
            .close_on_esc(false)
            .header(|ui| {
                dock = crate::ui::icons::icon_text_button(ui, crate::ui::icons::Icon::ArrowLeft, "Dock", false, None, true, true)
                    .on_hover_text("Put the Scene list back into the side panel")
                    .clicked();
            })
            .show(ui.ctx(), &mut open, |ui| scene_dock(app, ui, &scene));
        open &= !dock;
        if !open {
            app.panels.editor.float_scene = false;
        }
    } else if app.panels.editor.show_scene_dock {
        let panel = if swapped { egui::Panel::right("editor_scene_r") } else { egui::Panel::left("editor_scene") };
        panel.resizable(true).default_size(250.0).min_size(180.0).max_size(420.0).frame(dock_frame()).show(ui, |ui| scene_dock(app, ui, &scene));
    } else {
        let side = if swapped { crate::ui::dock::Side::Right } else { crate::ui::dock::Side::Left };
        if crate::ui::dock::edge_tab(ui, "editor_scene_tab", side, crate::ui::icons::Icon::Tree, "Scene") {
            app.panels.editor.show_scene_dock = true;
        }
    }
    if app.panels.editor.show_inspector_dock && app.panels.editor.float_inspector {
        let mut open = true;
        let mut dock = false;
        crate::ui::window::AppWindow::floating("editor_inspector_float", "Inspector")
            .size(360.0, 600.0)
            .min_size(260.0, 240.0)
            .placement(crate::ui::window::Placement::Screen(egui::Align2::RIGHT_TOP, egui::vec2(-16.0, 150.0)))
            .closable(false)
            .close_on_esc(false)
            .header(|ui| {
                dock = crate::ui::icons::icon_text_button(ui, crate::ui::icons::Icon::ArrowRight, "Dock", true, None, true, true)
                    .on_hover_text("Put the Inspector back into the side panel")
                    .clicked();
            })
            .show(ui.ctx(), &mut open, |ui| inspector_dock(app, ui, &scene, &root));
        open &= !dock;
        if !open {
            app.panels.editor.float_inspector = false;
        }
    } else if app.panels.editor.show_inspector_dock {
        let panel = if swapped { egui::Panel::left("editor_inspector_l") } else { egui::Panel::right("editor_inspector") };
        panel.resizable(true).default_size(340.0).min_size(250.0).frame(dock_frame()).show(ui, |ui| inspector_dock(app, ui, &scene, &root));
    } else {
        let side = if swapped { crate::ui::dock::Side::Left } else { crate::ui::dock::Side::Right };
        if crate::ui::dock::edge_tab(ui, "editor_inspector_tab", side, crate::ui::icons::Icon::Inspector, "Inspector") {
            app.panels.editor.show_inspector_dock = true;
        }
    }
    mat_edit::popout_window(app, ui.ctx());
    level_events::window(app, ui.ctx(), &scene);
    level_card::gallery_window(app, ui.ctx());
    level_card::music_window(app, ui.ctx());
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::same(0)))
        .show(ui, |ui| {
            toolbar(app, ui, &scene, &root);
            if app.panels.editor.view2d.on {
                let region = CUR_REGION.load(std::sync::atomic::Ordering::Relaxed);
                crate::ui::panels::editor2d::show(app, ui, &scene.id, region);
            } else {
                editor_viewport(app, ui, &scene);
            }
        });
    app.panels.editor.character_import.poll(ui.ctx());
    if let Some(msg) = app.panels.editor.character_import.completed_msg.take() {
        app.panels.editor.status = msg;
        app.panels.editor.models.clear();
    }
    super::character_import::show_dialog(ui, &root, &mut app.panels.editor.character_import);
}

fn start_page(app: &mut ViewerApp, ui: &mut egui::Ui) {
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(8)))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.3);
                if app.panels.editor.loading {
                    let map = app.panels.editor.selected_map.clone().unwrap_or_default();
                    ui.label(theme::heading(format!("Loading {}\u{2026}", super::level_kind::readable_level(&map, false))));
                    return;
                }
                ui.label(theme::heading("Level Editor"));
                ui.add_space(4.0);
                ui.label(theme::dim_label(format!("{} decoded levels", human_count(app.panels.editor.maps.len()))));
                ui.add_space(10.0);
                if app.panels.editor.maps.is_empty() && crate::ui::setup::needed(&app.dirs.root) {
                    ui.label(egui::RichText::new("This project has no game data yet.").color(theme::WARN));
                    ui.add_space(4.0);
                    if ui.add(theme::filled_button("Open the setup wizard", theme::ACCENT)).clicked() {
                        app.setup.start();
                    }
                    ui.add_space(10.0);
                }
                ui.label(theme::faint_label("Open a level from the Levels list on the left, or press Ctrl+P and type the name of a place."));
                ui.add_space(10.0);
                if crate::ui::widgets::btn(ui, "Quick Open\u{2026}").clicked() {
                    app.shell.palette_open = true;
                }
                ui.add_space(14.0);
                ui.label(theme::faint_label("3D: WASD+Space/Shift fly \u{b7} 1-4 tools \u{b7} X snap \u{b7} G grid \u{b7} F focus \u{b7} F2 2D/3D \u{b7} Ctrl+Z undo \u{b7} Ctrl+S save"));
            });
        });
}

/// 3D editor keys: 1/2/3/4 tools (remapped from Q/W/E/R so WASD can fly), X snap, G grid, F focus, Esc deselect, Delete, Ctrl+D.
fn editor_shortcuts(app: &mut ViewerApp, ctx: &egui::Context, scene: &Scene) {
    if ctx.egui_wants_keyboard_input() {
        return;
    }
    let (k1, k2, k3, k4, x, g, f, esc, del, dup) = ctx.input(|i| {
        let plain = !i.modifiers.command && !i.modifiers.alt;
        (
            plain && i.key_pressed(egui::Key::Num1),
            plain && i.key_pressed(egui::Key::Num2),
            plain && i.key_pressed(egui::Key::Num3),
            plain && i.key_pressed(egui::Key::Num4),
            plain && i.key_pressed(egui::Key::X),
            plain && i.key_pressed(egui::Key::G),
            plain && i.key_pressed(egui::Key::F),
            i.key_pressed(egui::Key::Escape),
            i.key_pressed(egui::Key::Delete),
            i.modifiers.command && i.key_pressed(egui::Key::D),
        )
    });
    let panel = &mut app.panels.editor;
    if k1 {
        panel.tool = Tool::Select;
    }
    if k2 {
        panel.tool = Tool::Move;
    }
    if k3 {
        panel.tool = Tool::Rotate;
    }
    if k4 {
        panel.tool = Tool::Scale;
    }
    if x {
        panel.snap = !panel.snap;
    }
    if g {
        panel.show_grid = !panel.show_grid;
    }
    if esc {
        if !panel.collision_verts.is_empty() {
            panel.collision_verts.clear();
        } else if panel.collision_pick.is_some() {
            collision_edit::select_pick(panel, None);
        } else {
            panel.selected_object = None;
            panel.multi.clear();
        }
    }
    if f {
        if panel.selected_object.is_some() {
            panel.focus_selection(scene);
        } else {
            collision_edit::focus_selection(panel);
        }
    }
    if dup {
        if panel.selected_object.is_some() {
            if let Err(e) = panel.duplicate_selected() {
                app.status = e;
            }
        } else {
            collision_edit::duplicate_selected(panel);
        }
    }
    if del {
        if panel.selected_object.is_some() {
            if let Err(e) = panel.delete_selected() {
                app.status = e;
            }
        } else {
            collision_edit::delete_selected(panel);
        }
    }
}

/// Give an added/duplicated `monster_spawn` a low u16 key (record +0x84) no other live spawn point in the level uses,
/// preserving the high u16 (level group id / flags).
pub(super) fn assign_unique_spawn_key(objects: &[SceneObject], obj: &mut SceneObject) {
    if obj.kind != "monster_spawn" {
        return;
    }
    let used: std::collections::HashSet<u16> = objects
        .iter()
        .filter(|o| !o.deleted && o.kind == "monster_spawn")
        .filter_map(|o| o.props.iter().find(|p| p.name == "key"))
        .map(|p| (p.value as u32 & 0xFFFF) as u16)
        .collect();
    let Some(prop) = obj.props.iter_mut().find(|p| p.name == "key") else {
        return;
    };
    let full = prop.value as u32;
    let cur = (full & 0xFFFF) as u16;
    if !used.contains(&cur) {
        return;
    }
    let mut cand = 0xA12Bu16;
    let mut chosen = None;
    for _ in 0..0x1000 {
        if !used.contains(&cand) {
            chosen = Some(cand);
            break;
        }
        cand = cand.wrapping_add(0x10);
    }
    let new_low = chosen.unwrap_or_else(|| (0..=u16::MAX).find(|k| !used.contains(k)).unwrap_or(cur));
    prop.value = ((full & 0xFFFF_0000) | new_low as u32) as i64;
}

impl EditorPanel {
    fn focus_selection(&mut self, scene: &Scene) {
        if let Some(obj) = self.selected_object.and_then(|i| scene.objects.get(i)) {
            self.camera.target = Vec3::new(obj.position[0], obj.position[1], obj.position[2]);
            let radius = obj.scale.iter().fold(1.0f32, |a, b| a.max(b.abs()));
            self.camera.distance = (radius * 4.0).clamp(4.0, 60.0);
        }
    }

    /// Ctrl+D: a copy of the selected node, placed beside it.
    /// Adds an object of a kind this level may not have at all: a copy of another level's record. It goes into the
    /// layer container of the selected node (else the level's first one), next to the selected node.
    pub fn add_from_donor(&mut self, donor: &Donor) -> Result<(), String> {
        self.begin_change();
        let selected = self.selected_object;
        let scene = self.scene.as_mut().map(Arc::make_mut).ok_or("No level open")?;
        let near = selected.and_then(|i| scene.objects.get(i)).cloned();
        // the container is found through a record of the game file: the selected one, else any actor
        let anchor = near
            .iter()
            .chain(scene.objects.iter().filter(|o| o.kind == "actor"))
            .find(|o| o.new_from.is_none() && !o.record_offset.is_empty() && o.shape != 24)
            .map(|o| o.record_offset.clone())
            .unwrap_or_default();
        let next = scene.objects.iter().filter_map(|o| o.id.strip_prefix("new_").and_then(|n| n.parse::<usize>().ok())).max().map(|n| n + 1).unwrap_or(1);
        let mut obj = donor.object.clone();
        obj.id = format!("new_{next}");
        obj.new_from = Some(format!("import:{}:{}:{anchor}", donor.level, donor.object.record_offset));
        obj.field_offsets = FieldOffsets::default();
        obj.deleted = false;
        obj.position = match &near {
            Some(n) if n.shape != 24 => [n.position[0] + 1.0, n.position[1], n.position[2]],
            _ => [0.0, 0.0, 0.0],
        };
        let mut note = String::new();
        if obj.kind == "actor" {
            // The donor's entity id means another character here (ids are per region: emulator run 2026-11-16, the
            // donor's 224 came out as a sitting Erik in the Heliodor church). Start from a character of this level.
            let local = scene
                .objects
                .iter()
                .filter(|o| o.kind == "actor" && o.new_from.is_none())
                .find_map(|o| o.props.iter().find(|p| p.name == "entity id").map(|p| p.value.clone()));
            if let (Some(v), Some(p)) = (local, obj.props.iter_mut().find(|p| p.name == "entity id")) {
                p.value = v;
                note = " It starts as a copy of a character of this level: pick who it is with \"entity id\" in the Inspector.".into();
            } else {
                note = " Its \"entity id\" comes from another region and will be some other character here: set it in the Inspector.".into();
            }
            // created in both the 3D and the 2D view
            if let Some(p) = obj.props.iter_mut().find(|p| p.name == "entity class") {
                p.value = 0x300;
            }
            // standing: a donor that sits (pose 1, the old seated-Erik donor) made every added character sit down
            if let Some(p) = obj.props.iter_mut().find(|p| p.name == "pose") {
                p.value = 0;
            }
        }
        assign_unique_spawn_key(&scene.objects, &mut obj);
        scene.objects.push(obj);
        self.selected_object = Some(scene.objects.len() - 1);
        self.tree_scroll = true;
        self.status = format!("Added a {} (a copy of {}'s record). Save to mod writes it into the level.{note}", donor.title, donor.level);
        Ok(())
    }

    pub fn duplicate_selected(&mut self) -> Result<(), String> {
        let i = self.selected_object.ok_or("Select a node first")?;
        let src = self
            .scene
            .as_ref()
            .and_then(|s| s.objects.get(i))
            .cloned()
            .ok_or("Select a node first")?;
        if src.deleted {
            return Err("That node is deleted; restore it first".into());
        }
        if src.shape == 0 && src.new_from.is_none() {
            return Err("This level's records carry no size information; re-export it with dqxi maps-export --all".into());
        }
        self.begin_change();
        let scene = self.scene.as_mut().map(Arc::make_mut).ok_or("No level open")?;
        let next = scene
            .objects
            .iter()
            .filter_map(|o| o.id.strip_prefix("new_").and_then(|n| n.parse::<usize>().ok()))
            .max()
            .map(|n| n + 1)
            .unwrap_or(1);
        let mut copy = src.clone();
        copy.id = format!("new_{next}");
        copy.new_from = Some(src.new_from.clone().unwrap_or_else(|| src.record_offset.clone()));
        copy.field_offsets = FieldOffsets::default();
        copy.position[0] += src.scale[0].abs().max(1.0);
        // an actor whose class mask excludes the normal 3D view would never appear: the copy is created in both views
        let mut widened = false;
        if copy.kind == "actor"
            && let Some(p) = copy.props.iter_mut().find(|p| p.name == "entity class")
                && (p.value >> 8) & 0xFF != 3 {
                    p.value = 0x300;
                    widened = true;
                }
        assign_unique_spawn_key(&scene.objects, &mut copy);
        scene.objects.insert(i + 1, copy);
        self.selected_object = Some(i + 1);
        self.tree_scroll = true;
        self.status = if widened {
            "Duplicated; the copy's class was set to 0x300 so it is created in both the 3D view and the 2D mode (its level group stays: a disabled group hides it)".into()
        } else {
            "Duplicated. The copy is added to the level when you save to the mod (appending actor records is proven in the emulator; other kinds are not yet)".into()
        };
        Ok(())
    }

    /// Delete: new copies vanish, retail records are marked and removed on export.
    pub fn delete_selected(&mut self) -> Result<(), String> {
        let i = self.selected_object.ok_or("Select a node first")?;
        let obj = self
            .scene
            .as_ref()
            .and_then(|s| s.objects.get(i))
            .cloned()
            .ok_or("Select a node first")?;
        self.begin_change();
        let scene = self.scene.as_mut().map(Arc::make_mut).ok_or("No level open")?;
        if obj.new_from.is_some() {
            scene.objects.remove(i);
            self.selected_object = None;
            self.status = "Removed the copy".into();
        } else {
            scene.objects[i].deleted = true;
            self.status = "Deleted (actor deletes are emulator-proven, see docs/reference/LEVEL_FORMAT.md; other kinds are not)".into();
        }
        Ok(())
    }

    /// Viewport preferences as JSON (written to `editor_prefs.json` when they change).
    pub fn prefs_json(&self) -> String {
        serde_json::json!({
            "snap": self.snap,
            "snap_step": self.snap_step,
            "fly_speed": self.fly_speed,
            "show_objects": self.show_objects,
            "show_collision": self.show_collision,
            "show_coll_walls": self.show_coll_walls,
            "show_coll_floors": self.show_coll_floors,
            "show_monster_walls": self.show_monster_walls,
            "show_coll_added": self.show_coll_added,
            "show_bounds": self.show_bounds,
            "show_grid": self.show_grid,
            "show_scene_dock": self.show_scene_dock,
            "swap_docks": self.swap_docks,
            "float_scene": self.float_scene,
            "float_inspector": self.float_inspector,
            "show_inspector_dock": self.show_inspector_dock,
            "show_axes": self.show_axes,
            "show_labels": self.show_labels,
        })
        .to_string()
    }

    pub fn apply_prefs(&mut self, text: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return };
        let b = |k: &str, d: bool| v[k].as_bool().unwrap_or(d);
        self.snap = b("snap", self.snap);
        self.snap_step = v["snap_step"].as_f64().map(|x| x as f32).filter(|x| *x > 0.0).unwrap_or(self.snap_step);
        self.fly_speed = v["fly_speed"].as_f64().map(|x| x as f32).filter(|x| *x > 0.0).unwrap_or(self.fly_speed).clamp(0.1, 10.0);
        self.show_objects = b("show_objects", self.show_objects);
        self.show_collision = b("show_collision", self.show_collision);
        self.show_coll_walls = b("show_coll_walls", self.show_coll_walls);
        self.show_coll_floors = b("show_coll_floors", self.show_coll_floors);
        self.show_monster_walls = b("show_monster_walls", self.show_monster_walls);
        self.show_coll_added = b("show_coll_added", self.show_coll_added);
        self.show_bounds = b("show_bounds", self.show_bounds);
        self.show_grid = b("show_grid", self.show_grid);
        self.show_scene_dock = b("show_scene_dock", true);
        self.swap_docks = b("swap_docks", false);
        self.float_scene = b("float_scene", false);
        self.float_inspector = b("float_inspector", false);
        self.show_inspector_dock = b("show_inspector_dock", true);
        self.show_axes = b("show_axes", self.show_axes);
        self.show_labels = b("show_labels", self.show_labels);
    }

    /// Every selected node: the primary one and the Shift+click extras.
    fn selection(&self) -> Vec<usize> {
        let mut all: Vec<usize> = self.selected_object.into_iter().collect();
        for i in &self.multi {
            if !all.contains(i) {
                all.push(*i);
            }
        }
        all
    }

    /// Moves every selected node by `delta` (one undo step).
    fn move_selection(&mut self, delta: [f32; 3]) {
        let ids = self.selection();
        if ids.is_empty() {
            return;
        }
        self.begin_change();
        if let Some(scene) = self.scene.as_mut().map(Arc::make_mut) {
            for i in ids {
                if let Some(o) = scene.objects.get_mut(i) {
                    for a in 0..3 {
                        o.position[a] += delta[a];
                    }
                }
            }
        }
        self.status = format!("Moved {} node(s)", self.selection().len());
    }

    /// Deletes every selected node (copies are removed, retail records flagged), one undo step.
    fn delete_all_selected(&mut self) {
        let mut ids = self.selection();
        if ids.is_empty() {
            return;
        }
        ids.sort_unstable_by(|a, b| b.cmp(a));
        self.begin_change();
        let n = ids.len();
        if let Some(scene) = self.scene.as_mut().map(Arc::make_mut) {
            for i in ids {
                if i >= scene.objects.len() {
                    continue;
                }
                if scene.objects[i].new_from.is_some() {
                    scene.objects.remove(i);
                } else {
                    scene.objects[i].deleted = true;
                }
            }
        }
        self.selected_object = None;
        self.multi.clear();
        self.status = format!("Deleted {n} node(s)");
    }

    /// Records an undo step before the first change of a drag or edit.
    /// The selected character, and the same one at this spot at other moments of the story, become another one.
    pub(super) fn swap_person(&mut self, was: i64, new: i64) {
        let Some(picked) = self.selected_object.filter(|i| self.scene.as_ref().and_then(|s| s.objects.get(*i)).and_then(person) == Some(was)) else { return };
        self.begin_change();
        if let Some(scene) = &mut self.scene {
            super::shopkeeper::swap_in_scene(scene, picked, was, new);
        }
    }

    fn begin_change(&mut self) {
        if let Some(scene) = &self.scene {
            self.undo.push(scene.objects.clone());
            self.redo.clear();
            self.dirty = true;
        }
    }

    fn changed_objects(&self) -> Vec<usize> {
        let Some(scene) = &self.scene else { return Vec::new() };
        changed_between(&scene.objects, &self.original)
    }
}

#[derive(Clone, Copy, Default)]
struct BarLayout {
    two_rows: bool,
    needed_w: f32,
    compact: bool,
    mode_key: u8,
}

fn toolbar_left(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene, root: &Path, compact: bool) {
    use crate::ui::icons::{self, Icon};
    // -- Far left: unified [ 3D | 2D ] workspace switch -----------------------
    // levels with no 3D room open in 2D, and stay there
    let only_2d = crate::ui::panels::editor2d::is_only_2d(root, &scene.id);
    if only_2d {
        app.panels.editor.view2d.on = true;
    }
    let is_2d = app.panels.editor.view2d.on;
    let has_2d = crate::ui::panels::editor2d::View2D::has_data(root, &scene.id);
    let tip_3d = if only_2d {
        "This level exists only in 2D mode: the game has no 3D room for it"
    } else {
        "3D mode  (F2)\n3D room geometry, actors, triggers, collision"
    };
    let tip_2d = if has_2d {
        "2D mode  (F2)\n16-bit tile map, 2D actors with sprites, walk grid"
    } else {
        "No 2D data for this level (dqxi map2d export)"
    };
    if let Some(i) = icons::segmented(
        ui,
        &[
            ("3D", !is_2d, !only_2d, tip_3d),
            ("2D", is_2d, has_2d || is_2d, tip_2d),
        ],
    ) {
        app.panels.editor.view2d.on = i == 1;
    }
    icons::vsep(ui);

    // -- Center-left: strictly mode-specific tools ----------------------------
    if app.panels.editor.view2d.on {
        crate::ui::panels::editor2d::toolbar_center(app, ui, compact);
    } else {
        let panel = &mut app.panels.editor;
        let tools = [
            (Tool::Select, Icon::Select),
            (Tool::Move, Icon::Move),
            (Tool::Rotate, Icon::Rotate),
            (Tool::Scale, Icon::Scale),
        ];
        let tips: Vec<String> = tools
            .iter()
            .map(|(t, _)| format!("{}  ({})\n{}", t.label(), t.key(), t.hint()))
            .collect();
        let dock_items: Vec<(Icon, bool, &str)> = tools
            .iter()
            .zip(tips.iter())
            .map(|((t, ic), tip)| (*ic, panel.tool == *t, tip.as_str()))
            .collect();
        if let Some(idx) = crate::ui::widgets::tool_dock(ui, &dock_items) {
            panel.tool = tools[idx].0;
        }
        icons::vsep(ui);
        crate::ui::widgets::snap_pill(ui, &mut panel.snap, &mut panel.snap_step, compact);
        icons::vsep(ui);

        let mut add: Option<Donor> = None;
        icons::icon_menu_button(
            ui,
            "add_donor_menu",
            Icon::Add,
            if compact { None } else { Some("Add") },
            "Add an object: character, chest, pot, barrel, sign, sparkly spot, door, trigger\u{2026}",
            |ui| {
                let list = donors(root);
                if list.is_empty() {
                    ui.label(theme::faint_label("Run: dqxi editor-data"));
                }
                for d in list {
                    let title = if d.object.kind == "trigger" { "Spawn point" } else { &d.title };
                    if crate::ui::widgets::btn(ui, title)
                        .on_hover_text(format!("A copy of a record of {}; works even when this level has none of the kind", d.level))
                        .clicked()
                    {
                        add = Some(d.clone());
                        ui.close();
                    }
                }
            },
        );
        if let Some(d) = add
            && let Err(e) = panel.add_from_donor(&d) {
                panel.status = e;
            }
        let has_sel = panel.selected_object.is_some() || panel.collision_pick.is_some();
        let can_dup = panel.selected_object.is_some()
            || matches!(panel.collision_pick, Some(collision_edit::CollisionPick::Added(_)));
        if crate::ui::widgets::tool_button(ui, Icon::Duplicate, "Duplicate", false, can_dup, "Duplicate selected  (Ctrl+D)").clicked() {
            if panel.selected_object.is_some() {
                if let Err(e) = panel.duplicate_selected() {
                    panel.status = e;
                }
            } else {
                collision_edit::duplicate_selected(panel);
            }
        }
        if crate::ui::widgets::tool_button(ui, Icon::Delete, "Delete", false, has_sel, "Delete selected  (Delete)").clicked() {
            if panel.selected_object.is_some() {
                if let Err(e) = panel.delete_selected() {
                    panel.status = e;
                }
            } else {
                collision_edit::delete_selected(panel);
            }
        }
        if crate::ui::widgets::tool_button(ui, Icon::Focus, "Frame", false, has_sel, "Move the camera to the selection  (F)").clicked() {
            if panel.selected_object.is_some() {
                panel.focus_selection(scene);
            } else {
                collision_edit::focus_selection(panel);
            }
        }
        let groups = actor_groups_of(scene, panel.layer_filter);
        if groups.len() > 1 {
            icons::vsep(ui);
            crate::ui::widgets::toolbar_caption(ui, "Story phase");
            let total: usize = groups.iter().map(|(_, n)| *n).sum();
            let text = match panel.group_filter {
                Some(g) => {
                    let pos = groups.iter().position(|(id, _)| *id == g).map(|i| i + 1).unwrap_or(1);
                    if compact { format!("G{g} ({pos}/{})", groups.len()) } else { format!("Group {g} ({pos}/{})", groups.len()) }
                }
                None => {
                    if compact { format!("All ({})", groups.len()) } else { format!("All groups ({})", groups.len()) }
                }
            };
            egui::ComboBox::from_id_salt("group3d_bar")
                .selected_text(text)
                .width(if compact { 82.0 } else { 116.0 })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut panel.group_filter, None, format!("All groups  \u{b7}  {total} actors"));
                    for (g, n) in &groups {
                        ui.selectable_value(&mut panel.group_filter, Some(*g), format!("Group {g}  \u{b7}  {n} actor{}", if *n == 1 { "" } else { "s" }));
                    }
                    ui.separator();
                    ui.checkbox(&mut panel.dim_other_groups, "Dim other groups")
                        .on_hover_text("Show other story groups as faint ghost dots instead of hiding them");
                })
                .response
                .on_hover_text("Filter actors by story level group (SetLevelGroupEnable). In-game, only one story group is active at a time.");
        }
    }
}

fn toolbar_view_menu(app: &mut ViewerApp, ui: &mut egui::Ui, compact: bool) {
    use crate::ui::icons::{self, Icon};
    if app.panels.editor.view2d.on {
        crate::ui::panels::editor2d::toolbar_right(app, ui, compact);
    } else {
        let panel = &mut app.panels.editor;
        icons::icon_menu_button(
            ui,
            "view3d_menu",
            Icon::Eye,
            if compact { None } else { Some("View") },
            "3D overlays, shading & docks",
            |ui| {
                use crate::ui::widgets;
                ui.set_width(350.0);
                ui.columns(2, |cols| {
                    cols[0].label(theme::section_label("OVERLAYS"));
                    cols[0].add_space(2.0);
                    widgets::toggle_switch(&mut cols[0], "Markers", &mut panel.show_objects, true);
                    widgets::toggle_switch(&mut cols[0], "Collision", &mut panel.show_collision, true)
                        .on_hover_text("Show or hide all collision overlays");
                    if panel.show_collision {
                        widgets::toggle_switch_sub(&mut cols[0], "Walls", egui::Color32::from_rgb(0xf0, 0x5a, 0x4b), &mut panel.show_coll_walls, true)
                            .on_hover_text("Solid walls that block the player (_chit.rcb)");
                        widgets::toggle_switch_sub(&mut cols[0], "Floors", egui::Color32::from_rgb(0x4d, 0xd0, 0xb8), &mut panel.show_coll_floors, true)
                            .on_hover_text("Walkable floors & slopes (_chit.rcb)");
                        widgets::toggle_switch_sub(&mut cols[0], "Monsters", egui::Color32::from_rgb(0xb0, 0x7c, 0xff), &mut panel.show_monster_walls, true)
                            .on_hover_text("Walls that roaming monster symbols collide with (_yhit.rcb)");
                        widgets::toggle_switch_sub(&mut cols[0], "Added", egui::Color32::from_rgb(0x9b, 0xe5, 0x6a), &mut panel.show_coll_added, true)
                            .on_hover_text("User-added collision boxes, floors, walls, and ramps");
                    }
                    widgets::toggle_switch(&mut cols[0], "Bounding boxes", &mut panel.show_bounds, true);
                    widgets::toggle_switch(&mut cols[0], "Labels", &mut panel.show_labels, true);
                    widgets::toggle_switch(&mut cols[0], "3D Actor models", &mut panel.show_models, true)
                        .on_hover_text("Draw each character's and monster's real model at its marker");
                    widgets::toggle_switch(&mut cols[0], "Idle animations", &mut panel.actor_anims.enabled, panel.show_models)
                        .on_hover_text("Characters play the action their record's pose byte names (standing, sitting, on a chair, reading ...), in a loop");
                    widgets::toggle_switch(&mut cols[0], "Map animations", &mut panel.scene_anims.enabled, true)
                        .on_hover_text("Play 3D map and prop animations from the BCH (scrolling rock/water/fire UVs, rotating effects, pulsing glows)");
                    super::npc_walk::view_menu(&mut cols[0], false);

                    cols[1].label(theme::section_label("VIEWPORT"));
                    cols[1].add_space(2.0);
                    widgets::toggle_switch(&mut cols[1], "Grid (G)", &mut panel.show_grid, true);
                    widgets::toggle_switch(&mut cols[1], "Axes", &mut panel.show_axes, true);
                    widgets::toggle_switch(&mut cols[1], "Wireframe", &mut panel.wireframe, true);
                    widgets::toggle_switch(&mut cols[1], "Flat shading", &mut panel.flat, true);
                    cols[1].add_space(4.0);
                    cols[1].horizontal(|ui| {
                        ui.label(theme::dim_label("Fly speed"));
                        ui.add(
                            egui::DragValue::new(&mut panel.fly_speed)
                                .range(0.1..=10.0)
                                .speed(0.05)
                                .max_decimals(2)
                                .suffix("\u{d7}"),
                        )
                        .on_hover_text("Speed multiplier for WASD / Space / Shift 3D camera flight");
                    });
                    cols[1].add_space(6.0);
                    cols[1].label(theme::section_label("DOCKS"));
                    cols[1].add_space(2.0);
                    widgets::toggle_switch(&mut cols[1], "Scene dock", &mut panel.show_scene_dock, true);
                    widgets::toggle_switch(&mut cols[1], "Inspector dock", &mut panel.show_inspector_dock, true);
                    widgets::toggle_switch(&mut cols[1], "Swap dock sides", &mut panel.swap_docks, true);
                    widgets::toggle_switch(&mut cols[1], "Float Scene", &mut panel.float_scene, true);
                    widgets::toggle_switch(&mut cols[1], "Float Inspector", &mut panel.float_inspector, true);
                });
                ui.add_space(4.0);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(theme::faint_label("F frames selection"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::button(ui, widgets::BtnKind::Secondary, "Reset camera", None, None, false, true, true).clicked() {
                            panel.camera = Camera::default();
                            if let Some(mesh) = panel.mesh.clone() {
                                panel.camera.frame(&mesh.bounds);
                            }
                            ui.close();
                        }
                    });
                });
            },
        );
    }
}

fn toolbar_overflow_menu(app: &mut ViewerApp, ui: &mut egui::Ui, root: &Path) {
    use crate::ui::icons::{self, Icon};
    use crate::ui::widgets;
    icons::icon_menu_button(ui, "editor_more_menu", Icon::More, None, "Level & export actions", |ui| {
        let panel = &mut app.panels.editor;
        if widgets::menu_row(ui, "Save to mod", "Ctrl+S", None, false, true) {
            panel.save_to_mod(root);
            ui.close();
        }
        if widgets::menu_row(ui, "Save draft", "", None, false, panel.dirty) {
            panel.save_project(root);
            ui.close();
        }
        if widgets::menu_row(ui, "Export BXON", "", None, false, true) {
            panel.export_patch(root);
            ui.close();
        }
        ui.separator();
        if widgets::menu_row(ui, "New level from this one\u{2026}", "", None, false, true) {
            panel.new_level_open = !panel.new_level_open;
            ui.close();
        }
        if widgets::menu_row(ui, "Replace another level with this one\u{2026}", "", None, false, true) {
            panel.clone_open = !panel.clone_open;
            ui.close();
        }
        if !panel.view2d.on {
            if let Some(obj) = panel
                .scene
                .as_ref()
                .and_then(|s| s.background_bch.as_deref().and_then(|b| background_obj(root, &s.id, b)).or_else(|| sibling_background(root, &s.id)))
                && widgets::menu_row(ui, "Open 3D map in Blender", "", None, false, true)
            {
                match super::models::open_in_blender(&obj) {
                    Ok(()) => panel.status = "Opened 3D map in Blender".into(),
                    Err(e) => panel.status = e,
                }
                ui.close();
            }
            if widgets::menu_row(ui, "Edit history\u{2026}", "", None, false, true) {
                panel.history_open = !panel.history_open;
                ui.close();
            }
            ui.separator();
            if widgets::menu_row(ui, "Reset camera", "", None, false, true) {
                panel.camera = Camera::default();
                if let Some(mesh) = panel.mesh.clone() {
                    panel.camera.frame(&mesh.bounds);
                }
                ui.close();
            }
        }
    });
}

fn toolbar_save_to_mod(app: &mut ViewerApp, ui: &mut egui::Ui, root: &Path, compact: bool) {
    let n_3d = app.panels.editor.changed_objects().len();
    let n_2d = app.panels.editor.view2d.change_count();
    let n_card = level_card::pending(&app.panels.editor).len();
    let total_changes = n_3d + n_2d + n_card;
    let dirty = app.panels.editor.front_waits();
    let label = if compact { "Mod" } else { "Save to mod" };
    let badge_str = (dirty && total_changes > 0).then(|| total_changes.to_string());
    let resp = if dirty {
        crate::ui::widgets::btn_primary(ui, label, None, badge_str.as_deref(), true)
    } else {
        crate::ui::widgets::btn_secondary(ui, label, None, true)
    };
    if resp
        .on_hover_text("Save this level to your mod (Ctrl+S)")
        .clicked()
    {
        app.panels.editor.save_to_mod(root);
    }
}

fn toolbar_right(app: &mut ViewerApp, ui: &mut egui::Ui, root: &Path, compact: bool, rtl: bool) {
    use crate::ui::icons::{self, Icon};
    let is_2d = app.panels.editor.view2d.on;
    let dirty = app.panels.editor.dirty;
    let (can_undo, can_redo) = (app.panels.editor.can_undo(), app.panels.editor.can_redo());
    let save_dot = dirty.then_some(theme::ACCENT);

    if rtl {
        toolbar_save_to_mod(app, ui, root, compact);
        toolbar_overflow_menu(app, ui, root);
        if save_draft_button(ui, dirty, save_dot).clicked() {
            app.panels.editor.save_project(root);
        }
        icons::vsep(ui);
        if !is_2d {
            let open = app.panels.editor.history_open;
            let r = crate::ui::widgets::tool_button(ui, Icon::History, "History", open, true, "Edit history\nList every edit step and jump back");
            ui.ctx().data_mut(|d| d.insert_temp(history_anchor_id(), r.rect));
            if r.clicked() {
                app.panels.editor.history_open = !open;
            }
        }
        if icons::icon_button(ui, Icon::Redo, false, can_redo, "Redo  (Ctrl+Y)").clicked() {
            app.panels.editor.redo_action();
        }
        if icons::icon_button(ui, Icon::Undo, false, can_undo, "Undo  (Ctrl+Z)").clicked() {
            app.panels.editor.undo_action();
        }
        icons::vsep(ui);
        toolbar_view_menu(app, ui, compact);
        crate::ui::preview_clock::button(ui, if is_2d { "Space" } else { "P" });
    } else {
        crate::ui::preview_clock::button(ui, if is_2d { "Space" } else { "P" });
        toolbar_view_menu(app, ui, compact);
        icons::vsep(ui);
        if icons::icon_button(ui, Icon::Undo, false, can_undo, "Undo  (Ctrl+Z)").clicked() {
            app.panels.editor.undo_action();
        }
        if icons::icon_button(ui, Icon::Redo, false, can_redo, "Redo  (Ctrl+Y)").clicked() {
            app.panels.editor.redo_action();
        }
        if !is_2d {
            let open = app.panels.editor.history_open;
            let r = crate::ui::widgets::tool_button(ui, Icon::History, "History", open, true, "Edit history\nList every edit step and jump back");
            ui.ctx().data_mut(|d| d.insert_temp(history_anchor_id(), r.rect));
            if r.clicked() {
                app.panels.editor.history_open = !open;
            }
        }
        icons::vsep(ui);
        if save_draft_button(ui, dirty, save_dot).clicked() {
            app.panels.editor.save_project(root);
        }
        toolbar_overflow_menu(app, ui, root);
        toolbar_save_to_mod(app, ui, root, compact);
    }
}

/// "Save draft" (editor project) next to "Save to mod" (game files): two different saves, so
/// the draft one says what it is when the toolbar has room.
fn save_draft_button(ui: &mut egui::Ui, dirty: bool, dot: Option<egui::Color32>) -> egui::Response {
    use crate::ui::icons::{self, Icon};
    let tip = "Save draft\nKeeps your edits in editor_projects/ so you can come back to them. Save to mod (Ctrl+S) also writes them into the mod.";
    if crate::ui::widgets::toolbar_labeled(ui.ctx()) {
        crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Ghost, "Save draft", Some(Icon::Save), None, false, dirty, true).on_hover_text(tip)
    } else {
        icons::icon_button_dot(ui, Icon::Save, false, dirty, dot, tip)
    }
}

/// Screen rect of the toolbar's History button (the history popover opens under it).
fn history_anchor_id() -> egui::Id {
    egui::Id::unique("editor_history_anchor")
}

impl EditorPanel {
    pub(crate) fn has_level(&self) -> bool {
        self.scene.is_some() || self.opening()
    }

    pub(crate) fn shot_new(&mut self, over: bool) {
        self.clone_open = over;
        self.new_level_open = !over;
    }
}

/// Level > New level from this one: a copy of the open level under a new name and its OWN map id
/// (`python -m tools.table_extend editor map`, docs/reference/NEW_IDS.md). Nothing in the game is replaced.
fn new_level_window(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene, root: &Path) {
    let mut open = true;
    let current = scene.id.clone();
    let readable = super::level_kind::readable_level(&current, false);
    let err_id = egui::Id::unique("new_level_error");
    let mut failed: Option<String> = ui.data_mut(|d| d.get_temp(err_id));
    let mut cancel = false;
    let mut created: Option<(String, String)> = None;
    crate::ui::window::AppWindow::modal("editor_new_level", "Create new level")
        .width(460.0)
        .show(ui.ctx(), &mut open, |ui| {
            let panel = &mut app.panels.editor;
            ui.label(egui::RichText::new(format!("Starts as a copy of {readable}")).strong()).on_hover_text(current.as_str());
            ui.add_space(4.0);
            ui.label(theme::faint_label("It copies the level as the game has it, without your edits. No other level changes."));
            ui.add_space(10.0);
            ui.label(theme::dim_label("Name"));
            ui.add_space(3.0);
            ui.add(egui::TextEdit::singleline(&mut panel.new_level_title).hint_text("e.g. Secret cellar").desired_width(f32::INFINITY));
            ui.label(theme::faint_label(format!("Only you see this name. The map on the bottom screen still says {}.", readable.split(" \u{b7} ").next().unwrap_or(&readable))));
            ui.add_space(10.0);
            ui.label(theme::dim_label("How the player gets there"));
            ui.add_space(3.0);
            ui.label(theme::faint_label("Select an exit in any level and choose the new level as its destination. It is at the top of that list."));
            ui.add_space(8.0);
            ui.label(theme::faint_label("On a real 3DS, new levels only work with the .3ds or .cia export, not with a Luma folder."));
            if let Some(err) = &failed {
                ui.add_space(4.0);
                ui.label(egui::RichText::new(err).color(theme::ERR).size(12.0));
            }
            ui.add_space(12.0);
            let name = panel.new_level_title.trim().to_string();
            let mut create = false;
            crate::ui::widgets::button_row(ui, |ui| {
                create = ui.add_enabled(!name.is_empty(), theme::filled_button("Create level", theme::ACCENT)).clicked();
                cancel = crate::ui::widgets::btn(ui, "Cancel").clicked();
                if name.is_empty() {
                    ui.label(theme::faint_label("Give it a name first"));
                }
            });
            if create {
                failed = None;
                match dqxi_formats::table_extend::editor_add_map(root, &current, &name) {
                    Ok(rep) => {
                        let v: serde_json::Value = serde_json::to_value(&rep).unwrap_or_default();
                        let new_name = v.get("name").and_then(|x| x.as_str()).unwrap_or_default().to_string();
                        crate::data::new_ids::invalidate();
                        panel.status = format!("Added {name}. To get there, select an exit in any level and choose {name} as its destination.");
                        panel.new_level_title.clear();
                        created = Some((new_name, name.clone()));
                    }
                    Err(e) => failed = Some(format!("The level could not be made: {e}")),
                }
            }
        });
    let panel = &mut app.panels.editor;
    if let Some((new_name, _title)) = created {
        if !new_name.is_empty() {
            if !panel.maps.contains(&new_name) {
                panel.maps.push(new_name.clone());
                panel.maps.sort();
            }
            panel.request(root, &new_name);
        }
        open = false;
    }
    panel.new_level_open = open && !cancel;
    ui.data_mut(|d| match failed.filter(|_| open && !cancel) {
        Some(f) => {
            d.insert_temp(err_id, f);
        }
        None => d.remove::<String>(err_id),
    });
}

fn toolbar(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene, root: &Path) {
    let avail = (ui.available_width() - 16.0).max(1.0);
    let compact = avail < 760.0;
    let mode_key: u8 = if !app.panels.editor.view2d.on {
        0
    } else {
        let base = match app.panels.editor.view2d.tool {
            crate::ui::panels::editor2d::Tool2D::Objects => 1,
            crate::ui::panels::editor2d::Tool2D::Tiles => 2,
            crate::ui::panels::editor2d::Tool2D::Collision => 3,
        };
        let sel_bit = u8::from(app.panels.editor.view2d.has_tile_selection()) << 3;
        let chg_bit = u8::from(app.panels.editor.view2d.change_count() > 0) << 4;
        base | sel_bit | chg_bit
    };
    // labels next to the less obvious icons when there is room (a 1080p window and up)
    let labeled = avail >= 1500.0;
    crate::ui::widgets::set_toolbar_labeled(ui.ctx(), labeled);
    let mode_key = mode_key | (u8::from(labeled) << 5);
    let state_id = egui::Id::unique("editor_toolbar_layout");
    let mut layout: BarLayout = ui.ctx().data_mut(|d| d.get_temp(state_id).unwrap_or_default());
    if layout.mode_key != mode_key || layout.compact != compact {
        layout.mode_key = mode_key;
        layout.compact = compact;
        layout.two_rows = false;
        layout.needed_w = 0.0;
    }
    if layout.two_rows {
        if layout.needed_w > 0.0 && avail >= layout.needed_w + 16.0 {
            layout.two_rows = false;
        }
    } else if layout.needed_w > 0.0 && avail < layout.needed_w {
        layout.two_rows = true;
    }

    let bar = egui::Frame::new()
        .fill(theme::BG_RAISED)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            // the bar spans the whole viewport, also when it wraps onto two rows
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.x = 4.0;
            if !layout.two_rows {
                ui.horizontal(|ui| {
                    let left_resp = ui.horizontal(|ui| {
                        toolbar_left(app, ui, scene, root, compact);
                    });
                    let left_w = left_resp.response.rect.width();
                    let right_resp = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let start_x = ui.cursor().right();
                        toolbar_right(app, ui, root, compact, true);
                        (start_x - ui.cursor().right()).max(0.0)
                    });
                    let right_w = right_resp.inner;
                    layout.needed_w = left_w + right_w + 14.0;
                    if layout.needed_w > avail {
                        layout.two_rows = true;
                        ui.ctx().request_repaint();
                    }
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    toolbar_left(app, ui, scene, root, compact);
                });
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    toolbar_right(app, ui, root, compact, false);
                });
            }
        });
    ui.ctx().data_mut(|d| d.insert_temp(state_id, layout));

    // Crisp hairline separating the toolbar from the viewport canvas
    let r = bar.response.rect;
    ui.painter().line_segment(
        [egui::pos2(r.left(), r.bottom()), egui::pos2(r.right(), r.bottom())],
        egui::Stroke::new(1.0, theme::BORDER),
    );
    if app.panels.editor.history_open {
        let mut open = true;
        let mut jump: Option<usize> = None;
        let screen = ui.ctx().content_rect();
        let anchor = ui
            .ctx()
            .data(|d| d.get_temp::<egui::Rect>(history_anchor_id()))
            .unwrap_or_else(|| egui::Rect::from_min_size(egui::pos2(screen.right() - 24.0, screen.top() + 90.0), egui::Vec2::ZERO));
        crate::ui::window::AppWindow::popover("editor_history", "Edit history", anchor).width(340.0).show(ui.ctx(), &mut open, |ui| {
            let panel = &app.panels.editor;
            if panel.undo.is_empty() {
                ui.label(theme::faint_label("No edits yet. Every move, delete, duplicate or property change becomes a step here."));
            }
            egui::ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]).show(ui, |ui| {
                ui.label(egui::RichText::new("Now").color(theme::ACCENT).strong());
                for k in (0..panel.undo.len()).rev() {
                    let text = format!("{:02}  {}", k + 1, panel.step_summary(k));
                    if ui.selectable_label(false, text).on_hover_text("Go back to the state before this step").clicked() {
                        jump = Some(k);
                    }
                }
                ui.label(theme::faint_label("Original"));
            });
            if !panel.redo.is_empty() {
                ui.label(theme::faint_label(format!("{} step(s) can be redone (Ctrl+Y)", panel.redo.len())));
            }
        });
        if let Some(k) = jump {
            app.panels.editor.jump_to_step(k);
        }
        app.panels.editor.history_open = open;
    }
    if app.panels.editor.new_level_open {
        new_level_window(app, ui, scene, root);
    }
    if app.panels.editor.clone_open {
        let mut open = true;
        let current = scene.id.clone();
        let said_id = egui::Id::unique("replace_level_said");
        let (mut cancel, mut said) = (false, false);
        crate::ui::window::AppWindow::modal("editor_clone_level", "Replace another level with this one").width(460.0).show(ui.ctx(), &mut open, |ui| {
            let panel = &mut app.panels.editor;
            ui.label(theme::faint_label("The level you choose becomes a copy of this one in your mod, and what was in it is gone. To add a level without losing one, use New level from this one instead."));
            ui.add_space(10.0);
            ui.label(theme::dim_label("Level to replace"));
            ui.add_space(3.0);
            let maps = panel.maps.clone();
            // free slots first (own background, no exit leads in, no script checks it, not taken by the mod: tools/slot_info.py)
            let info = level_tools::slot_info(root);
            let mut slots: Vec<(String, u8, String)> = maps
                .iter()
                .filter(|m| **m != current && m.len() == current.len())
                .map(|m| {
                    let (rank, why) = level_tools::slot_rank(info.get(m.as_str()));
                    (m.clone(), rank, why)
                })
                .collect();
            slots.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
            let chosen_why = slots.iter().find(|s| s.0 == panel.clone_target).map(|s| (s.1, s.2.clone()));
            egui::ComboBox::from_id_salt("clone_slot")
                .selected_text(if panel.clone_target.is_empty() { "Choose a level\u{2026}".to_string() } else { super::level_kind::readable_level(&panel.clone_target, false) })
                .width(320.0)
                .show_ui(ui, |ui| {
                    for (m, rank, why) in &slots {
                        let name = super::level_kind::readable_level(m, false);
                        let text = egui::RichText::new(format!("{name}  \u{b7}  {why}")).color(match rank {
                            0 => theme::OK,
                            1 => theme::TEXT_DIM,
                            _ => theme::WARN,
                        });
                        if ui.selectable_label(panel.clone_target == *m, text).on_hover_text(m.as_str()).clicked() {
                            panel.clone_target = m.clone();
                        }
                    }
                });
            if let Some((rank, why)) = chosen_why {
                ui.label(egui::RichText::new(why).color(if rank == 0 { theme::OK } else { theme::WARN }).small());
            }
            ui.add_space(8.0);
            ui.label(theme::dim_label("3D map"));
            ui.label(theme::faint_label("Leave both empty to keep the one of this level."));
            ui.add_space(3.0);
            let model_id = ui.make_persistent_id("clone_model_path");
            let mut model: String = ui.data_mut(|d| d.get_temp(model_id).unwrap_or_default());
            if let Some(built) = panel.level_tools.model_bch.take() {
                model = built;
            }
            crate::ui::file_pick::path_field(ui, "clone_model_bch", &mut model, "A finished 3D map (.bch)", "Choose the background model", crate::ui::file_pick::Pick::File(crate::ui::file_pick::BCH), 300.0);
            ui.data_mut(|d| d.insert_temp(model_id, model.clone()));
            level_tools::model_import_row(panel, ui, root);
            ui.add_space(12.0);
            let mut replace = false;
            crate::ui::widgets::button_row(ui, |ui| {
                replace = ui.add_enabled(!panel.clone_target.is_empty(), theme::filled_button("Replace level", theme::ACCENT)).clicked();
                cancel = crate::ui::widgets::btn(ui, "Close").clicked();
                if panel.clone_target.is_empty() {
                    ui.label(theme::faint_label("Choose a level first"));
                }
            });
            if replace {
                said = true;
                // tools/new_map.py, in-process (dqxi_formats::level_tools::cmd_new_map)
                let mut args = vec![current.clone(), panel.clone_target.clone(), root.join("mod").to_string_lossy().into_owned()];
                if !model.trim().is_empty() {
                    args.extend(["--bch".to_string(), model.trim().to_string()]);
                }
                let o = dqxi_formats::tools::run(root, "tools.new_map", &args, None);
                panel.status = match o.code {
                    0 => {
                        super::level_kind::reload_overrides(root);
                        // the slot is now taken: refresh the slot list's hints
                        let _ = dqxi_formats::editor_index::slot_info(root);
                        format!(
                            "{} is now a copy of this level. To get there, choose it as the destination of an exit.",
                            super::level_kind::readable_level(&panel.clone_target, false)
                        )
                    }
                    _ => format!("The level could not be replaced: {}", o.stderr.lines().last().unwrap_or("")),
                };
            }
            ui.add_space(6.0);
            egui::CollapsingHeader::new(theme::dim_label("Or add a finished example room")).id_salt("example_room").show(ui, |ui| {
                ui.label(theme::faint_label("Puts a finished example into your mod: the church door in Heliodor leads into a new room with a person who says a new line. Your own changes to those places are overwritten."));
                if crate::ui::widgets::btn(ui, "Add the example room").clicked() {
                    said = true;
                    // the Rust port of tools/custom_room.py with CR_DONOR=church CR_PLAIN=coll CR_SKIP=monster, in-process
                    let opts = dqxi_formats::custom_room::Opts { church: true, plain: "coll".into(), skip: vec!["monster".into()], dup_id: None };
                    let result = dqxi_formats::custom_room::build(root, &root.join("mod"), 2, "ようこそ\u{3000}ちかしつへ！", &opts);
                    app.panels.editor.status = match result {
                        Ok(_) => "The example room is in your mod. Press Play and walk out of the church in Heliodor.".to_string(),
                        Err(e) => format!("The example room could not be made: {}", dqxi_formats::level_tools::exit_text(&e)),
                    };
                }
            });
            if said {
                ui.data_mut(|d| d.insert_temp(said_id, ()));
            }
            if ui.data(|d| d.get_temp::<()>(said_id)).is_some() {
                ui.add_space(4.0);
                ui.label(theme::dim_label(app.panels.editor.status.clone()));
            }
        });
        if !open || cancel {
            ui.data_mut(|d| d.remove::<()>(said_id));
        }
        app.panels.editor.clone_open = open && !cancel;
    }
    let fresh = {
        let panel = &mut app.panels.editor;
        panel.tools.show_status(ui, root)
    };
    if fresh {
        let panel = &mut app.panels.editor;
        app.status = match panel.tools.error.clone() {
            Some(error) => format!("map save failed: {error}"),
            None => panel.tools.message.clone(),
        };
    }
}

// -- scene dock ---------------------------------------------------------------

enum TreeRow {
    Root,
    Group(&'static str, usize),
    /// actors of one level group (top byte of key 60) under the Actors group
    SubGroup(u32, usize),
    Object(usize),
}

fn scene_dock(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene) {
    let is_2d = app.panels.editor.view2d.on;
    ui.horizontal(|ui| {
        ui.label(theme::dock_title(if is_2d { "Scene (2D)" } else { "Scene (3D)" }));
        if app.panels.editor.dirty {
            ui.label(egui::RichText::new("\u{25cf} unsaved").color(theme::WARN).size(11.0));
        }
        if !app.panels.editor.float_scene {
            let side = if app.panels.editor.swap_docks { crate::ui::dock::Side::Right } else { crate::ui::dock::Side::Left };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::ui::dock::collapse_button(ui, side, "Scene") {
                    app.panels.editor.show_scene_dock = false;
                }
            });
        }
    });
    if let Some(label) = level_label(&scene.id) {
        let kind = super::level_kind::level_kind(&scene.id);
        ui.label(egui::RichText::new(super::level_kind::readable_level(&scene.id, false)).strong())
            .on_hover_text(format!("file {}\n{}\n{}", scene.id, label.summary, label.details.join("\n")));
        let mut line = Vec::new();
        if let Some(k) = kind {
            line.push(format!("{}{}", k.name, if k.monsters { ", monsters appear" } else { ", safe zone" }));
        }
        let who = label.characters_line();
        if !who.is_empty() {
            line.push(who);
        }
        ui.label(theme::faint_label(line.join("  \u{b7}  ")));
        if !is_2d && label.geometry.is_none() && scene.background_bch.is_none() {
            ui.label(theme::faint_label("This level has no 3D room: no walls, no floor and no collision."));
        }
        if !is_2d && label.geometry.as_deref().is_some_and(|g| g != scene.id) {
            ui.label(theme::faint_label(format!(
                "Shows the room of {}: this level has no background of its own and the game uses that one.",
                {
                    let g = label.geometry.as_deref().unwrap_or("");
                    super::level_kind::readable_level(g, g.get(..4) == scene.id.get(..4))
                }
            )));
        }
    }
    super::asset_chrome::search_bar(ui, &mut app.panels.editor.tree_filter, "Filter nodes\u{2026}");
    if is_2d {
        ui.separator();
        let panel = &mut app.panels.editor;
        super::editor2d::scene_tree(&mut panel.view2d, ui, &mut panel.tree_filter, &mut panel.collapsed);
        return;
    }
    let changed = app.panels.editor.changed_objects();
    // an actor's class word (+0x5E) is a display-mode mask: the level loader keeps a record only when
    // (mask & mode) != 0 with mode 1 = normal 3D, 2 = 2D mode (Event_Sequence_DispatchCommands)
    let layer_of = |o: &SceneObject| o.props.iter().find(|p| p.name == "entity class").map(|p| ((p.value >> 8) & 0xFF) as u32);
    let mixed = scene.objects.iter().filter(|o| o.kind == "actor").filter_map(layer_of).any(|m| m != 3);
    if mixed {
        let current = app.panels.editor.layer_filter;
        egui::ComboBox::from_id_salt("layer_filter")
            .selected_text(match current {
                Some(1) => "Actors in 3D mode",
                Some(2) => "Actors in 2D mode",
                _ => "All actors",
            })
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                if ui.selectable_label(current.is_none(), "All actors").clicked() {
                    app.panels.editor.layer_filter = None;
                }
                if ui.selectable_label(current == Some(1), "Actors in 3D mode").on_hover_text("what the game creates in the normal 3D view").clicked() {
                    app.panels.editor.layer_filter = Some(1);
                }
                if ui.selectable_label(current == Some(2), "Actors in 2D mode").on_hover_text("what the game creates when the 2D mode is on").clicked() {
                    app.panels.editor.layer_filter = Some(2);
                }
            });
    } else {
        app.panels.editor.layer_filter = None;
    }
    ui.separator();

    let layer_filter = app.panels.editor.layer_filter;
    let group_filter = app.panels.editor.group_filter;
    let dim_other = app.panels.editor.dim_other_groups;
    if let Some(g) = group_filter {
        let groups = actor_groups_of(scene, layer_filter);
        let pos = groups.iter().position(|(id, _)| *id == g).map(|i| i + 1).unwrap_or(1);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("Story phase: Group {g} ({pos}/{})", groups.len())).color(theme::WARN).small())
                .on_hover_text(format!("In-game, only one story group is active at a time. Edits to NPCs here only affect Group {g} unless you also edit their copies in other groups."));
            if ui.link("Show all").clicked() {
                app.panels.editor.group_filter = None;
            }
        });
    }
    let filter = app.panels.editor.tree_filter.to_lowercase();
    let mut rows: Vec<TreeRow> = vec![TreeRow::Root];
    let mut visible_objects: Vec<usize> = Vec::new();
    for kind in ["actor", "monster_zone", "monster_spawn", "encounter_area", "symbol", "exit", "gimmick", "trigger", "placement", "transform"] {
        let members: Vec<usize> = scene
            .objects
            .iter()
            .enumerate()
            .filter(|(i, o)| {
                o.kind == kind
                    && (kind != "actor" || layer_filter.is_none() || layer_of(o).map_or(true, |m| m & layer_filter.unwrap_or(3) != 0))
                    && (kind != "actor" || group_filter.is_none() || dim_other || actor_group(o) == group_filter)
                    && (filter.is_empty()
                        || object_label(*i, o).to_lowercase().contains(&filter)
                        || o.id.to_lowercase().contains(&filter))
            })
            .map(|(i, _)| i)
            .collect();
        if members.is_empty() {
            continue;
        }
        rows.push(TreeRow::Group(kind_title(kind), members.len()));
        if !app.panels.editor.collapsed.contains(kind) || !filter.is_empty() {
            let group_of = |i: usize| -> u32 {
                scene.objects[i]
                    .props
                    .iter()
                    .find(|p| p.name == "key 60")
                    .map(|p| ((p.value >> 24) & 0xFF) as u32)
                    .or(scene.objects[i].work.map(|w| w as u32))
                    .unwrap_or(0)
            };
            let mut groups: Vec<u32> = if kind == "actor" { members.iter().map(|i| group_of(*i)).collect() } else { Vec::new() };
            groups.sort_unstable();
            groups.dedup();
            if groups.len() > 1 {
                for g in groups {
                    let of_group: Vec<usize> = members.iter().copied().filter(|i| group_of(*i) == g).collect();
                    rows.push(TreeRow::SubGroup(g, of_group.len()));
                    if !app.panels.editor.collapsed.contains(&format!("actor_g{g}")) || !filter.is_empty() {
                        visible_objects.extend(of_group.iter().copied());
                        rows.extend(of_group.into_iter().map(TreeRow::Object));
                    }
                }
            } else {
                visible_objects.extend(members.iter().copied());
                rows.extend(members.into_iter().map(TreeRow::Object));
            }
        }
    }
    let selected = app.panels.editor.selected_object;
    let mut pick: Option<usize> = None;
    let mut clear_sel = false;
    let mut toggle: Option<&'static str> = None;
    let mut sub_toggle: Option<String> = None;
    if let Some((i, _)) = crate::ui::list_nav(ui.ctx(), &visible_objects, selected.as_ref()) {
        pick = Some(i);
        app.panels.editor.tree_scroll = true;
    }
    let scroll_row = if std::mem::take(&mut app.panels.editor.tree_scroll) {
        rows.iter()
            .position(|r| matches!(r, TreeRow::Object(i) if Some(*i) == pick.or(selected)))
    } else {
        None
    };
    crate::ui::show_rows_scrolled(ui, "editor_scene_tree", 19.0, 2.0, rows.len(), scroll_row, |ui, range| {
        for at in range {
            let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 19.0), egui::Sense::click());
            let painter = ui.painter_at(rect);
            let mid = rect.center().y;
            match &rows[at] {
                TreeRow::Root => {
                    if selected.is_none() && app.panels.editor.multi.is_empty() {
                        painter.rect_filled(rect, 2.0, theme::BG_SELECT);
                    } else if response.hovered() {
                        painter.rect_filled(rect, 2.0, theme::BG_HOVER);
                    }
                    painter.text(
                        egui::pos2(rect.left() + 4.0, mid),
                        egui::Align2::LEFT_CENTER,
                        super::level_kind::readable_level(&scene.id, true),
                        egui::FontId::proportional(12.5),
                        theme::TEXT,
                    );
                    painter.text(
                        egui::pos2(rect.right() - 4.0, mid),
                        egui::Align2::RIGHT_CENTER,
                        format!("{} nodes", human_count(scene.objects.len())),
                        egui::FontId::proportional(10.5),
                        theme::TEXT_FAINT,
                    );
                    if response.clicked() {
                        clear_sel = true;
                    }
                }
                TreeRow::Group(title, count) => {
                    let kind = match *title {
                        "Actors" => "actor",
                        "Arrival points" => "trigger",
                        "Exits" => "exit",
                        "Gimmicks" => "gimmick",
                        "Symbols" => "symbol",
                        "Monster zones" => "monster_zone",
                        "Monster spawn points" => "monster_spawn",
                        "Encounter areas" => "encounter_area",
                        "Area boxes" => "placement",
                        _ => "transform",
                    };
                    let open = !app.panels.editor.collapsed.contains(kind) || !filter.is_empty();
                    let x = rect.left() + 10.0;
                    let pts = if open {
                        vec![egui::pos2(x, mid - 2.0), egui::pos2(x + 8.0, mid - 2.0), egui::pos2(x + 4.0, mid + 3.0)]
                    } else {
                        vec![egui::pos2(x + 1.0, mid - 4.0), egui::pos2(x + 1.0, mid + 4.0), egui::pos2(x + 6.0, mid)]
                    };
                    painter.add(egui::Shape::convex_polygon(pts, theme::TEXT_DIM, egui::Stroke::NONE));
                    painter.text(egui::pos2(x + 14.0, mid), egui::Align2::LEFT_CENTER, *title, egui::FontId::proportional(12.0), theme::TEXT_DIM);
                    painter.text(
                        egui::pos2(rect.right() - 4.0, mid),
                        egui::Align2::RIGHT_CENTER,
                        human_count(*count),
                        egui::FontId::proportional(10.5),
                        theme::TEXT_FAINT,
                    );
                    if response.clicked() {
                        toggle = Some(kind_static(kind));
                    }
                }
                TreeRow::SubGroup(g, count) => {
                    let key = format!("actor_g{g}");
                    let open = !app.panels.editor.collapsed.contains(&key) || !filter.is_empty();
                    let x = rect.left() + 22.0;
                    let pts = if open {
                        vec![egui::pos2(x, mid - 2.0), egui::pos2(x + 7.0, mid - 2.0), egui::pos2(x + 3.5, mid + 2.5)]
                    } else {
                        vec![egui::pos2(x + 1.0, mid - 3.5), egui::pos2(x + 1.0, mid + 3.5), egui::pos2(x + 5.0, mid)]
                    };
                    painter.add(egui::Shape::convex_polygon(pts, theme::TEXT_DIM, egui::Stroke::NONE));
                    painter.text(egui::pos2(x + 12.0, mid), egui::Align2::LEFT_CENTER, format!("Level group {g}"), egui::FontId::proportional(11.5), theme::TEXT_DIM);
                    painter.text(egui::pos2(rect.right() - 4.0, mid), egui::Align2::RIGHT_CENTER, human_count(*count), egui::FontId::proportional(10.5), theme::TEXT_FAINT);
                    if response.clicked() {
                        sub_toggle = Some(key);
                    }
                    response.context_menu(|ui| {
                        let gi = *g as i64;
                        let solo = app.panels.editor.group_filter == Some(gi);
                        if crate::ui::widgets::btn(ui, &(if solo { "Show all groups" } else { "Solo this group in viewport" })).clicked() {
                            app.panels.editor.group_filter = if solo { None } else { Some(gi) };
                            ui.close();
                        }
                    });
                }
                TreeRow::Object(i) => {
                    let is_sel = selected == Some(*i) || app.panels.editor.multi.contains(i);
                    if is_sel {
                        painter.rect_filled(rect, 2.0, theme::BG_SELECT);
                    } else if response.hovered() {
                        painter.rect_filled(rect, 2.0, theme::BG_HOVER);
                    }
                    let obj = &scene.objects[*i];
                    let dot = kind_color(&obj.kind);
                    painter.circle_filled(egui::pos2(rect.left() + 24.0, mid), 3.5, dot);
                    let modified = changed.contains(i);
                    if obj.kind == "actor"
                        && let Some(line) = obj
                            .props
                            .iter()
                            .find(|p| p.name == "entity id")
                            .and_then(|p| open_level_actor_line(p.value as u32))
                    {
                        response.clone().on_hover_text(format!("Says: {line}"));
                    }
                    painter.text(
                        egui::pos2(rect.left() + 34.0, mid),
                        egui::Align2::LEFT_CENTER,
                        object_label(*i, obj),
                        egui::FontId::proportional(12.0),
                        if obj.deleted { theme::ERR } else if is_sel { theme::TEXT } else { theme::TEXT_DIM },
                    );
                    if modified {
                        painter.text(
                            egui::pos2(rect.right() - 6.0, mid),
                            egui::Align2::RIGHT_CENTER,
                            "\u{25cf}",
                            egui::FontId::proportional(10.0),
                            theme::ACCENT,
                        );
                    }
                    if response.clicked() {
                        pick = Some(*i);
                    }
                    if response.double_clicked() {
                        pick = Some(*i);
                        let has_pos = scene.objects.get(*i).is_some_and(|o| o.kind != "exit" || o.position != [0.0, 0.0, 0.0]);
                        if has_pos {
                            app.panels.editor.pending_focus = true;
                        }
                    }
                    if response.secondary_clicked() && app.panels.editor.selected_object != Some(*i) && !app.panels.editor.multi.contains(i) {
                        app.panels.editor.multi.clear();
                        app.panels.editor.selected_object = Some(*i);
                    }
                    response.context_menu(|ui| {
                        if crate::ui::widgets::btn(ui, "Focus   F").clicked() {
                            app.panels.editor.selected_object = Some(*i);
                            app.panels.editor.focus_selection(scene);
                            ui.close();
                        }
                        if crate::ui::widgets::btn(ui, "Duplicate   Ctrl+D").clicked() {
                            if let Err(e) = app.panels.editor.duplicate_selected() {
                                app.status = e;
                            }
                            ui.close();
                        }
                        if crate::ui::widgets::btn_danger(ui, "Delete   Del").clicked() {
                            if app.panels.editor.multi.is_empty() {
                                if let Err(e) = app.panels.editor.delete_selected() {
                                    app.status = e;
                                }
                            } else {
                                app.panels.editor.delete_all_selected();
                            }
                            ui.close();
                        }
                        if (app.panels.editor.selected_object.is_some() || !app.panels.editor.multi.is_empty())
                            && crate::ui::widgets::btn(ui, "Deselect   Esc").clicked()
                        {
                            app.panels.editor.selected_object = None;
                            app.panels.editor.multi.clear();
                            ui.close();
                        }
                    });
                }
            }
        }
    });
    if clear_sel {
        app.panels.editor.selected_object = None;
        app.panels.editor.multi.clear();
    }
    if let Some(key) = sub_toggle {
        let panel = &mut app.panels.editor;
        if !panel.collapsed.remove(&key) {
            panel.collapsed.insert(key);
        }
    }
    if let Some(kind) = toggle {
        let panel = &mut app.panels.editor;
        if !panel.collapsed.remove(kind) {
            panel.collapsed.insert(kind.to_string());
        }
    }
    if let Some(i) = pick {
        if ui.input(|inp| inp.modifiers.shift) && app.panels.editor.selected_object.is_some() && app.panels.editor.selected_object != Some(i) {
            // Shift+click in the tree adds / removes a node from the group selection
            let p = &mut app.panels.editor;
            if let Some(at) = p.multi.iter().position(|m| *m == i) {
                p.multi.remove(at);
            } else {
                p.multi.push(i);
            }
            return;
        }
        app.panels.editor.multi.clear();
        app.panels.editor.selected_object = Some(i);
        if std::mem::take(&mut app.panels.editor.pending_focus) {
            app.panels.editor.focus_selection(scene);
        }
    }
}

fn kind_static(kind: &str) -> &'static str {
    match kind {
        "actor" => "actor",
        "trigger" => "trigger",
        "exit" => "exit",
        "gimmick" => "gimmick",
        "symbol" => "symbol",
        "monster_zone" => "monster_zone",
        "monster_spawn" => "monster_spawn",
        "encounter_area" => "encounter_area",
        "placement" => "placement",
        _ => "transform",
    }
}

fn kind_color(kind: &str) -> egui::Color32 {
    match kind {
        "actor" => egui::Color32::from_rgb(0xf0, 0x9a, 0x4b),
        "trigger" => egui::Color32::from_rgb(0x4d, 0xd0, 0xb8),
        "exit" => egui::Color32::from_rgb(0xf2, 0xc9, 0x4c),
        "gimmick" => egui::Color32::from_rgb(0xd9, 0x8c, 0xff),
        "symbol" => egui::Color32::from_rgb(0xe5, 0x5b, 0x5b),
        "monster_zone" => egui::Color32::from_rgb(0xff, 0x6b, 0x6b),
        "monster_spawn" => egui::Color32::from_rgb(0xff, 0x45, 0x8a),
        "encounter_area" => egui::Color32::from_rgb(0xb3, 0x5f, 0x5f),
        "placement" => egui::Color32::from_rgb(0x6a, 0xb8, 0xd8),
        _ => egui::Color32::from_rgb(0xc7, 0x92, 0xea),
    }
}

// -- inspector ------------------------------------------------------------------

/// One labelled X/Y/Z row with coloured axis badges inside recessed wells and a reset button.
fn vec3_row(ui: &mut egui::Ui, label: &str, values: &mut [f32; 3], original: [f32; 3], speed: f64, scale: f32, suffix: &str) -> bool {
    let mut changed = false;
    let differs = values.iter().zip(original.iter()).any(|(a, b)| (a - b).abs() > 1e-6);
    ui.horizontal(|ui| {
        ui.label(theme::dim_label(label));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if differs
                && crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Ghost, "reset", None, None, false, true, true)
                    .on_hover_text("Revert to the value in the retail file")
                    .clicked()
            {
                *values = original;
                changed = true;
            }
        });
    });
    let mut shown = [values[0] * scale, values[1] * scale, values[2] * scale];
    if crate::ui::widgets::vec3_drag(ui, &mut shown, speed as f32, suffix) {
        for i in 0..3 {
            values[i] = shown[i] / scale;
        }
        changed = true;
    }
    ui.add_space(2.0);
    changed
}

/// The level's collision shapes & interactive 3D collision editor.
fn collision_section(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene) {
    collision_edit::section_ui(app, ui, scene);
}

fn inspector_dock(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene, root: &Path) {
    ui.horizontal(|ui| {
        ui.label(theme::dock_title("Inspector"));
        if !app.panels.editor.float_inspector {
            let side = if app.panels.editor.swap_docks { crate::ui::dock::Side::Left } else { crate::ui::dock::Side::Right };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::ui::dock::collapse_button(ui, side, "Inspector") {
                    app.panels.editor.show_inspector_dock = false;
                }
            });
        }
    });
    ui.separator();
    egui::ScrollArea::vertical().id_salt("editor_inspector_scroll").auto_shrink([false, false]).show(ui, |ui| inspector_body(app, ui, scene, root));
}

fn inspector_body(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene, _root: &Path) {
    if app.panels.editor.view2d.on {
        // 2D view: its own object, plus the region character's dialogue (same npc_ie bank as in 3D)
        let region = CUR_REGION.load(std::sync::atomic::Ordering::Relaxed);
        if let Some(id) = crate::ui::panels::editor2d::inspector(app, ui, region) {
            let prop = |name: &str, value: i64| Prop { name: name.into(), offset: String::new(), ty: "u16".into(), value, editable: false, hint: String::new() };
            let obj = SceneObject {
                id: format!("2d_{id}"),
                kind: "actor".into(),
                position: [0.0; 3],
                scale: [1.0; 3],
                rotation: [0.0; 3],
                record_offset: String::new(),
                label: String::new(),
                field_offsets: FieldOffsets::default(),
                shape: 0,
                deleted: false,
                new_from: None,
                props: vec![prop("entity class", 0x200), prop("entity id", id)],
                work: None,
                party_member: None,
                camp_prop: None,
                companion: None,
                npc_path: None,
                path_anchor: None,
            };
            dialogue_section(app, ui, &obj, &scene.id);
            // the same events / "appears only while" rules as in 3D: they are keyed by the character id
            let ext = scene_with_2d(scene, &app.panels.editor.view2d);
            level_events::actor_section(app, ui, &ext, &obj);
        }
        if let Some((level, picked)) = app.panels.editor.view2d.picked() {
            use super::script_links as sl;
            match picked {
                Some(o) if o.kind == "gimmick" => sl::gimmick_section(app, ui, &level, &o.record_offset, true),
                Some(o) if o.kind == "exit" => {
                    // exit events and "works only while" rules: keyed by (destination map, locator), shared with 3D
                    let ext = scene_with_2d(scene, &app.panels.editor.view2d);
                    let x = exit_object_2d(&o);
                    level_events::exit_section(app, ui, &ext, &x);
                    sl::exit_section(app, ui, &level, o.destination_map.unwrap_or(-1))
                }
                Some(o) if o.kind == "trigger" => match sl::locator_2d(app, &level, &o.record_offset) {
                    Some(loc) => sl::arrival_section(app, ui, &level, loc),
                    None => {}
                },
                Some(_) => {}
                None => {
                    // no selection: the level card (map picture, music, battles, events) as in 3D
                    let ext = scene_with_2d(scene, &app.panels.editor.view2d);
                    level_card::card(app, ui, &ext);
                    ui.add_space(10.0);
                    sl::level_section(app, ui, &level);
                }
            }
        }
        return;
    }
    if !app.panels.editor.multi.is_empty() {
        let n = app.panels.editor.selection().len();
        crate::ui::widgets::section_card(ui, "insp_selection", &format!("Selection \u{b7} {n} nodes"), true, |ui| {
            ui.label(theme::faint_label("Shift+click adds or removes nodes. The group moves and deletes as one undo step."));
            let mut off = app.panels.editor.multi_offset;
            ui.horizontal(|ui| {
                for (axis, name) in ["X", "Y", "Z"].iter().enumerate() {
                    ui.label(*name);
                    ui.add(egui::DragValue::new(&mut off[axis]).speed(0.05).suffix(" m"));
                }
            });
            app.panels.editor.multi_offset = off;
            ui.horizontal(|ui| {
                if crate::ui::widgets::btn_secondary(ui, "Move all by", None, true).clicked() {
                    app.panels.editor.move_selection(off);
                    app.panels.editor.multi_offset = [0.0; 3];
                }
                if crate::ui::widgets::btn_destructive(ui, "Delete all", None, true).clicked() {
                    app.panels.editor.delete_all_selected();
                }
                if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Ghost, "Clear", None, None, false, true, false).clicked() {
                    app.panels.editor.selected_object = None;
                    app.panels.editor.multi.clear();
                }
            });
        });
    }
    let Some(i) = app.panels.editor.selected_object.filter(|i| *i < scene.objects.len()) else {
        if app.panels.editor.collision_pick.is_some() {
            collision_edit::selected_inspector_ui(app, ui);
            ui.add_space(8.0);
            changes_section(app, ui, scene);
            return;
        }
        level_card::card(app, ui, scene);
        ui.add_space(14.0);
        ui.label(theme::faint_label("Click a marker or collision shape in the viewport, or pick a node in the Scene tree."));
        ui.add_space(10.0);
        ui.label(egui::RichText::new("TOOLS").color(theme::TEXT_FAINT).size(10.5).strong());
        ui.add_space(2.0);
        level_tools::map_3d_section(app, ui, scene);
        collision_section(app, ui, scene);
        light_edit::section_ui(app, ui);
        mat_edit::section_ui(app, ui);
        super::script_links::level_section(app, ui, &scene.id);
        ui.add_space(8.0);
        changes_section(app, ui, scene);
        return;
    };
    let obj = app.panels.editor.scene.as_ref().and_then(|s| s.objects.get(i)).cloned().unwrap_or_else(|| scene.objects[i].clone());
    let original = app
        .panels
        .editor
        .original
        .iter()
        .find(|o| o.id == obj.id)
        .cloned()
        .unwrap_or_else(|| obj.clone());
    if obj.deleted {
        ui.horizontal(|ui| {
            ui.label(theme::heading(object_label(i, &obj)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Deselect  (Esc)").clicked() {
                    app.panels.editor.selected_object = None;
                    app.panels.editor.multi.clear();
                }
            });
        });
        ui.label(egui::RichText::new("This node is deleted and will be removed from the level on export.").color(theme::ERR));
        if crate::ui::widgets::btn(ui, "Restore").clicked() {
            let panel = &mut app.panels.editor;
            panel.begin_change();
            if let Some(o) = panel.scene.as_mut().map(Arc::make_mut).and_then(|s| s.objects.get_mut(i)) {
                o.deleted = false;
            }
        }
        ui.add_space(8.0);
        changes_section(app, ui, scene);
        return;
    }
    let heading_resp = ui.horizontal(|ui| {
        ui.label(theme::heading(object_label(i, &obj)));
        ui.label(theme::faint_label(obj.kind.clone()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Deselect  (Esc)").clicked() {
                app.panels.editor.selected_object = None;
                app.panels.editor.multi.clear();
            }
        });
    }).response;
    if obj.kind == "monster_spawn"
        && let Some(kp) = obj.props.iter().find(|p| p.name == "key") {
            let full = kp.value as u32;
            let low = (full & 0xFFFF) as u16;
            heading_resp.on_hover_text(format!(
                "Spawn key: 0x{low:04X} (record +0x84: 0x{full:08X}). Must be unique per spawn point in the level."
            ));
        }
    match &obj.new_from {
        Some(src) if src.starts_with("import:") => ui.label(theme::faint_label(format!(
            "new node  \u{b7}  a copy of a record of level {}; Save to mod adds it to this level (emulator-proven for a treasure chest: it appears in a level that had none)",
            src.split(':').nth(1).unwrap_or("")
        ))),
        Some(src) => ui.label(theme::faint_label(format!("new node  \u{b7}  copy of the record at {src}"))),
        None => ui.label(theme::faint_label(format!("id {}  \u{b7}  record at {}", obj.id, obj.record_offset))),
    };
    ui.add_space(4.0);
    if obj.kind == "actor" {
        copies_section(app, ui);
    }

    let before = app.panels.editor.scene.as_ref().map(|s| s.objects.clone());
    let mut edited: Option<SceneObject> = None;
    let mut working = obj.clone();
    let mut changed = false;
    crate::ui::widgets::section_card(ui, "inspector_transform", "Transform", true, |ui| {
            changed |= vec3_row(ui, "Position", &mut working.position, original.position, 0.05, 1.0, "");
            let enc = super::encounters_ui::is_encounter_kind(&obj.kind);
            // encounter records store no rotation, and spawn points no size: hide rows that would not be saved
            if !enc {
                changed |= vec3_row(ui, "Rotation", &mut working.rotation, original.rotation, 0.5, 180.0 / std::f32::consts::PI, "\u{b0}");
            }
            if has_scale(&obj) {
                changed |= vec3_row(ui, if enc { "Size" } else { "Scale" }, &mut working.scale, original.scale, 0.05, 1.0, "");
            }
            if obj.kind == "gimmick" && obj.field_offsets.rotation.iter().any(|s| !s.is_empty()) {
                // facing in 90 degree steps: 0 = front toward +Z (emulator-proven on chests)
                ui.horizontal(|ui| {
                    ui.add_sized([86.0, 18.0], egui::Label::new(theme::dim_label("Face")));
                    for (label, yaw) in [("+Z", 0.0f32), ("+X", 90.0), ("\u{2212}Z", 180.0), ("\u{2212}X", 270.0)] {
                        let r = yaw.to_radians();
                        let d = (working.rotation[1] - r).rem_euclid(std::f32::consts::TAU);
                        let on = d.min(std::f32::consts::TAU - d) < 0.01;
                        if ui.selectable_label(on, label).on_hover_text(format!("Front toward {label} (yaw {yaw}\u{b0})")).clicked() {
                            working.rotation[1] = r;
                            changed = true;
                        }
                    }
                    if let Some(yaw) = level_tools::open_side(&app.panels.editor, working.position)
                        && crate::ui::widgets::btn(ui, "Face open floor").on_hover_text("Turn the front toward the side with the most reachable floor (from Check level)").clicked() {
                            working.rotation[1] = yaw;
                            changed = true;
                        }
                });
            }
    });
    ui.add_space(6.0);
    // encounter nodes: the monster lists have their own section; their other fields (spawn spread floats) are listed here
    let shown = |p: &Prop| {
        !(p.name.starts_with("story ")
            || p.name.starts_with("phase ")
            || is_walk_prop(p)
            || super::encounters_ui::is_encounter_prop(p)
            || (obj.kind == "monster_spawn" && p.name == "key"))
    };
    if working.props.iter().any(|p| shown(p) && (p.editable || !super::encounters_ui::is_encounter_kind(&obj.kind))) {
        let obj_type_val = working.props.iter().find(|p| p.name == "object type").map(|p| p.value);
        crate::ui::widgets::section_card(ui, "inspector_properties", "Properties", true, |ui| {
                for (k, prop) in working.props.iter_mut().enumerate() {
                    if !shown(prop) {
                        continue; // shown by name in the Encounters section
                    }
                    let orig_value = original.props.get(k).map(|p| p.value).unwrap_or(prop.value);
                    let variant_spec: Option<(&str, i64)> = if matches!(prop.name.as_str(), "model variant" | "variant") {
                        match obj_type_val {
                            Some(716) => Some(("g3002", 47)),
                            Some(717) => Some(("g3003", 61)),
                            Some(718) => Some(("g3004", 21)),
                            Some(720) => Some(("g3006", 6)),
                            Some(721) => Some(("g3007", 17)),
                            Some(722) => Some(("g3008", 16)),
                            Some(735) => Some(("g3021", 1)),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let Some((prefix, max_idx)) = variant_spec {
                        if variant_picker_ui(app, ui, prefix, max_idx, &mut prop.value, orig_value, &prop.hint) {
                            changed = true;
                        }
                        continue;
                    }
                    ui.horizontal(|ui| {
                        ui.add_sized([86.0, 18.0], egui::Label::new(theme::dim_label(prop.name.clone())));
                        if prop.editable && prop.ty == "f32" {
                            // the value holds the float's bits
                            let mut f = f32::from_bits(prop.value as u32);
                            if ui.add(egui::DragValue::new(&mut f).speed(0.05).max_decimals(3)).changed() && f.is_finite() {
                                prop.value = f.to_bits() as i64;
                                changed = true;
                            }
                            if ui
                                .add_enabled(prop.value != orig_value, egui::Button::new("reset").small())
                                .on_hover_text("Back to the value in the retail file")
                                .clicked()
                            {
                                prop.value = orig_value;
                                changed = true;
                            }
                        } else if prop.editable {
                            let mut v = prop.value;
                            let max = prop.max();
                            if ui.add(egui::DragValue::new(&mut v).range(0..=max).speed(0.2)).changed() {
                                prop.value = v;
                                changed = true;
                            }
                            ui.label(theme::faint_label(format!("0x{:X}", prop.value)));
                            if ui
                                .add_enabled(prop.value != orig_value, egui::Button::new("reset").small())
                                .on_hover_text("Back to the value in the retail file")
                                .clicked()
                            {
                                prop.value = orig_value;
                                changed = true;
                            }
                        } else {
                            ui.label(theme::mono(format!("0x{:X}", prop.value)));
                            ui.label(theme::faint_label("read-only"));
                        }
                    })
                    .response
                    .on_hover_text(prop.hint.clone());
                }
            });
    }
    if obj.kind == "monster_spawn" && working.props.iter().any(|p| walk_axis(&p.name).is_some()) {
        // walk path + fixed spawn position: one compact row per point (x, z; height in the tooltip)
        crate::ui::widgets::section_card(ui, "insp_Walk path", "Walk path", true, |ui| {
            ui.label(theme::faint_label("Symbols appear at the ring and patrol the numbered points. Drag numbered points directly in 3D (XZ plane; hold Shift for Y)."));
            if let Some(wm) = working.props.iter_mut().find(|p| p.name == "walk mode") {
                ui.horizontal(|ui| {
                    ui.label(theme::dim_label("Walk mode")).on_hover_text(&wm.hint);
                    let mut v = wm.value;
                    if ui.add(egui::DragValue::new(&mut v).range(0..=65535)).changed() {
                        wm.value = v;
                        changed = true;
                    }
                });
            }
            egui::Grid::new("walk_path_grid").num_columns(4).spacing([8.0, 3.0]).show(ui, |ui| {
                let mut rows: Vec<(Option<usize>, [usize; 3])> = Vec::new();
                for (k, p) in working.props.iter().enumerate() {
                    if let Some((i, a)) = walk_axis(&p.name) {
                        match rows.iter_mut().find(|r| r.0 == i) {
                            Some(r) => r.1[a] = k,
                            None => {
                                let mut ix = [usize::MAX; 3];
                                ix[a] = k;
                                rows.push((i, ix));
                            }
                        }
                    }
                }
                rows.sort_by_key(|r| r.0.map(|i| i + 1).unwrap_or(0));
                for (i, ix) in rows {
                    let label = match i {
                        None => "spawn at".to_string(),
                        Some(i) => format!("point {}", i + 1),
                    };
                    let hint = ix.get(0).and_then(|k| working.props.get(*k)).map(|p| p.hint.clone()).unwrap_or_default();
                    ui.label(theme::dim_label(label)).on_hover_text(hint);
                    for (a, axis) in ["x", "y", "z"].iter().enumerate() {
                        let Some(prop) = working.props.get_mut(ix[a]) else {
                            ui.label("");
                            continue;
                        };
                        let mut f = f32::from_bits(prop.value as u32);
                        let r = ui.add(egui::DragValue::new(&mut f).speed(0.05).max_decimals(2).prefix(format!("{axis} ")));
                        if r.changed() && f.is_finite() {
                            prop.value = f.to_bits() as i64;
                            changed = true;
                        }
                    }
                    ui.end_row();
                }
            });
            let orig_walk: Vec<i64> = original.props.iter().filter(|p| walk_axis(&p.name).is_some()).map(|p| p.value).collect();
            let cur_walk: Vec<i64> = working.props.iter().filter(|p| walk_axis(&p.name).is_some()).map(|p| p.value).collect();
            if orig_walk.len() == cur_walk.len()
                && orig_walk != cur_walk
                && crate::ui::widgets::btn(ui, "reset path").on_hover_text("Back to the path in the retail file (and the spawn point to its retail position)").clicked()
            {
                for (p, q) in working.props.iter_mut().zip(original.props.iter()) {
                    if is_walk_prop(p) {
                        p.value = q.value;
                    }
                }
                working.position = original.position;
                changed = true;
            }
        });
    }
    if obj.kind == "actor" && obj.shape == 100 {
        let here = working.position;
        if super::npc_walk::path_editor(ui, &working.id, &mut working.npc_path, original.npc_path.as_ref(), dqxi_formats::npc_path::Dim::D3, here) {
            working.path_anchor.get_or_insert(working.position);
            changed = true;
        }
    }
    if obj.kind == "actor" {
        let mut open_model: Option<String> = None;
        let mut open_char_import: Option<(i32, usize, String)> = None;
        crate::ui::widgets::section_card(ui, "insp_Entity", "Entity", true, |ui| {
            let npc = monster_of(&working);
            let cur_model = npc.as_ref().map(|m| m.model.clone()).unwrap_or_default();
            match npc {
                Some(m) => {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(if m.name.is_empty() { "(unnamed)" } else { m.name.as_str() }).color(theme::TEXT).strong());
                        ui.label(theme::faint_label(format!("model {}", m.model)));
                    });
                    if !m.jp.is_empty() {
                        ui.label(theme::faint_label(m.jp.clone()));
                    }
                    ui.horizontal(|ui| {
                        if crate::ui::widgets::btn(ui, "Show model").on_hover_text("Open this actor's model in the Models panel").clicked() {
                            open_model = Some(format!("{}_h", m.model));
                        }
                        if crate::ui::widgets::btn(ui, "Import character model\u{2026}")
                            .on_hover_text("Skin a glTF/GLB onto an unused character variant and point this NPC row at it")
                            .clicked()
                        {
                            let region = CUR_REGION.load(std::sync::atomic::Ordering::Relaxed) + 1;
                            let id = working.props.iter().find(|p| p.name == "entity id").map(|p| p.value.max(0) as usize).unwrap_or(0);
                            open_char_import = Some((region, id, cur_model.clone()));
                        }
                    });
                }
                None => {
                    ui.label(theme::faint_label(
                        "No model for this id in the level's region table.",
                    ));
                    if crate::ui::widgets::btn(ui, "Import character model\u{2026}")
                        .on_hover_text("Skin a glTF/GLB onto an unused character variant and point this NPC row at it")
                        .clicked()
                    {
                        let region = CUR_REGION.load(std::sync::atomic::Ordering::Relaxed) + 1;
                        let id = working.props.iter().find(|p| p.name == "entity id").map(|p| p.value.max(0) as usize).unwrap_or(0);
                        open_char_import = Some((region, id, String::new()));
                    }
                }
            }
            {
                let mut id = working.props.iter().find(|p| p.name == "entity id").map(|p| p.value).unwrap_or(0);
                if character_picker(&app.dirs.root, ui, &mut id, "3d") {
                    for prop in working.props.iter_mut().filter(|p| p.name == "entity id") {
                        prop.value = id;
                    }
                    changed = true;
                }
            }
        });
        if let Some(name) = open_model {
            app.open_model(&name);
        }
        if let Some((region, id, cur_model)) = open_char_import {
            app.panels.editor.character_import.open_for(&app.dirs.root, region, id, &cur_model);
        }
        if let Some(class) = working.props.iter().find(|p| p.name == "entity class").map(|p| p.value) {
            let shown = match (class >> 8) & 0xFF {
                1 => "only in the normal 3D view",
                2 => "only in the 2D mode (it will NOT appear in 3D)",
                3 => "in both the 3D view and the 2D mode",
                _ => "never (mask 0: the game skips this record)",
            };
            ui.label(theme::faint_label(format!("Created {shown}: the high byte of the entity class is a display-mode mask (docs/reference/CUSTOM_ROOM.md).")));
        }
        if let Some(key) = working.props.iter().find(|p| p.name == "key 60").map(|p| p.value) {
            ui.label(theme::faint_label(format!(
                "Level group {}: the area script switches groups on and off (SetLevelGroupEnable); a record of a disabled group is not shown even in the right view.",
                (key >> 24) & 0xFF
            )));
        }
        dialogue_section(app, ui, &working, &scene.id);
        level_events::actor_section(app, ui, scene, &working);
    }
    if obj.kind == "gimmick" {
        let root = app.dirs.root.clone();
        let mut loot_status: Option<String> = None;
        let is_sign = working.props.iter().any(|p| p.name == "sign id");
        if is_sign {
            let mut sign_id_val = working.props.iter().find(|p| p.name == "sign id").map(|p| p.value).unwrap_or(255);
            let region = CUR_REGION.load(std::sync::atomic::Ordering::Relaxed);
            if sign_text_section(app, ui, &scene.id, &working.id, region, &mut sign_id_val, false)
                && let Some(prop) = working.props.iter_mut().find(|p| p.name == "sign id")
            {
                prop.value = sign_id_val;
                changed = true;
            }
        } else {
            crate::ui::widgets::section_card(ui, "insp_Loot / Contents", "Loot / Contents", true, |ui| {
                let salt = format!("3d_{}_{}", scene.id, working.id);
                if let Some(prop) = working.props.iter_mut().find(|p| p.name == "drop row") {
                    let res = super::loot_ui::fixed_drop_editor(ui, &root, &mut prop.value, &salt, &scene.id);
                    if res.record_changed {
                        changed = true;
                    }
                    if let Some(msg) = res.message {
                        loot_status = Some(msg);
                    }
                } else if let Some(prop) = working.props.iter_mut().find(|p| p.name == "glitter row") {
                    let res = super::loot_ui::glitter_drop_editor(ui, &root, &mut prop.value, &salt);
                    if res.record_changed {
                        changed = true;
                    }
                    if let Some(msg) = res.message {
                        loot_status = Some(msg);
                    }
                } else if let Some(prop) = working.props.iter_mut().find(|p| p.name == "book item") {
                    let res = super::loot_ui::book_item_editor(ui, &root, &mut prop.value, &salt);
                    if res.record_changed {
                        changed = true;
                    }
                    if let Some(msg) = res.message {
                        loot_status = Some(msg);
                    }
                } else {
                    ui.label(egui::RichText::new(gimmick_contents(&working).unwrap_or_else(|| "no loot".into())).color(theme::TEXT).strong());
                }
            });
        }
        if let Some(msg) = loot_status {
            app.panels.editor.status = msg;
        }
        super::script_links::gimmick_section(app, ui, &scene.id, &obj.record_offset, false);
    }
    if obj.kind == "exit" {
        level_events::exit_section(app, ui, scene, &working);
        let mut open_level: Option<String> = None;
        crate::ui::widgets::section_card(ui, "insp_Destination", "Destination", true, |ui| {
            match exit_dest(&working) {
                Some(name) => {
                    ui.label(egui::RichText::new(super::level_kind::readable_level(&name, false)).color(theme::TEXT).strong())
                        .on_hover_text(name.as_str());
                    if crate::ui::widgets::btn(ui, "Open level").on_hover_text("Open the level this exit leads to").clicked() {
                        open_level = Some(name.clone());
                    }
                }
                None => {
                    ui.label(theme::faint_label("This map id has no level in syscmn/level_map."));
                }
            }
            ui.label(theme::faint_label("Entry of the level's map-jump table (+0x68). The scripts' TrgMapJumpEvent(map, locator, ...) takes the destination from it."));
            let mut dest = working.props.iter().find(|p| p.name == "destination map").map(|p| p.value).unwrap_or(0);
            if destination_picker(ui, &mut dest, "3d") {
                for prop in working.props.iter_mut().filter(|p| p.name == "destination map") {
                    prop.value = dest;
                }
                changed = true;
            }
        });
        if let Some(name) = open_level {
            app.panels.editor.request(&app.dirs.root, &name);
        }
        let dest = working.props.iter().find(|p| p.name == "destination map").map(|p| p.value).unwrap_or(0);
        super::script_links::exit_section(app, ui, &scene.id, dest);
    }
    if matches!(obj.kind.as_str(), "monster_zone" | "monster_spawn" | "encounter_area") {
        changed |= super::encounters_ui::section(app, ui, &obj.kind, &mut working.props, &original.props);
    }
    if obj.kind == "trigger" {
        let id = working.props.iter().find(|p| p.name == "trigger id").map(|p| p.value).unwrap_or(0);
        super::script_links::arrival_section(app, ui, &scene.id, id & 0xFF);
    }
    if changed {
        edited = Some(working);
    }
    if let (Some(o), Some(before)) = (edited, before) {
        let panel = &mut app.panels.editor;
        // one undo step per burst of edits to the same node
        if panel.edit_group != Some(i) || panel.undo.is_empty() {
            panel.undo.push(before);
            panel.redo.clear();
        }
        panel.edit_group = Some(i);
        panel.dirty = true;
        if let Some(target) = panel.scene.as_mut().map(Arc::make_mut).and_then(|s| s.objects.get_mut(i)) {
            *target = o;
        }
    } else if !ui.ctx().input(|inp| inp.pointer.any_down()) {
        app.panels.editor.edit_group = None;
    }

    crate::ui::widgets::section_card(ui, "insp_Record", "Record", true, |ui| {
        crate::ui::kv_rows(
            ui,
            &[
                ("kind", obj.kind.clone()),
                ("id", obj.id.clone()),
                ("record offset", obj.record_offset.clone()),
                ("level", scene.id.clone()),
            ],
        );
    });
    crate::ui::widgets::section_card(ui, "insp_File fields", "File fields", false, |ui| {
        ui.label(theme::faint_label("Bytes in level3d.bxon that Save to mod rewrites for this node."));
        let fo = &obj.field_offsets;
        let join = |v: &[String; 3]| v.iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("  ");
        crate::ui::kv_rows(
            ui,
            &[
                ("position", join(&fo.position)),
                ("position (shadow)", join(&fo.position_shadow)),
                ("scale", join(&fo.scale)),
                ("rotation", join(&fo.rotation)),
            ],
        );
    });
    ui.add_space(6.0);
    changes_section(app, ui, scene);
}

/// Every node that differs from the retail file, with a one-click revert.
fn changes_section(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene) {
    let changed = app.panels.editor.changed_objects();
    let (coll_shapes, coll_meshes) = collision_edit::edit_counts(&app.panels.editor);
    let light_edits = app.panels.editor.lights.changed_count();
    let mat_edits = app.panels.editor.materials.changed_count();
    let total = changed.len() + coll_shapes + coll_meshes + light_edits + mat_edits;
    let summary = match total {
        0 => "matches the retail file".to_string(),
        1 => "1 edit".to_string(),
        n => format!("{n} edits"),
    };
    crate::ui::widgets::tool_section(ui, "level_changes", "Changes", &summary, total > 0, true, false, |ui| {
            if total == 0 {
                ui.label(theme::faint_label("This level matches the retail file."));
                return;
            }
            if coll_shapes > 0 || coll_meshes > 0 {
                ui.label(theme::dim_label(format!(
                    "Collision: {coll_shapes} shape edit(s), {coll_meshes} added mesh(es)"
                )));
            }
            if light_edits > 0 {
                ui.label(theme::dim_label(format!(
                    "Lighting: {light_edits} BCH scene light(s) edited"
                )));
            }
            if mat_edits > 0 {
                ui.label(theme::dim_label(format!(
                    "Materials & UVs: {mat_edits} material(s) edited"
                )));
            }
            if changed.is_empty() {
                return;
            }
            let mut revert: Option<usize> = None;
            let mut select: Option<usize> = None;
            egui::ScrollArea::vertical().max_height(160.0).id_salt("editor_changes").auto_shrink([false, true]).show(ui, |ui| {
                for &i in &changed {
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(object_label(i, &scene.objects[i])).frame(false)).clicked() {
                            select = Some(i);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if crate::ui::widgets::btn_danger_small(ui, "revert").clicked() {
                                revert = Some(i);
                            }
                        });
                    });
                }
            });
            if crate::ui::widgets::btn_danger(ui, "Revert all").clicked() {
                let panel = &mut app.panels.editor;
                panel.begin_change();
                let original = panel.original.clone();
                if let Some(s) = panel.scene.as_mut().map(Arc::make_mut) {
                    s.objects = original;
                }
            }
            let panel = &mut app.panels.editor;
            if let Some(i) = select {
                panel.selected_object = Some(i);
                panel.tree_scroll = true;
            }
            if let Some(i) = revert {
                panel.begin_change();
                let id = panel.scene.as_ref().and_then(|s| s.objects.get(i)).map(|o| o.id.clone());
                let orig = id.as_ref().and_then(|id| panel.original.iter().find(|o| &o.id == id).cloned());
                if let Some(s) = panel.scene.as_mut().map(Arc::make_mut) {
                    match orig {
                        Some(orig) => {
                            if let Some(t) = s.objects.get_mut(i) {
                                *t = orig;
                            }
                        }
                        None => {
                            s.objects.remove(i);
                        }
                    }
                }
                panel.selected_object = None;
            }
        });
}

// -- viewport --------------------------------------------------------------------

/// Column-major model matrix: facing about the vertical axis, uniform scale, translation.
fn placement_matrix(position: [f32; 3], facing: f32, scale: f32) -> [f32; 16] {
    let (sn, cs) = facing.sin_cos();
    [
        cs * scale, 0.0, -sn * scale, 0.0,
        0.0, scale, 0.0, 0.0,
        sn * scale, 0.0, cs * scale, 0.0,
        position[0], position[1], position[2], 1.0,
    ]
}

/// The real model of every monster actor, loaded in the background and drawn at its position.
fn actor_instances(app: &mut ViewerApp, ctx: &egui::Context) -> Option<Instances> {
    // finished loads
    {
        let panel = &mut app.panels.editor;
        while let Ok((key, result)) = panel.model_rx.try_recv() {
            panel.models.insert(
                key,
                match result {
                    Ok(mesh) => ModelState::Ready(Arc::new(mesh)),
                    Err(_) => ModelState::Failed,
                },
            );
        }
    }
    let scene = app.panels.editor.scene.clone()?;
    let time = crate::ui::preview_clock::now(ctx);
    let paused = crate::ui::preview_clock::paused();
    let root = app.dirs.root.clone();
    app.panels.editor.scene_anims.poll();

    // Evaluate 3D map animations (UV scroll/rot/scale, color/alpha pulse, visibility, embedded skeletal)
    let mut map_mats = None;
    let mut map_vis = None;
    let mut map_pose = None;
    if let Some(map_mesh) = app.panels.editor.mesh.clone() {
        // stat + sibling scene.json parsing cost up to ~6 ms, so not every frame
        let cached = app.panels.editor.map_bch_for.as_ref().filter(|(id, _)| *id == scene.id).map(|(_, b)| b.clone());
        let map_bch = cached.unwrap_or_else(|| {
            let found = scene
                .background_bch
                .as_deref()
                .map(|b| root.join(b.replace('\\', "/")))
                .filter(|p| p.is_file())
                .or_else(|| sibling_background_bch(&root, &scene.id));
            app.panels.editor.map_bch_for = Some((scene.id.clone(), found.clone()));
            found
        });
        if let Some(bch) = map_bch {
            let map_key = format!("map:{}", scene.id);
            if let Some(sample) = app.panels.editor.scene_anims.sample(&root, &app.pool, &map_key, &bch, &map_mesh, time, false) {
                map_mats = sample.mats;
                map_vis = sample.vis;
                map_pose = sample.posed;
            }
        }
    }
    if app.panels.editor.materials.live_preview && app.panels.editor.materials.changed_count() > 0 {
        let mut combined = map_mats.unwrap_or_default();
        app.panels.editor.materials.apply_overrides(&mut combined);
        map_mats = Some(combined);
    }
    if (app.panels.editor.materials.has_uv_vert_edits() || app.panels.editor.materials.uv_vert_serial > 1)
        && let Some(map_mesh) = app.panels.editor.mesh.as_ref()
    {
        let (base_serial, mut verts) = match map_pose {
            Some((s, v)) => (s, (*v).clone()),
            None => (0u64, map_mesh.vertices.clone()),
        };
        app.panels.editor.materials.apply_uv_verts(&mut verts);
        let preview_bit = if app.panels.editor.materials.live_preview { 1u64 } else { 2u64 };
        let serial = base_serial ^ (app.panels.editor.materials.uv_vert_serial.wrapping_mul(0x9E37_79B9_7F4A_7C15) | preview_bit);
        map_pose = Some((serial, Arc::new(verts)));
    }

    if !app.panels.editor.show_models {
        if !paused && (map_mats.is_some() || map_vis.is_some() || map_pose.is_some()) {
            ctx.request_repaint();
        } else if app.panels.editor.scene_anims.loading() {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
        return Some(Instances {
            map_mats,
            map_vis,
            map_pose,
            ..Default::default()
        });
    }
    // (model key, position, facing, pose byte for characters)
    let mut wanted: Vec<(String, [f32; 3], f32, Option<u32>)> = Vec::new();
    let mut walkers = false;
    for (i, obj) in scene.objects.iter().enumerate() {
        if obj.deleted || actor_filtered_out(&app.panels.editor, obj, i) || actor_dimmed(&app.panels.editor, obj, i) {
            continue;
        }
        if obj.kind == "actor" {
            if let Some(m) = monster_of(obj)
                && !m.model.is_empty() {
                    let pose = obj.props.iter().find(|p| p.name == "pose").map_or(0, |p| p.value as u32);
                    // a character with a walk path walks it (pose 31 = the game's "Walk" action while it moves)
                    let walk = obj
                        .npc_path
                        .as_ref()
                        .filter(|_| super::npc_walk::walking())
                        .and_then(|p| super::npc_walk::walk_3d(p, obj.rotation[1], time));
                    match walk {
                        Some((at, facing, moving)) => wanted.push((format!("{}_h", m.model), at, facing, Some(if moving { 31 } else { pose }))),
                        None => wanted.push((format!("{}_h", m.model), obj.position, obj.rotation[1], Some(pose))),
                    }
                    if walk.is_some() {
                        walkers = true;
                    }
                }
        } else if obj.kind == "gimmick"
            && let Some(key) = gimmick_model_key(obj) {
                wanted.push((key, obj.position, obj.rotation[1], None));
            }
    }
    // start loads for models not seen yet (a few at a time)
    let loading = app.panels.editor.models.values().filter(|m| matches!(m, ModelState::Loading)).count();
    let mut budget = 4usize.saturating_sub(loading);
    for (key, _, _, _) in &wanted {
        if budget == 0 {
            break;
        }
        if app.panels.editor.models.contains_key(key) {
            continue;
        }
        if !app.data.as_deref().is_some_and(|d| d.models.ready) {
            // the model index loads in the background; try again next frame
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
            break;
        }
        let root = app.dirs.root.clone();
        let source = |m: &crate::data::models::Model| {
            (m.obj.clone(), super::models::source_bch(&root, &m.rel_dir, &m.name).map(|b| (m.name.clone(), b)))
        };
        let path = app.data.as_deref().and_then(|d| {
            if let Some(m) = d.models.get(key) {
                return Some(source(m));
            }
            // Fallback for stems missing their variant letter (e.g. Tockles `ani00001` -> `ani00001aa_h`,
            // animals `ani24000` -> `ani24000a_h`)
            let stem = key.strip_suffix("_h").unwrap_or(key);
            for cand in [
                format!("{stem}a_h"),
                format!("{stem}aa_h"),
                stem.to_string(),
                format!("{stem}a"),
                format!("{stem}_l"),
                format!("{stem}a_l"),
                format!("{stem}aa_l"),
            ] {
                if let Some(m) = d.models.get(&cand) {
                    return Some(source(m));
                }
            }
            None
        });
        match path {
            Some((path, src)) => {
                if let Some(src) = src {
                    app.panels.editor.model_src.insert(key.clone(), src);
                }
                app.panels.editor.models.insert(key.clone(), ModelState::Loading);
                let tx = app.panels.editor.model_tx.clone();
                let key = key.clone();
                app.pool.submit(move || {
                    let _ = tx.send((key, crate::render::mesh::load_obj(&path)));
                });
                budget -= 1;
            }
            None => {
                app.panels.editor.models.insert(key.clone(), ModelState::Failed);
            }
        }
    }
    if std::env::var("DQXI_DEBUG_MODELS").is_ok() {
        let panel = &app.panels.editor;
        eprintln!("models: wanted={} ready={} index_ready={}", wanted.len(),
            panel.models.values().filter(|m| matches!(m, ModelState::Ready(_))).count(),
            app.data.as_deref().is_some_and(|d| d.models.ready));
        for (k, st) in &panel.models {
            eprintln!("  {k}: {}", match st { ModelState::Loading => "loading", ModelState::Ready(_) => "ready", ModelState::Failed => "failed" });
        }
    }
    let panel = &mut app.panels.editor;
    panel.actor_anims.poll();
    let mut uploads: Vec<(String, Arc<Mesh>)> = Vec::new();
    let mut draws: Vec<(String, [f32; 16])> = Vec::new();
    let mut poses: Vec<(String, u64, Arc<Vec<f32>>)> = Vec::new();
    let mut model_mats = std::collections::HashMap::new();
    let mut model_vis = std::collections::HashMap::new();
    for (key, position, facing, pose) in wanted {
        if let Some(ModelState::Ready(mesh)) = panel.models.get(&key) {
            let mesh = mesh.clone();
            let src_info = panel.model_src.get(&key).cloned();
            // characters play their idle action: a model copy per (model, clip), posed every frame
            let animated = match (pose, &src_info) {
                (Some(pose), Some((name, bch))) => {
                    panel.actor_anims.pose(&root, &app.pool, &key, name, bch, &mesh, pose, time)
                }
                _ => None,
            };
            let mut draw_key = match animated {
                Some((draw_key, serial, vertices, vis)) => {
                    if !poses.iter().any(|(k, _, _)| *k == draw_key) {
                        poses.push((draw_key.clone(), serial, vertices));
                    }
                    if !vis.is_empty() {
                        model_vis.entry(draw_key.clone()).or_insert(vis);
                    }
                    draw_key
                }
                None => key.clone(),
            };
            // also play embedded BCH material / visibility / looping prop skeletal animations on placed models
            if let Some((_, bch)) = &src_info
                && let Some(sample) = panel.scene_anims.sample(&root, &app.pool, &draw_key, bch, &mesh, time, true)
            {
                if let Some(m) = sample.mats {
                    model_mats.entry(draw_key.clone()).or_insert(m);
                }
                if let Some(v) = sample.vis {
                    model_vis.entry(draw_key.clone()).or_insert(v);
                }
                if pose.is_none()
                    && let Some((serial, vertices)) = sample.posed
                {
                    if !poses.iter().any(|(k, _, _)| *k == draw_key) {
                        poses.push((draw_key.clone(), serial, vertices));
                    }
                }
            }
            if !uploads.iter().any(|(k, _)| *k == draw_key) {
                uploads.push((draw_key.clone(), mesh));
            }
            draws.push((std::mem::take(&mut draw_key), placement_matrix(position, facing, 1.0)));
        }
    }
    if !paused
        && (walkers
            || map_mats.is_some()
            || map_vis.is_some()
            || map_pose.is_some()
            || !poses.is_empty()
            || !model_mats.is_empty()
            || !model_vis.is_empty())
    {
        ctx.request_repaint();
    } else if panel.models.values().any(|m| matches!(m, ModelState::Loading))
        || panel.actor_anims.loading()
        || panel.scene_anims.loading()
    {
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
    }
    Some(Instances { uploads, draws, poses, map_mats, map_vis, map_pose, model_mats, model_vis, overlay: None })
}

fn world(obj: &SceneObject) -> Vec3 {
    Vec3::new(obj.position[0], obj.position[1], obj.position[2])
}

fn gizmo_length(camera: &Camera) -> f32 {
    camera.distance * 0.16
}

fn dist_to_segment(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_sq();
    if len2 < 1e-6 {
        return p.distance(a);
    }
    let t = (((p - a).dot(ab)) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

fn ring_points(center: Vec3, axis: usize, radius: f32) -> Vec<Vec3> {
    let (u, v) = match axis {
        0 => (AXES[1], AXES[2]),
        1 => (AXES[2], AXES[0]),
        _ => (AXES[0], AXES[1]),
    };
    (0..=48)
        .map(|k| {
            let t = k as f32 / 48.0 * std::f32::consts::TAU;
            center.add(u.scale(t.cos() * radius)).add(v.scale(t.sin() * radius))
        })
        .collect()
}

/// Which gizmo handle (if any) is under the pointer: axis index (0=X, 1=Y, 2=Z, 3=uniform scale).
fn gizmo_hit(tool: Tool, obj: &SceneObject, camera: &Camera, rect: egui::Rect, pointer: egui::Pos2) -> Option<usize> {
    gizmo_hit_at(tool, world(obj), has_scale(obj), rotate_axes(obj), camera, rect, pointer)
}

pub(super) fn gizmo_hit_at(
    tool: Tool,
    c: Vec3,
    allow_scale: bool,
    rot_axes: &[usize],
    camera: &Camera,
    rect: egui::Rect,
    pointer: egui::Pos2,
) -> Option<usize> {
    let mvp = camera.mvp(rect.width() / rect.height());
    let origin = project(mvp, c, rect)?;
    let len = gizmo_length(camera);
    let mut best: Option<(usize, f32)> = None;
    let mut consider = |axis: usize, d: f32, limit: f32| {
        if d < limit && best.map(|(_, b)| d < b).unwrap_or(true) {
            best = Some((axis, d));
        }
    };
    match tool {
        Tool::Select => {}
        Tool::Move => {
            for a in 0..3 {
                if let Some(tip) = project(mvp, c.add(AXES[a].scale(len)), rect) {
                    consider(a, dist_to_segment(pointer, origin, tip), 7.0);
                }
            }
        }
        Tool::Scale => {
            if allow_scale {
                for a in 0..3 {
                    if let Some(tip) = project(mvp, c.add(AXES[a].scale(len)), rect) {
                        consider(a, dist_to_segment(pointer, origin, tip), 7.0);
                    }
                }
                consider(3, pointer.distance(origin), 9.0);
            }
        }
        Tool::Rotate => {
            for &a in rot_axes {
                let pts: Vec<Option<egui::Pos2>> = ring_points(c, a, len * 0.9).into_iter().map(|p| project(mvp, p, rect)).collect();
                for w in pts.windows(2) {
                    if let (Some(p), Some(q)) = (w[0], w[1]) {
                        consider(a, dist_to_segment(pointer, p, q), 6.0);
                    }
                }
            }
        }
    }
    best.map(|(a, _)| a)
}

/// Whether this object record actually stores a scale / box size in `level3d.bxon`.
fn has_position(obj: &SceneObject) -> bool {
    obj.kind != "exit"
        || obj.new_from.is_some()
        || obj.field_offsets.position.iter().any(|s| !s.is_empty())
}

fn has_scale(obj: &SceneObject) -> bool {
    obj.field_offsets.scale.iter().any(|s| !s.is_empty())
        || matches!(obj.kind.as_str(), "placement" | "transform" | "monster_zone" | "encounter_area")
}

/// Ray from the orbit camera through `ptr` intersected with horizontal plane `y = plane_y`.
fn screen_ray_xz(camera: &Camera, rect: egui::Rect, ptr: egui::Pos2, plane_y: f32) -> Option<[f32; 3]> {
    let eye = camera.eye();
    let fwd = camera.target.sub(eye).normalized();
    let right = fwd.cross(Vec3::new(0.0, 1.0, 0.0)).normalized();
    let up = right.cross(fwd).normalized();
    let ndc_x = ((ptr.x - rect.left()) / rect.width().max(1.0)) * 2.0 - 1.0;
    let ndc_y = 1.0 - ((ptr.y - rect.top()) / rect.height().max(1.0)) * 2.0;
    let tan_v = (camera.fov.to_radians() * 0.5).tan();
    let tan_h = tan_v * (rect.width() / rect.height().max(1.0));
    let dir = fwd.add(right.scale(ndc_x * tan_h)).add(up.scale(ndc_y * tan_v)).normalized();
    if dir.y.abs() < 1e-4 {
        return None;
    }
    let t = (plane_y - eye.y) / dir.y;
    if t <= 0.0 || t > 5000.0 {
        return None;
    }
    let hit = eye.add(dir.scale(t));
    Some([hit.x, plane_y, hit.z])
}

/// Hit-test a selected `monster_spawn`'s walk-path waypoints (`Some(k)`) and `spawn at` ring (`None`).
fn walk_point_hit(obj: &SceneObject, camera: &Camera, rect: egui::Rect, ptr: egui::Pos2) -> Option<(Option<usize>, [f32; 3])> {
    if (obj.kind != "monster_spawn" && obj.kind != "actor") || rect.width() <= 1.0 {
        return None;
    }
    let mvp = camera.mvp(rect.width() / rect.height());
    let lift = |p: [f32; 3]| Vec3::new(p[0], p[1] + 0.1, p[2]);
    let mut best: Option<(Option<usize>, [f32; 3], f32)> = None;
    for (k, pt) in path_points(obj).into_iter().enumerate() {
        if let Some(sp) = project(mvp, lift(pt), rect) {
            let d = sp.distance(ptr);
            if d < 10.0 && best.is_none_or(|(_, _, bd)| d < bd) {
                best = Some((Some(k), pt, d));
            }
        }
    }
    if let Some(at) = spawn_at(obj)
        && let Some(sp) = project(mvp, lift(at), rect)
    {
        let d = sp.distance(ptr);
        if d < 10.0 && best.is_none_or(|(_, _, bd)| d < bd) {
            best = Some((None, at, d));
        }
    }
    best.map(|(k, p, _)| (k, p))
}

fn set_walk_point(obj: &mut SceneObject, point: Option<usize>, pos: [f32; 3]) {
    if obj.kind == "actor" {
        if let (Some(k), Some(path)) = (point, obj.npc_path.as_mut())
            && let Some(q) = path.points.get_mut(k)
        {
            q.pos = pos;
        }
        return;
    }
    for p in &mut obj.props {
        if let Some((pt, axis)) = walk_axis(&p.name)
            && pt == point
        {
            p.value = pos[axis].to_bits() as i64;
        }
    }
}

/// Which rotation axes actually affect an object in-game / in the viewport.
/// Actors, gimmicks, and triggers stand upright on the floor and only use Y yaw.
fn rotate_axes(obj: &SceneObject) -> &'static [usize] {
    match obj.kind.as_str() {
        "transform" => &[0, 1, 2],
        "actor" | "gimmick" | "trigger" => &[1],
        _ => &[],
    }
}

fn draw_gizmo(painter: &egui::Painter, tool: Tool, obj: &SceneObject, camera: &Camera, rect: egui::Rect, hot: Option<usize>) {
    draw_gizmo_at(painter, tool, world(obj), has_scale(obj), rotate_axes(obj), camera, rect, hot);
}

pub(super) fn draw_gizmo_at(
    painter: &egui::Painter,
    tool: Tool,
    c: Vec3,
    allow_scale: bool,
    rot_axes: &[usize],
    camera: &Camera,
    rect: egui::Rect,
    hot: Option<usize>,
) {
    let mvp = camera.mvp(rect.width() / rect.height());
    let Some(origin) = project(mvp, c, rect) else { return };
    let len = gizmo_length(camera);
    let color = |a: usize| {
        let base = AXIS_COLORS[a];
        if hot == Some(a) { egui::Color32::from_rgb(0xff, 0xe0, 0x6a) } else { base }
    };
    match tool {
        Tool::Select => {}
        Tool::Move | Tool::Scale => {
            if tool == Tool::Scale && !allow_scale {
                // This record type has no scale field in level3d.bxon.
            } else {
                for a in 0..3 {
                    let Some(tip) = project(mvp, c.add(AXES[a].scale(len)), rect) else { continue };
                    painter.line_segment([origin, tip], egui::Stroke::new(if hot == Some(a) { 3.5 } else { 2.5 }, color(a)));
                    if tool == Tool::Move {
                        let dir = (tip - origin).normalized();
                        let side = egui::vec2(-dir.y, dir.x);
                        painter.add(egui::Shape::convex_polygon(
                            vec![tip + dir * 9.0, tip - dir * 3.0 + side * 5.0, tip - dir * 3.0 - side * 5.0],
                            color(a),
                            egui::Stroke::NONE,
                        ));
                    } else {
                        painter.rect_filled(egui::Rect::from_center_size(tip, egui::vec2(9.0, 9.0)), 1.0, color(a));
                    }
                }
                if tool == Tool::Scale {
                    let c3 = if hot == Some(3) { egui::Color32::from_rgb(0xff, 0xe0, 0x6a) } else { egui::Color32::WHITE };
                    painter.rect_filled(egui::Rect::from_center_size(origin, egui::vec2(11.0, 11.0)), 1.0, c3);
                }
            }
        }
        Tool::Rotate => {
            for &a in rot_axes {
                let pts: Vec<egui::Pos2> = ring_points(c, a, len * 0.9).into_iter().filter_map(|p| project(mvp, p, rect)).collect();
                painter.add(egui::Shape::line(pts, egui::Stroke::new(if hot == Some(a) { 3.0 } else { 2.0 }, color(a))));
            }
        }
    }
    painter.circle_filled(origin, 3.0, egui::Color32::WHITE);
}

// ---------------------------------------------------------------------------
// Blender-style 3D Orientation Gizmo (top-right corner of the 3D viewport)
// ---------------------------------------------------------------------------

const ORIENT_R: f32 = 34.0;
const ORIENT_HIT_R: f32 = ORIENT_R + 14.0;

struct OrientAxis {
    label: &'static str,
    axis: usize,
    positive: bool,
    screen: egui::Pos2,
    depth: f32, // smaller = closer to camera
    color: egui::Color32,
}

fn orient_gizmo_center(rect: egui::Rect) -> egui::Pos2 {
    egui::pos2(rect.right() - 54.0, rect.top() + 54.0)
}

/// Project the 6 world axes (±X, ±Y, ±Z) into the top-right orientation gizmo, sorted back-to-front.
fn orient_gizmo_axes(camera: &Camera, rect: egui::Rect) -> Vec<OrientAxis> {
    let center = orient_gizmo_center(rect);
    let eye = camera.eye();
    let fwd = camera.target.sub(eye).normalized();
    let right = fwd.cross(Vec3::new(0.0, 1.0, 0.0)).normalized();
    let up = right.cross(fwd).normalized();
    let specs: [(&str, usize, bool, Vec3, egui::Color32); 6] = [
        ("X", 0, true, Vec3::new(1.0, 0.0, 0.0), egui::Color32::from_rgb(0xf2, 0x4b, 0x5c)),
        ("-X", 0, false, Vec3::new(-1.0, 0.0, 0.0), egui::Color32::from_rgb(0xf2, 0x4b, 0x5c)),
        ("Y", 1, true, Vec3::new(0.0, 1.0, 0.0), egui::Color32::from_rgb(0x7c, 0xc9, 0x3b)),
        ("-Y", 1, false, Vec3::new(0.0, -1.0, 0.0), egui::Color32::from_rgb(0x7c, 0xc9, 0x3b)),
        ("Z", 2, true, Vec3::new(0.0, 0.0, 1.0), egui::Color32::from_rgb(0x3b, 0x8e, 0xf2)),
        ("-Z", 2, false, Vec3::new(0.0, 0.0, -1.0), egui::Color32::from_rgb(0x3b, 0x8e, 0xf2)),
    ];
    let mut out: Vec<OrientAxis> = specs
        .into_iter()
        .map(|(label, axis, positive, dir, color)| {
            let sx = dir.dot(right);
            let sy = -dir.dot(up);
            let depth = dir.dot(fwd);
            OrientAxis {
                label,
                axis,
                positive,
                screen: center + egui::vec2(sx, sy) * ORIENT_R,
                depth,
                color,
            }
        })
        .collect();
    // Farthest (largest depth) first so closer handles paint on top.
    out.sort_by(|a, b| b.depth.total_cmp(&a.depth));
    out
}

/// Front-most axis handle under `ptr`, if any.
fn orient_gizmo_hit(camera: &Camera, rect: egui::Rect, ptr: egui::Pos2) -> Option<(usize, bool)> {
    if rect.width() < 160.0 || rect.height() < 160.0 {
        return None;
    }
    let axes = orient_gizmo_axes(camera, rect);
    // Iterate front-to-back (reverse of paint order).
    for a in axes.iter().rev() {
        let r = if a.positive { 11.5 } else { 10.0 };
        if ptr.distance(a.screen) <= r {
            return Some((a.axis, a.positive));
        }
    }
    None
}

/// Snap the camera to look down `axis` from its `positive` side; if already there, flip to the opposite side (Blender style).
fn orient_gizmo_snap(camera: &mut Camera, axis: usize, positive: bool) {
    let norm_az = |a: f32| {
        let mut x = a % 360.0;
        if x > 180.0 { x -= 360.0; }
        if x < -180.0 { x += 360.0; }
        x
    };
    let cur_az = norm_az(camera.azimuth);
    let cur_el = camera.elevation;
    let angle_close = |a: f32, b: f32| norm_az(a - b).abs() < 2.0;

    match (axis, positive) {
        (0, true) => {
            if angle_close(cur_az, 90.0) && cur_el.abs() < 2.0 {
                camera.azimuth = -90.0;
            } else {
                camera.azimuth = 90.0;
            }
            camera.elevation = 0.0;
        }
        (0, false) => {
            if angle_close(cur_az, -90.0) && cur_el.abs() < 2.0 {
                camera.azimuth = 90.0;
            } else {
                camera.azimuth = -90.0;
            }
            camera.elevation = 0.0;
        }
        (1, true) => {
            camera.elevation = if cur_el >= 87.0 { -89.0 } else { 89.0 };
        }
        (1, false) => {
            camera.elevation = if cur_el <= -87.0 { 89.0 } else { -89.0 };
        }
        (2, true) => {
            if angle_close(cur_az, 0.0) && cur_el.abs() < 2.0 {
                camera.azimuth = 180.0;
            } else {
                camera.azimuth = 0.0;
            }
            camera.elevation = 0.0;
        }
        _ => {
            if angle_close(cur_az, 180.0) && cur_el.abs() < 2.0 {
                camera.azimuth = 0.0;
            } else {
                camera.azimuth = 180.0;
            }
            camera.elevation = 0.0;
        }
    }
}

fn draw_orient_gizmo(painter: &egui::Painter, camera: &Camera, rect: egui::Rect, hover: Option<egui::Pos2>, dragging: bool) {
    if rect.width() < 160.0 || rect.height() < 160.0 {
        return;
    }
    let center = orient_gizmo_center(rect);
    let inside = dragging || hover.is_some_and(|p| p.distance(center) <= ORIENT_HIT_R);
    if inside {
        painter.circle_filled(center, ORIENT_HIT_R - 2.0, egui::Color32::from_rgba_unmultiplied(255, 255, 255, if dragging { 26 } else { 16 }));
    }
    let hot = hover.and_then(|p| orient_gizmo_hit(camera, rect, p));
    let axes = orient_gizmo_axes(camera, rect);
    for a in &axes {
        let is_hot = hot == Some((a.axis, a.positive));
        if a.positive {
            let dir = a.screen - center;
            let len = dir.length();
            if len > 10.0 {
                let end = center + dir * ((len - 9.5) / len);
                painter.line_segment([center, end], egui::Stroke::new(2.2, a.color));
            }
            let r = if is_hot { 10.8 } else { 9.8 };
            let fill = if is_hot { a.color.gamma_multiply(1.15) } else { a.color };
            painter.circle_filled(a.screen, r, fill);
            painter.text(
                a.screen,
                egui::Align2::CENTER_CENTER,
                a.label,
                egui::FontId::proportional(11.0),
                egui::Color32::from_rgb(0x11, 0x13, 0x18),
            );
        } else {
            let r = if is_hot { 9.5 } else { 8.0 };
            let alpha = if is_hot { 150 } else { 52 };
            painter.circle_filled(a.screen, r, egui::Color32::from_rgba_unmultiplied(a.color.r(), a.color.g(), a.color.b(), alpha));
            painter.circle_stroke(a.screen, r, egui::Stroke::new(if is_hot { 2.0 } else { 1.6 }, a.color));
            if is_hot {
                painter.text(
                    a.screen,
                    egui::Align2::CENTER_CENTER,
                    a.label,
                    egui::FontId::proportional(9.5),
                    egui::Color32::WHITE,
                );
            }
        }
    }
}

fn editor_viewport(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene) {
    let mut camera = app.panels.editor.camera;
    let opts = RenderOptions {
        wireframe: app.panels.editor.wireframe,
        show_grid: app.panels.editor.show_grid,
        show_axes: app.panels.editor.show_axes,
        flat: app.panels.editor.flat,
        light_overrides: app.panels.editor.lights.map_overrides(),
        chara_light_override: app.panels.editor.lights.chara_override(),
        ..Default::default()
    };
    let mesh = app.panels.editor.mesh.as_ref().map(|m| (app.panels.editor.mesh_id, m.clone()));
    let mut instances = actor_instances(app, ui.ctx());
    if let Some(inst) = instances.as_mut() {
        inst.overlay = collision_edit::gpu_lines(&mut app.panels.editor);
    }
    let response = paint_mesh_viewport_scene(ui, app.renderer(), &camera, opts, mesh, None, instances, false);
    let rect = response.rect;
    let pointer = response.interact_pointer_pos();
    let hover = response.hover_pos();
    let tool = app.panels.editor.tool;
    let selected = app.panels.editor.selected_object.filter(|i| *i < scene.objects.len());
    let live_selected = selected.and_then(|i| app.panels.editor.scene.as_ref().and_then(|s| s.objects.get(i)).cloned());

    // -- drag handling: orientation gizmo, walk waypoint, or gizmo handle first, otherwise orbit
    let on_orient_gizmo = rect.width() >= 160.0
        && rect.height() >= 160.0
        && pointer.or(hover).is_some_and(|p| p.distance(orient_gizmo_center(rect)) <= ORIENT_HIT_R);
    if response.drag_started_by(egui::PointerButton::Primary) {
        if on_orient_gizmo {
            app.panels.editor.orient_drag = true;
            app.panels.editor.gizmo = None;
            app.panels.editor.walk_drag = None;
            app.panels.editor.collision_gizmo = None;
            app.panels.editor.marquee = None;
        } else {
        let walk_hit = match (&live_selected, pointer) {
            (Some(obj), Some(p)) if !obj.deleted => walk_point_hit(obj, &camera, rect, p),
            _ => None,
        };
        let handle = if walk_hit.is_some() {
            None
        } else {
            match (&live_selected, pointer) {
                (Some(obj), Some(p)) if rect.width() > 1.0 && has_position(obj) => gizmo_hit(tool, obj, &camera, rect, p),
                _ => None,
            }
        };
        if let (Some((pt, start)), Some(i), Some(p)) = (walk_hit, selected, pointer) {
            app.panels.editor.begin_change();
            app.panels.editor.gizmo = None;
            if let Some(id) = live_selected.as_ref().filter(|o| o.kind == "actor").map(|o| o.id.clone()) {
                super::npc_walk::select_point(ui.ctx(), &id, pt);
            }
            app.panels.editor.walk_drag = Some(WalkPointDrag { object: i, point: pt, start, pointer: p });
        } else if let (Some(axis), Some(i), Some(obj), Some(p)) = (handle, selected, &live_selected, pointer) {
            let start = match tool {
                Tool::Move => obj.position,
                Tool::Rotate => obj.rotation,
                _ => obj.scale,
            };
            app.panels.editor.begin_change();
            app.panels.editor.walk_drag = None;
            app.panels.editor.collision_gizmo = None;
            app.panels.editor.gizmo = Some(GizmoDrag { object: i, tool, axis, start, pointer: p });
        } else if let (Some(p), true) = (pointer, pointer.is_some_and(|pt| light_edit::handle_hit(&app.panels.editor, &camera, rect, pt))) {
            app.panels.editor.gizmo = None;
            app.panels.editor.walk_drag = None;
            app.panels.editor.collision_gizmo = None;
            app.panels.editor.marquee = None;
            light_edit::begin_drag(&mut app.panels.editor, p);
        } else if let (Some(p), Some(axis)) = (pointer, pointer.and_then(|pt| collision_edit::gizmo_hit(&app.panels.editor, &camera, rect, pt))) {
            app.panels.editor.gizmo = None;
            app.panels.editor.walk_drag = None;
            collision_edit::begin_gizmo_drag(&mut app.panels.editor, axis, p);
        } else if !ui.input(|i| i.modifiers.command)
            && let (Some(p), Some(vi)) = (pointer, pointer.and_then(|pt| collision_edit::vertex_hit(&app.panels.editor, &camera, rect, pt)))
        {
            app.panels.editor.gizmo = None;
            app.panels.editor.walk_drag = None;
            app.panels.editor.marquee = None;
            collision_edit::begin_vertex_drag(&mut app.panels.editor, vi, p);
        } else {
            app.panels.editor.gizmo = None;
            app.panels.editor.walk_drag = None;
            app.panels.editor.collision_gizmo = None;
            if tool == Tool::Select || ui.input(|i| i.modifiers.command || i.modifiers.shift) {
                app.panels.editor.marquee = pointer;
            }
        }
        }
    }
    if response.dragged_by(egui::PointerButton::Primary) {
        if app.panels.editor.orient_drag {
            let d = response.drag_delta();
            if d != egui::Vec2::ZERO {
                camera.orbit(d.x, d.y);
            }
        } else if app.panels.editor.marquee.is_some() {
            // box select: no orbit while the rectangle is being dragged
        } else if let (true, Some(ptr)) = (app.panels.editor.lights.drag.is_some(), pointer) {
            light_edit::update_drag(&mut app.panels.editor, &camera, rect, ptr);
        } else if let (true, Some(ptr)) = (app.panels.editor.collision_gizmo.is_some(), pointer) {
            let d = response.drag_delta();
            let raw = ui.input(|i| i.pointer.motion().unwrap_or(egui::Vec2::ZERO));
            let frame_d = egui::vec2(
                if d.x.abs() > 1e-4 { d.x } else { raw.x },
                if d.y.abs() > 1e-4 { d.y } else { raw.y },
            );
            collision_edit::update_gizmo_drag(&mut app.panels.editor, &camera, rect, ptr, frame_d);
        } else if let (Some(wd), Some(ptr)) = (app.panels.editor.walk_drag, pointer) {
            let snap = app.panels.editor.snap;
            let step = app.panels.editor.snap_step.max(0.001);
            let rounded = |v: f32| if snap { (v / step).round() * step } else { v };
            let mut next = wd.start;
            if ui.input(|i| i.modifiers.shift) {
                let dy = (wd.pointer.y - ptr.y) * camera.distance * 0.0025;
                next[1] = rounded(wd.start[1] + dy);
            } else if let (Some(p0), Some(p1)) = (
                screen_ray_xz(&camera, rect, wd.pointer, wd.start[1]),
                screen_ray_xz(&camera, rect, ptr, wd.start[1]),
            ) {
                next[0] = rounded(wd.start[0] + (p1[0] - p0[0]));
                next[2] = rounded(wd.start[2] + (p1[2] - p0[2]));
            }
            if let Some(obj) = app.panels.editor.scene.as_mut().map(Arc::make_mut).and_then(|s| s.objects.get_mut(wd.object)) {
                set_walk_point(obj, wd.point, next);
            }
        } else if let (Some(g), Some(ptr)) = (app.panels.editor.gizmo, pointer) {
            let mvp = camera.mvp(rect.width() / rect.height());
            let snap = app.panels.editor.snap;
            let step = app.panels.editor.snap_step.max(0.001);
            let obj_pos = app
                .panels
                .editor
                .scene
                .as_ref()
                .and_then(|s| s.objects.get(g.object))
                .map(world)
                .unwrap_or_else(Vec3::zero);
            let len = gizmo_length(&camera);
            let delta = ptr - g.pointer;
            let mut value = g.start;
            let rounded = |v: f32, s: f32| if snap { (v / s).round() * s } else { v };
            match g.tool {
                Tool::Move | Tool::Scale if g.axis < 3 => {
                    if let (Some(o), Some(t)) = (project(mvp, obj_pos, rect), project(mvp, obj_pos.add(AXES[g.axis].scale(len)), rect)) {
                        let screen = t - o;
                        let px = screen.length().max(1.0);
                        let along = delta.dot(screen / px) / px * len;
                        value[g.axis] = rounded(g.start[g.axis] + along, step);
                    }
                }
                Tool::Scale => {
                    let factor = (1.0 + (delta.x - delta.y) * 0.005).max(0.01);
                    for k in 0..3 {
                        value[k] = g.start[k] * factor;
                    }
                }
                Tool::Rotate => {
                    let turn = delta.x * 0.012;
                    let snapped = if snap { (turn / 0.261_799_4).round() * 0.261_799_4 } else { turn };
                    value[g.axis] = g.start[g.axis] + snapped;
                }
                _ => {}
            }
            if g.tool == Tool::Move {
                // the whole Shift+click / box selection follows the dragged node
                let extra = app.panels.editor.multi.clone();
                if let Some(scene) = app.panels.editor.scene.as_mut().map(Arc::make_mut)
                    && let Some(old) = scene.objects.get(g.object).map(|o| o.position) {
                        for i in extra {
                            if i != g.object
                                && let Some(o) = scene.objects.get_mut(i) {
                                    for a in 0..3 {
                                        o.position[a] += value[a] - old[a];
                                    }
                                }
                        }
                    }
            }
            if let Some(obj) = app.panels.editor.scene.as_mut().map(Arc::make_mut).and_then(|s| s.objects.get_mut(g.object)) {
                match g.tool {
                    Tool::Move => obj.position = value,
                    Tool::Rotate => obj.rotation = value,
                    _ => obj.scale = value,
                }
            }
        } else {
            let d = response.drag_delta();
            if d != egui::Vec2::ZERO {
                camera.orbit(d.x, d.y);
            }
        }
    }
    if response.drag_stopped_by(egui::PointerButton::Primary) {
        app.panels.editor.orient_drag = false;
        app.panels.editor.lights.drag = None;
        app.panels.editor.gizmo = None;
        app.panels.editor.walk_drag = None;
        app.panels.editor.collision_gizmo = None;
        if let (Some(start), Some(end)) = (app.panels.editor.marquee.take(), pointer.or(hover))
            && rect.width() > 1.0 {
                let sel_rect = egui::Rect::from_two_pos(start, end);
                let additive = ui.input(|i| i.modifiers.shift || i.modifiers.command);
                if collision_edit::marquee_select_verts(&mut app.panels.editor, &camera, rect, sel_rect, additive) {
                    // Box-selected vertices of the active collision shape/mesh
                } else {
                    let mvp = camera.mvp(rect.width() / rect.height());
                    let hits: Vec<usize> = app
                        .panels
                        .editor
                        .scene
                        .as_ref()
                        .map(|s| {
                            s.objects
                                .iter()
                                .enumerate()
                                .filter(|(_, o)| !o.deleted && has_position(o) && project(mvp, world(o), rect).map(|p| sel_rect.contains(p)).unwrap_or(false))
                                .map(|(i, _)| i)
                                .collect()
                        })
                        .unwrap_or_default();
                    let p = &mut app.panels.editor;
                    p.multi.clear();
                    if let Some((first, rest)) = hits.split_first() {
                        p.selected_object = Some(*first);
                        p.multi = rest.to_vec();
                        p.status = format!("Box selected {} node(s)", hits.len());
                    } else {
                        p.selected_object = None;
                    }
                }
            }
    }
    if response.dragged_by(egui::PointerButton::Secondary) {
        let d = response.drag_delta();
        if d != egui::Vec2::ZERO {
            if ui.input(|i| i.modifiers.alt) {
                camera.pan(d.x, d.y, rect.height());
            } else {
                camera.look(d.x, d.y);
            }
        }
    }
    if response.dragged_by(egui::PointerButton::Middle) {
        let d = response.drag_delta();
        if d != egui::Vec2::ZERO {
            camera.pan(d.x, d.y, rect.height());
        }
    }
    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
    if response.hovered() && scroll != 0.0 {
        camera.zoom(scroll);
    }
    // WASD + Space/Shift flight controls (active when no text field has keyboard focus).
    if !ui.ctx().egui_wants_keyboard_input() {
        let dragging_edit = app.panels.editor.marquee.is_some()
            || app.panels.editor.gizmo.is_some()
            || app.panels.editor.walk_drag.is_some()
            || app.panels.editor.collision_gizmo.is_some()
            || app.panels.editor.lights.drag.is_some();
        let (mut fwd, mut rgt, up, dt) = ui.input(|i| {
            let allow_keys = !i.modifiers.command && !i.modifiers.alt;
            let mut fwd = 0.0f32;
            let mut rgt = 0.0f32;
            let mut up = 0.0f32;
            if allow_keys {
                if i.key_down(egui::Key::W) {
                    fwd += 1.0;
                }
                if i.key_down(egui::Key::S) {
                    fwd -= 1.0;
                }
                if i.key_down(egui::Key::D) {
                    rgt += 1.0;
                }
                if i.key_down(egui::Key::A) {
                    rgt -= 1.0;
                }
                if i.key_down(egui::Key::Space) {
                    up += 1.0;
                }
                // Only fly down with Shift when not box-selecting or dragging a gizmo/walk point.
                if i.modifiers.shift && !dragging_edit {
                    up -= 1.0;
                }
            }
            (fwd, rgt, up, i.stable_dt.clamp(0.0, 0.1))
        });
        let horiz_len = (fwd * fwd + rgt * rgt).sqrt();
        if horiz_len > 1.0 {
            fwd /= horiz_len;
            rgt /= horiz_len;
        }
        if fwd != 0.0 || rgt != 0.0 || up != 0.0 {
            let speed = (camera.distance * 0.85).clamp(4.0, 120.0) * app.panels.editor.fly_speed.clamp(0.1, 10.0);
            camera.fly(fwd * speed * dt, rgt * speed * dt, up * speed * dt);
            ui.ctx().request_repaint();
        }
    }
    app.panels.editor.camera = camera;

    // walk paths follow a moved spawn point
    if let Some(sc) = app.panels.editor.scene.as_mut().map(Arc::make_mut) {
        sync_walk_anchors(&mut sc.objects);
        sync_npc_paths(&mut sc.objects);
    }
    // -- overlay: markers, bounds, gizmo
    let live_scene = app.panels.editor.scene.clone().unwrap_or_else(|| Arc::new(scene.clone()));
    let hot = match (&live_selected, hover) {
        // a walk path point under the pointer wins over the gizmo (same order as the drag)
        (Some(obj), Some(p))
            if app.panels.editor.gizmo.is_none()
                && app.panels.editor.walk_drag.is_none()
                && rect.width() > 1.0
                && has_position(obj)
                && (obj.deleted || walk_point_hit(obj, &camera, rect, p).is_none()) =>
        {
            gizmo_hit(tool, obj, &camera, rect, p)
        }
        (Some(_), Some(_)) if app.panels.editor.gizmo.is_none() => None,
        _ => app.panels.editor.gizmo.map(|g| g.axis),
    };
    if rect.width() > 1.0 && rect.height() > 1.0 {
        let mvp = camera.mvp(rect.width() / rect.height());
        let painter = ui.painter_at(rect);
        let mut picked: Option<(usize, f32)> = None;
        if app.panels.editor.show_objects {
            // When showing All groups, collapse co-located copies of the same NPC (within 1 m) into a single
            // marker with a `×N` badge so overlapping story states don't clutter the viewport.
            let mut stack_count: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
            let mut stack_skip: std::collections::HashSet<usize> = std::collections::HashSet::new();
            if app.panels.editor.group_filter.is_none() {
                let mut seen: Vec<(i64, [f32; 3], Vec<usize>)> = Vec::new();
                for (i, obj) in live_scene.objects.iter().enumerate() {
                    if obj.deleted || obj.kind != "actor" || hidden_layout(&live_scene, obj) || actor_filtered_out(&app.panels.editor, obj, i) {
                        continue;
                    }
                    let Some(eid) = obj.props.iter().find(|p| p.name == "entity id").map(|p| p.value) else { continue };
                    if let Some((_, _, members)) = seen.iter_mut().find(|(e, pos, _)| {
                        *e == eid && (pos[0] - obj.position[0]).hypot(pos[2] - obj.position[2]) < 1.0
                    }) {
                        members.push(i);
                    } else {
                        seen.push((eid, obj.position, vec![i]));
                    }
                }
                for (_, _, members) in seen {
                    if members.len() > 1 {
                        let rep = members
                            .iter()
                            .copied()
                            .find(|m| selected == Some(*m) || app.panels.editor.multi.contains(m))
                            .unwrap_or(members[0]);
                        stack_count.insert(rep, members.len());
                        for m in members {
                            if m != rep {
                                stack_skip.insert(m);
                            }
                        }
                    }
                }
            }
            for (i, obj) in live_scene.objects.iter().enumerate() {
                if obj.deleted
                    || (obj.kind == "exit" && obj.position == [0.0, 0.0, 0.0])
                    || hidden_layout(&live_scene, obj)
                    || actor_filtered_out(&app.panels.editor, obj, i)
                    || stack_skip.contains(&i)
                {
                    continue;
                }
                let Some(pos) = project(mvp, world(obj), rect) else { continue };
                let is_sel = selected == Some(i) || app.panels.editor.multi.contains(&i);
                let dimmed = actor_dimmed(&app.panels.editor, obj, i);
                let base = kind_color(&obj.kind);
                let color = if is_sel {
                    theme::ACCENT
                } else if dimmed {
                    egui::Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), 65)
                } else {
                    base
                };
                let r = if is_sel { 5.5 } else if dimmed { 2.2 } else { 3.2 };
                painter.circle_filled(pos, r, color);
                painter.circle_stroke(pos, r + 1.0, egui::Stroke::new(1.0, egui::Color32::from_black_alpha(if dimmed { 60 } else { 180 })));
                if !dimmed && (obj.kind == "actor" || (obj.kind == "gimmick" && obj.field_offsets.rotation.iter().any(|s| !s.is_empty()))) {
                    // facing: the game's rotation about the vertical axis, 0 = +Z (actors and chests)
                    let ry = obj.rotation[1];
                    let tip = Vec3::new(obj.position[0] + ry.sin() * 1.0, obj.position[1], obj.position[2] + ry.cos() * 1.0);
                    if let Some(t) = project(mvp, tip, rect) {
                        painter.line_segment([pos, t], egui::Stroke::new(if is_sel { 2.5 } else { 1.5 }, color));
                    }
                }
                if let Some(&n) = stack_count.get(&i) {
                    let badge = egui::Rect::from_min_size(pos + egui::vec2(5.0, -13.0), egui::vec2(20.0, 12.0));
                    painter.rect_filled(badge, 3.0, egui::Color32::from_rgba_unmultiplied(24, 28, 36, 215));
                    painter.rect_stroke(badge, 3.0, egui::Stroke::new(1.0, if is_sel { theme::ACCENT } else { base }), egui::StrokeKind::Inside);
                    painter.text(badge.center(), egui::Align2::CENTER_CENTER, format!("\u{d7}{n}"), egui::FontId::proportional(9.5), theme::TEXT);
                }
                // zones always (their box is the full area monsters appear in), brighter when selected
                if obj.kind == "monster_zone" || (is_sel && obj.kind == "encounter_area") {
                    draw_bounds_box(&painter, mvp, obj, rect, if is_sel { base } else { base.gamma_multiply(0.45) });
                }
                let walk = path_points(obj);
                if !walk.is_empty() {
                    let hot_wp = if is_sel {
                        app.panels.editor.walk_drag.map(|w| Some(w.point)).unwrap_or_else(|| {
                            hover.and_then(|p| walk_point_hit(obj, &camera, rect, p).map(|(pt, _)| pt)).or_else(|| {
                                (obj.kind == "actor").then(|| super::npc_walk::selected_point(ui.ctx(), &obj.id).map(Some)).flatten()
                            })
                        })
                    } else {
                        None
                    };
                    draw_walk_path(&painter, mvp, rect, obj, &walk, base, is_sel, selected.is_some() && !is_sel, hot_wp);
                }
                // the wander ring only means something without a path (path followers patrol and ignore it)
                if obj.kind == "monster_spawn" && walk.is_empty()
                    && let Some(sp) = obj.props.iter().find(|p| p.name == "spread" && p.ty == "f32") {
                        let r = f32::from_bits(sp.value as u32);
                        if r.is_finite() && r > 0.0 && r < 200.0 {
                            let ring: Vec<egui::Pos2> = (0..=32)
                                .filter_map(|k| {
                                    let a = k as f32 / 32.0 * std::f32::consts::TAU;
                                    project(mvp, Vec3::new(obj.position[0] + a.cos() * r, obj.position[1] + 0.05, obj.position[2] + a.sin() * r), rect)
                                })
                                .collect();
                            if ring.len() > 2 {
                                painter.add(egui::Shape::line(ring, egui::Stroke::new(if is_sel { 1.5 } else { 1.0 }, base.gamma_multiply(if is_sel { 1.0 } else { 0.5 }))));
                            }
                        }
                    }
                if app.panels.editor.show_bounds && obj.kind == "placement" && (is_sel || live_scene.objects.len() < 400) {
                    draw_bounds_box(&painter, mvp, obj, rect, color);
                }
                if (!dimmed && app.panels.editor.show_labels) || is_sel {
                    painter.text(
                        pos + egui::vec2(8.0, -8.0),
                        egui::Align2::LEFT_BOTTOM,
                        object_label(i, obj),
                        egui::FontId::proportional(11.0),
                        if is_sel { theme::TEXT } else { theme::TEXT_DIM },
                    );
                }
                if let Some(p) = hover {
                    let d = p.distance(pos);
                    if d < 10.0 && picked.map(|(_, best)| d < best).unwrap_or(true) {
                        picked = Some((i, d));
                    }
                }
            }
        }
        level_map::draw_overlay(&app.panels.editor, &painter, mvp, rect);
        level_events::draw_badges(&app.panels.editor, &painter, mvp, rect, &live_scene);
        level_tools::draw_walk(&app.panels.editor, &painter, mvp, rect);
        let hot_coll_gizmo = if app.panels.editor.collision_gizmo.is_some() {
            app.panels.editor.collision_gizmo.as_ref().map(|g| g.axis)
        } else {
            hover.and_then(|pt| collision_edit::gizmo_hit(&app.panels.editor, &camera, rect, pt))
        };
        collision_edit::draw_overlay(&app.panels.editor, &painter, &camera, mvp, rect, hover, hot_coll_gizmo);
        light_edit::draw_overlay(&app.panels.editor, &painter, &camera, mvp, rect, hover);
        if let Some(obj) = live_scene.objects.get(selected.unwrap_or(usize::MAX)).filter(|o| !o.deleted && has_position(o)) {
            draw_gizmo(&painter, tool, obj, &camera, rect, hot);
        }
        // Alt+click: a new last point of the selected character's walk path, on the ground at the character's height
        let alt_add = response.clicked() && ui.input(|i| i.modifiers.alt);
        if alt_add
            && let (Some(i), Some(p)) = (selected, pointer.or(hover))
            && let Some(obj) = live_scene.objects.get(i).filter(|o| o.kind == "actor" && o.shape == 100 && !o.deleted)
        {
            let y = obj.npc_path.as_ref().and_then(|q| q.points.last()).map_or(obj.position[1], |q| q.pos[1]);
            if let Some(at) = screen_ray_xz(&camera, rect, p, y) {
                let panel = &mut app.panels.editor;
                panel.begin_change();
                if let Some(o) = panel.scene.as_mut().map(Arc::make_mut).and_then(|s| s.objects.get_mut(i)) {
                    let dim = dqxi_formats::npc_path::Dim::D3;
                    let path = o.npc_path.get_or_insert_with(|| dqxi_formats::npc_path::NpcPath {
                        points: vec![dqxi_formats::npc_path::PathPoint::new(dim, o.position)],
                        header_tail: vec![],
                    });
                    path.points.push(dqxi_formats::npc_path::PathPoint::new(dim, at));
                    o.path_anchor.get_or_insert(o.position);
                    panel.status = format!("walk path point {} added", path.points.len());
                }
            }
        }
        // clicking a point of the selected object's walk path picks that point (the object stays selected)
        let walk_click = if response.clicked() && hot.is_none() && !alt_add {
            match (selected.and_then(|i| live_scene.objects.get(i)).filter(|o| !o.deleted), pointer.or(hover)) {
                (Some(obj), Some(p)) => walk_point_hit(obj, &camera, rect, p).map(|(k, _)| (obj.id.clone(), obj.kind == "actor", k)),
                _ => None,
            }
        } else {
            None
        };
        if let Some((id, is_actor, k)) = &walk_click {
            if *is_actor {
                super::npc_walk::select_point(ui.ctx(), id, *k);
            }
            if let Some(k) = k {
                app.panels.editor.status = format!("walk path point {} \u{b7} drag to move it", k + 1);
            }
        }
        // Clicking the top-right Blender-style orientation gizmo snaps to that axis
        let mut orient_clicked = false;
        if response.clicked()
            && let Some(pt) = pointer.or(hover)
            && rect.width() >= 160.0
            && rect.height() >= 160.0
            && pt.distance(orient_gizmo_center(rect)) <= ORIENT_HIT_R
        {
            orient_clicked = true;
            if let Some((axis, pos)) = orient_gizmo_hit(&camera, rect, pt) {
                orient_gizmo_snap(&mut camera, axis, pos);
                app.panels.editor.camera = camera;
            }
        }
        // Double-clicking a collision vertex dot selects and focuses it (center in frame & orbit around it)
        let mut vert_dbl_clicked = false;
        if response.double_clicked() && !orient_clicked && hot.is_none() && hot_coll_gizmo.is_none()
            && let Some(vi) = pointer.or(hover).and_then(|pt| collision_edit::vertex_hit(&app.panels.editor, &camera, rect, pt))
        {
            collision_edit::click_vertex(&mut app.panels.editor, vi, false);
            collision_edit::focus_selection(&mut app.panels.editor);
            camera = app.panels.editor.camera;
            vert_dbl_clicked = true;
        }
        // clicking a marker, collision vertex, or collision shape selects it; clicking empty space deselects
        if response.clicked() && !orient_clicked && !vert_dbl_clicked && hot.is_none() && hot_coll_gizmo.is_none() && !alt_add && walk_click.is_none() {
            let additive = ui.input(|inp| inp.modifiers.shift || inp.modifiers.command);
            let vert_hit = pointer.or(hover).and_then(|pt| collision_edit::vertex_hit(&app.panels.editor, &camera, rect, pt));
            if let Some(vi) = vert_hit {
                collision_edit::click_vertex(&mut app.panels.editor, vi, additive);
            } else if let Some((i, _)) = picked {
                collision_edit::select_pick(&mut app.panels.editor, None);
                if additive && app.panels.editor.selected_object.is_some() {
                    let p = &mut app.panels.editor;
                    if let Some(at) = p.multi.iter().position(|m| *m == i) {
                        p.multi.remove(at);
                    } else if p.selected_object != Some(i) {
                        p.multi.push(i);
                    }
                } else {
                    app.panels.editor.selected_object = Some(i);
                    app.panels.editor.multi.clear();
                    app.panels.editor.tree_scroll = true;
                }
            } else if let Some(cpick) = pointer.or(hover).and_then(|pt| collision_edit::shape_hit(&app.panels.editor, &camera, rect, pt)) {
                collision_edit::select_pick(&mut app.panels.editor, Some(cpick));
            } else if !additive {
                app.panels.editor.selected_object = None;
                app.panels.editor.multi.clear();
                collision_edit::select_pick(&mut app.panels.editor, None);
            }
        }
        if let (Some(start), Some(now)) = (app.panels.editor.marquee, hover.or(pointer)) {
            let r = egui::Rect::from_two_pos(start, now);
            painter.rect_filled(r, 0.0, theme::ACCENT.gamma_multiply(0.15));
            painter.rect_stroke(r, 0.0, egui::Stroke::new(1.0, theme::ACCENT), egui::StrokeKind::Inside);
        }
        // viewport HUD
        let hud = format!(
            "{}  \u{b7}  {}  \u{b7}  {}",
            tool.label(),
            if app.panels.editor.snap { format!("snap {}", app.panels.editor.snap_step) } else { "free".into() },
            app.panels.editor.status
        );
        let left = painter.text(
            rect.left_bottom() + egui::vec2(10.0, -8.0),
            egui::Align2::LEFT_BOTTOM,
            hud,
            egui::FontId::proportional(11.0),
            theme::TEXT_FAINT,
        );
        {
            // left out where it would run into the text on the left
            let keys = painter.layout_no_wrap(
                if tool == Tool::Select {
                    "WASD/Space/Shift: fly \u{b7} right-drag: look \u{b7} mid-drag: pan \u{b7} drag: box select \u{b7} wheel: zoom \u{b7} F: focus"
                } else {
                    "WASD/Space/Shift: fly \u{b7} right-drag: look \u{b7} mid-drag: pan \u{b7} drag: orbit \u{b7} wheel: zoom \u{b7} F: focus"
                }
                .into(),
                egui::FontId::proportional(11.0),
                theme::TEXT_FAINT,
            );
            let at = rect.right_bottom() + egui::vec2(-10.0, -8.0) - keys.size();
            if at.x > left.right() + 16.0 {
                painter.galley(at, keys, theme::TEXT_FAINT);
            }
        }
        draw_orient_gizmo(&painter, &camera, rect, hover, app.panels.editor.orient_drag);
        let hot_walk = live_scene
            .objects
            .get(selected.unwrap_or(usize::MAX))
            .filter(|o| !o.deleted)
            .and_then(|o| hover.and_then(|p| walk_point_hit(o, &camera, rect, p)));
        let hot_orient = hover.and_then(|p| orient_gizmo_hit(&camera, rect, p)).is_some();
        let hot_coll_vert = hover.and_then(|p| collision_edit::vertex_hit(&app.panels.editor, &camera, rect, p)).is_some();
        let hot_light = hover.is_some_and(|p| light_edit::handle_hit(&app.panels.editor, &camera, rect, p));
        if app.panels.editor.gizmo.is_some() || app.panels.editor.walk_drag.is_some() || app.panels.editor.collision_gizmo.is_some() || app.panels.editor.orient_drag || app.panels.editor.lights.drag.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if hot.is_some() || hot_walk.is_some() || hot_coll_gizmo.is_some() || hot_orient || hot_coll_vert || hot_light {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
    }
    if app.panels.editor.loading || app.panels.editor.gizmo.is_some() || app.panels.editor.walk_drag.is_some() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
    }
}

/// A spawn point's walk path: a line through its points (closed for loops of 3+), numbered when selected, and a dashed
/// tie from the spawn marker (through its fixed spawn position) to the first point, so each path shows whose it is.
/// Same colour as the spawn markers; dim unless the spawn is selected, dimmer still while another object is selected.
#[allow(clippy::too_many_arguments)]
fn draw_walk_path(
    painter: &egui::Painter,
    mvp: Mat4,
    rect: egui::Rect,
    obj: &SceneObject,
    walk: &[[f32; 3]],
    base: egui::Color32,
    is_sel: bool,
    other_sel: bool,
    hot_wp: Option<Option<usize>>,
) {
    let col = if is_sel { base } else { base.gamma_multiply(if other_sel { 0.25 } else { 0.55 }) };
    let lift = |p: [f32; 3]| Vec3::new(p[0], p[1] + 0.1, p[2]);
    let pts: Vec<Option<egui::Pos2>> = walk.iter().map(|p| project(mvp, lift(*p), rect)).collect();
    let stroke = egui::Stroke::new(if is_sel { 2.5 } else { 1.4 }, col);
    let n = pts.len();
    let segs = if n > 2 { n } else { n.saturating_sub(1) };
    for k in 0..segs {
        if let (Some(a), Some(b)) = (pts[k], pts[(k + 1) % n]) {
            painter.line_segment([a, b], stroke);
            if is_sel && a.distance(b) > 14.0 {
                // walking direction
                let m = a + (b - a) * 0.5;
                let dir = (b - a).normalized();
                let side = egui::vec2(-dir.y, dir.x);
                painter.add(egui::Shape::convex_polygon(vec![m + dir * 5.0, m - dir * 3.0 + side * 3.5, m - dir * 3.0 - side * 3.5], col, egui::Stroke::NONE));
            }
        }
    }
    for (k, p) in pts.iter().enumerate() {
        let Some(p) = *p else { continue };
        let is_hot = hot_wp == Some(Some(k));
        let r = if is_hot { 6.5 } else if is_sel { 4.8 } else { 2.3 };
        painter.circle_filled(p, r, if is_hot { theme::ACCENT } else { col });
        if is_sel {
            painter.circle_stroke(p, r + 1.5, egui::Stroke::new(if is_hot { 2.0 } else { 1.0 }, if is_hot { egui::Color32::WHITE } else { theme::ACCENT.gamma_multiply(0.6) }));
            painter.text(p + egui::vec2(7.0, 6.0), egui::Align2::LEFT_TOP, format!("{}", k + 1), egui::FontId::proportional(11.0), theme::TEXT);
        }
    }
    // tie: marker -> fixed spawn position (a ring) -> first path point
    let mut chain = vec![lift(obj.position)];
    if let Some(at) = spawn_at(obj) {
        if (at[0] - obj.position[0]).hypot(at[2] - obj.position[2]) > 0.05 {
            chain.push(lift(at));
        }
        if let Some(q) = project(mvp, lift(at), rect) {
            let is_hot = hot_wp == Some(None);
            painter.circle_stroke(q, if is_hot { 8.0 } else if is_sel { 6.0 } else { 4.0 }, egui::Stroke::new(if is_hot { 2.0 } else { 1.0 }, if is_hot { theme::ACCENT } else { col }));
        }
    }
    chain.push(lift(walk[0]));
    let thin = egui::Stroke::new(1.0, col);
    for w in chain.windows(2) {
        if let (Some(a), Some(b)) = (project(mvp, w[0], rect), project(mvp, w[1], rect))
            && a.distance(b) > 2.0 {
                painter.extend(egui::Shape::dashed_line(&[a, b], thin, 4.0, 3.0));
            }
    }
}

fn draw_bounds_box(
    painter: &egui::Painter,
    mvp: Mat4,
    obj: &SceneObject,
    rect: egui::Rect,
    color: egui::Color32,
) {
    let c = Vec3::new(obj.position[0], obj.position[1], obj.position[2]);
    let h = Vec3::new(
        (obj.scale[0].abs() * 0.5).max(0.01),
        (obj.scale[1].abs() * 0.5).max(0.01),
        (obj.scale[2].abs() * 0.5).max(0.01),
    );
    let corners = [
        Vec3::new(c.x - h.x, c.y - h.y, c.z - h.z),
        Vec3::new(c.x + h.x, c.y - h.y, c.z - h.z),
        Vec3::new(c.x + h.x, c.y + h.y, c.z - h.z),
        Vec3::new(c.x - h.x, c.y + h.y, c.z - h.z),
        Vec3::new(c.x - h.x, c.y - h.y, c.z + h.z),
        Vec3::new(c.x + h.x, c.y - h.y, c.z + h.z),
        Vec3::new(c.x + h.x, c.y + h.y, c.z + h.z),
        Vec3::new(c.x - h.x, c.y + h.y, c.z + h.z),
    ];
    let projected: Vec<Option<egui::Pos2>> = corners.iter().map(|p| project(mvp, *p, rect)).collect();
    let edges = [(0, 1), (1, 2), (2, 3), (3, 0), (4, 5), (5, 6), (6, 7), (7, 4), (0, 4), (1, 5), (2, 6), (3, 7)];
    let stroke = egui::Stroke::new(1.0, color.gamma_multiply(0.55));
    for (a, b) in edges {
        if let (Some(a), Some(b)) = (projected[a], projected[b]) {
            painter.line_segment([a, b], stroke);
        }
    }
}

fn project(mvp: Mat4, p: Vec3, rect: egui::Rect) -> Option<egui::Pos2> {
    let m = mvp.0;
    let x = m[0] * p.x + m[4] * p.y + m[8] * p.z + m[12];
    let y = m[1] * p.x + m[5] * p.y + m[9] * p.z + m[13];
    let z = m[2] * p.x + m[6] * p.y + m[10] * p.z + m[14];
    let w = m[3] * p.x + m[7] * p.y + m[11] * p.z + m[15];
    if w.abs() < 1e-6 || z / w < -1.0 || z / w > 1.0 {
        return None;
    }
    let nx = x / w;
    let ny = y / w;
    if !nx.is_finite() || !ny.is_finite() {
        return None;
    }
    Some(egui::pos2(
        rect.left() + (nx * 0.5 + 0.5) * rect.width(),
        rect.top() + (1.0 - (ny * 0.5 + 0.5)) * rect.height(),
    ))
}

#[cfg(test)]
mod record_tests {
    use super::*;

    fn object(id: &str, offset: &str) -> SceneObject {
        SceneObject {
            id: id.into(),
            kind: "transform".into(),
            position: [1.0, 2.0, 3.0],
            scale: [1.0, 1.0, 1.0],
            rotation: [0.0; 3],
            record_offset: offset.into(),
            label: String::new(),
            field_offsets: Default::default(),
            shape: 120,
            deleted: false,
            new_from: None,
            props: Vec::new(),
            work: None,
            party_member: None,
            camp_prop: None,
            companion: None,
            npc_path: None,
            path_anchor: None,
        }
    }

    fn fprop(name: &str, off: &str, v: f32, editable: bool) -> Prop {
        Prop { name: name.into(), offset: off.into(), ty: "f32".into(), value: v.to_bits() as i64, editable, hint: String::new() }
    }

    #[test]
    fn walk_path_moves_with_its_spawn_point_and_saves_shifted() {
        let mut spawn = object("s", "0x100");
        spawn.kind = "monster_spawn".into();
        spawn.props = vec![
            fprop("walk 1 x", "0x200", 0.0, true),
            fprop("walk 1 y", "0x204", 2.0, true),
            fprop("walk 1 z", "0x208", -5.0, true),
            fprop("walk 2 x", "0x20C", 0.0, true),
            fprop("walk 2 y", "0x210", 2.0, true),
            fprop("walk 2 z", "0x214", 5.0, true),
            fprop("spawn at x", "0x218", 1.0, true),
            fprop("spawn at y", "0x21C", 2.0, true),
            fprop("spawn at z", "0x220", 3.0, true),
            fprop("anchor x", "", 1.0, false),
            fprop("anchor y", "", 2.0, false),
            fprop("anchor z", "", 3.0, false),
        ];
        let original = vec![spawn.clone()];
        let mut objects = original.clone();
        assert!(!sync_walk_anchors(&mut objects));
        objects[0].position[0] += 4.0;
        assert!(sync_walk_anchors(&mut objects));
        assert!(!sync_walk_anchors(&mut objects), "applied once");
        assert_eq!(walk_points(&objects[0]), vec![[4.0, 2.0, -5.0], [4.0, 2.0, 5.0]]);
        assert_eq!(spawn_at(&objects[0]), Some([5.0, 2.0, 3.0]));
        let edits = prop_edits_between(&objects, &original);
        // three x values change; anchors are never written
        assert_eq!(edits.len(), 3);
        assert!(edits.iter().all(|(off, _, _)| !off.is_empty()));
    }

    #[test]
    fn duplicates_and_deletes_become_ops_and_moves_stay_float_edits() {
        let original = vec![object("a", "0x928"), object("b", "0x9A0")];
        let mut objects = original.clone();
        objects[0].field_offsets.position = ["0x928".into(), "0x92C".into(), "0x930".into()];
        objects[0].position[0] = 9.0; // moved
        let mut copy = objects[0].clone();
        copy.id = "new_1".into();
        copy.new_from = Some("0x928".into());
        objects.push(copy);
        objects[1].deleted = true;
        let ops = ops_between(&objects, &original);
        assert_eq!(ops.len(), 2);
        assert_eq!(ops[0]["op"], "duplicate");
        assert_eq!(ops[0]["offset"], "0x928");
        assert_eq!(ops[0]["set"]["position"][0], 9.0);
        assert_eq!(ops[1]["op"], "delete");
        assert_eq!(ops[1]["offset"], "0x9A0");
        // only the retail record that is still there and moved yields float edits
        let edits = edits_between(&objects, &original);
        assert_eq!(edits, vec![("0x928".to_string(), 9.0)]);
        // all three differences show up as changed nodes
        assert_eq!(changed_between(&objects, &original), vec![0, 1, 2]);
    }

    #[test]
    fn npc_walk_paths_move_with_the_character_and_become_ops() {
        use dqxi_formats::npc_path::{Dim, NpcPath, PathPoint};
        let mut a = object("a", "0x928");
        a.kind = "actor".into();
        a.shape = 100;
        a.npc_path = Some(NpcPath { points: vec![PathPoint::new(Dim::D3, [0.0; 3]), PathPoint::new(Dim::D3, [2.0, 0.0, 0.0])], header_tail: vec![] });
        a.path_anchor = Some(a.position);
        let original = vec![a.clone()];
        let mut objects = original.clone();
        assert!(ops_between(&objects, &original).is_empty(), "an untouched path writes nothing");
        // moving the character moves its path
        objects[0].position[2] += 3.0;
        assert!(sync_npc_paths(&mut objects));
        assert_eq!(objects[0].npc_path.as_ref().unwrap().points[1].pos, [2.0, 0.0, 3.0]);
        assert!(!sync_npc_paths(&mut objects), "applied once");
        let ops = ops_between(&objects, &original);
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0]["op"], "npc_path");
        assert_eq!(ops[0]["offset"], "0x928");
        assert_eq!(ops[0]["path"]["points"][1]["pos"][2], 3.0);
        // removing it writes a null path
        objects[0].npc_path = None;
        assert!(ops_between(&objects, &original)[0]["path"].is_null());
        assert_eq!(changed_between(&objects, &original), vec![0]);
    }

    #[test]
    fn edited_properties_become_typed_edits_and_duplicates_carry_them() {
        let prop = |value| Prop {
            name: "entity id".into(),
            offset: "0xF5C".into(),
            ty: "u16".into(),
            value,
            editable: true,
            hint: String::new(),
        };
        let mut a = object("a", "0xF00");
        a.kind = "actor".into();
        a.shape = 100;
        a.props = vec![prop(58)];
        let original = vec![a.clone()];
        let mut objects = original.clone();
        objects[0].props[0].value = 108; // swap the NPC for a spider
        assert_eq!(prop_edits_between(&objects, &original), vec![("0xF5C".to_string(), "u16".to_string(), 108)]);
        assert_eq!(changed_between(&objects, &original), vec![0]);
        let mut copy = objects[0].clone();
        copy.id = "new_1".into();
        copy.new_from = Some("0xF00".into());
        objects.push(copy);
        let ops = ops_between(&objects, &original);
        assert_eq!(ops[0]["set"]["props"]["entity id"], 108);
        assert_eq!(ops[0]["shape"], 100);
    }

    #[test]
    fn clean_entity_name_and_cjk_check_work() {
        assert_eq!(clean_entity_name("\u{e008}Slime"), "Slime");
        assert_eq!(clean_entity_name("\u{e008}Malicious \nplatypunk"), "Malicious platypunk");
        assert!(!has_cjk("\u{00dc}berkilling machine"));
        assert!(!has_cjk("J\u{00f6}rmun"));
        assert!(has_cjk("スライム"));
    }

    fn spawn_with_key(id: &str, key: u32) -> SceneObject {
        let mut s = object(id, "0x100");
        s.kind = "monster_spawn".into();
        s.shape = 136;
        s.props.push(Prop {
            name: "key".into(),
            offset: "0x184".into(),
            ty: "u32".into(),
            value: key as i64,
            editable: false,
            hint: String::new(),
        });
        s
    }

    #[test]
    fn spawn_keys_stay_unique_on_add_and_duplicate_preserving_high_u16() {
        let mut panel = EditorPanel::default();
        let first = spawn_with_key("s0", 0x0500_A12B);
        panel.scene = Some(Arc::new(Scene {
            id: "test".into(),
            source: String::new(),
            background_bch: None,
            objects: vec![first.clone()],
        }));
        let donor = Donor {
            title: "Monster spawn point".into(),
            level: "d002_003a".into(),
            object: spawn_with_key("d", 0x0300_A12B),
        };
        panel.add_from_donor(&donor).unwrap();
        panel.selected_object = Some(1);
        panel.duplicate_selected().unwrap();

        let objs = &panel.scene.as_ref().unwrap().objects;
        let keys: Vec<u32> = objs
            .iter()
            .map(|o| o.props.iter().find(|p| p.name == "key").unwrap().value as u32)
            .collect();
        assert_eq!(keys[0], 0x0500_A12B);
        assert_eq!(keys[1] >> 16, 0x0300);
        assert_eq!(keys[2] >> 16, 0x0300);
        let lows: std::collections::HashSet<u16> = keys.iter().map(|k| (*k & 0xFFFF) as u16).collect();
        assert_eq!(lows.len(), 3);
    }
}

/// Searchable "Swap character" picker (3D and 2D inspectors).
/// Sets `cur` to a row of the level region's character table; true when it changed.
pub(crate) fn character_picker(root: &Path, ui: &mut egui::Ui, cur: &mut i64, salt: &str) -> bool {
    let mut changed = false;
    let filter_id = ui.make_persistent_id("entity_pick_filter");
    let open_id = ui.make_persistent_id("entity_pick_open");
    let mut filter: String = ui.data_mut(|d| d.get_temp(filter_id).unwrap_or_default());
    let was_open: bool = ui.data_mut(|d| d.get_temp(open_id).unwrap_or(false));
    let mut is_open = false;
    egui::ComboBox::from_id_salt(("entity_picker", salt))
        .selected_text("Swap character\u{2026}")
        .width(220.0)
        .height(340.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            is_open = true;
            ui.label(theme::faint_label("Pick another NPC from this region's character table:"));
            let search_resp = ui.add(
                egui::TextEdit::singleline(&mut filter)
                    .hint_text("Search name or model ID\u{2026}")
                    .desired_width(ui.available_width()),
            );
            if !was_open {
                search_resp.request_focus();
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                ui.close();
            }
            let needle = filter.to_lowercase();
            let region = CUR_REGION.load(std::sync::atomic::Ordering::Relaxed);
            let list = NPC_TABLES.get().and_then(|t| t.get(&region)).map(|v| v.as_slice()).unwrap_or(&[]);
            // rows no level places (tools/npc_usage.py): free to become a new character
            let usage = level_tools::npc_usage(root, region);
            let unused_id = ui.make_persistent_id("entity_pick_unused");
            let mut unused_only: bool = ui.data_mut(|d| d.get_temp(unused_id).unwrap_or(false));
            ui.checkbox(&mut unused_only, "Unused slots only")
                .on_hover_text("Show character slots not placed in any level — safe to assign a custom imported model or new dialogue without affecting other NPCs.");
            ui.data_mut(|d| d.insert_temp(unused_id, unused_only));
            let hits: Vec<usize> = list
                .iter()
                .enumerate()
                .filter(|(i, e)| {
                    !e.model.is_empty()
                        && (!unused_only || usage.get(i).is_none_or(|v| v.is_empty()))
                        && (needle.is_empty()
                            || e.name.to_lowercase().contains(&needle)
                            || e.model.to_lowercase().contains(&needle)
                            || e.jp.contains(&needle))
                })
                .map(|(i, _)| i)
                .collect();
            egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show_rows(ui, 18.0, hits.len(), |ui, range| {
                for r in range {
                    let id = hits[r];
                    let e = &list[id];
                    let placed = usage.get(&id).map(|v| v.len()).unwrap_or(0);
                    let display = if !e.name.is_empty() && !e.name.eq_ignore_ascii_case(&e.model) {
                        format!("{}  ({})", e.name, e.model)
                    } else if !e.jp.is_empty() {
                        format!("{}  \u{b7}  {}", e.model, e.jp)
                    } else {
                        e.model.clone()
                    };
                    let where_txt = match placed {
                        0 => "unused".to_string(),
                        1 => "1 level".to_string(),
                        n => format!("{n} levels"),
                    };
                    let label = format!("{display}  \u{b7}  {where_txt}");
                    let hover = match usage.get(&id) {
                        Some(v) if !v.is_empty() => format!("Region NPC slot #{id} ({})\nPlaced in: {}", e.model, v.join(", ")),
                        _ => format!("Region NPC slot #{id} ({})\nNot placed in any level.", e.model),
                    };
                    let is_cur = *cur == id as i64;
                    if ui.selectable_label(is_cur, label).on_hover_text(hover).clicked() {
                        *cur = id as i64;
                        changed = true;
                        ui.close();
                    }
                }
            });
        })
        .response
        .on_hover_text("Change which NPC from this region's character table this actor uses (changes its model and linked dialogue)");
    if was_open && !is_open {
        filter.clear();
    }
    ui.data_mut(|d| {
        d.insert_temp(filter_id, filter);
        d.insert_temp(open_id, is_open);
    });
    changed
}

/// Searchable "Change destination" level picker (3D and 2D exits). Sets `cur` to a map id; true when it changed.
pub(crate) fn destination_picker(ui: &mut egui::Ui, cur: &mut i64, salt: &str) -> bool {
    let mut changed = false;
    let filter_id = ui.make_persistent_id("dest_pick_filter");
    let open_id = ui.make_persistent_id("dest_pick_open");
    let mut filter: String = ui.data_mut(|d| d.get_temp(filter_id).unwrap_or_default());
    let was_open: bool = ui.data_mut(|d| d.get_temp(open_id).unwrap_or(false));
    let mut is_open = false;
    egui::ComboBox::from_id_salt(("dest_picker", salt))
        .selected_text("Change destination\u{2026}")
        .width(220.0)
        .height(340.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            is_open = true;
            let search_resp = ui.add(
                egui::TextEdit::singleline(&mut filter)
                    .hint_text("level name\u{2026}")
                    .desired_width(ui.available_width()),
            );
            if !was_open {
                search_resp.request_focus();
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                ui.close();
            }
            let needle = filter.to_lowercase();
            let list = all_maps();
            let retail = MAPS.get().map(|m| m.len()).unwrap_or(0);
            // new levels first (they are what an exit is usually pointed at), then the game's
            let mut hits: Vec<usize> = (retail..list.len()).chain(0..retail.min(list.len())).collect();
            hits.retain(|&i| {
                let n = &list[i];
                !n.is_empty()
                    && (needle.is_empty()
                        || n.to_lowercase().contains(&needle)
                        || crate::ui::panels::level_kind::readable_level(n, false).to_lowercase().contains(&needle))
            });
            egui::ScrollArea::vertical().max_height(280.0).auto_shrink([false, true]).show_rows(ui, 18.0, hits.len(), |ui, range| {
                for r in range {
                    let id = hits[r];
                    let text = if id >= retail {
                        egui::RichText::new(format!("{}  \u{b7}  new", crate::ui::panels::level_kind::readable_level(&list[id], false))).color(theme::ACCENT)
                    } else {
                        egui::RichText::new(crate::ui::panels::level_kind::readable_level(&list[id], false))
                    };
                    if ui.selectable_label(false, text).on_hover_text(format!("{}  (map id {id})", list[id])).clicked() {
                        *cur = id as i64;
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

/// A 2D exit as a SceneObject with the props the event editor reads ("destination map", "locator").
fn exit_object_2d(o: &crate::ui::panels::editor2d::Obj2D) -> SceneObject {
    let prop = |name: &str, value: i64| Prop { name: name.into(), offset: String::new(), ty: "u16".into(), value, editable: false, hint: String::new() };
    SceneObject {
        id: format!("2d_exit_{}", o.record_offset),
        kind: "exit".into(),
        position: [0.0; 3],
        scale: [1.0; 3],
        rotation: [0.0; 3],
        record_offset: o.record_offset.clone(),
        label: String::new(),
        field_offsets: FieldOffsets::default(),
        shape: 0,
        deleted: false,
        new_from: None,
        props: vec![prop("destination map", o.destination_map.unwrap_or(0)), prop("locator", o.locator.unwrap_or(0))],
        work: None,
        party_member: None,
        camp_prop: None,
        companion: None,
        npc_path: None,
        path_anchor: None,
    }
}

/// The 3D scene of the level plus the 2D-only characters and exits, so the event editor's pickers name them too.
fn scene_with_2d(scene: &Scene, view: &crate::ui::panels::editor2d::View2D) -> Scene {
    let mut s = scene.clone();
    let Some(doc) = view.doc.as_ref().filter(|d| d.level == scene.id) else { return s };
    let have_actor = |s: &Scene, id: i64| s.objects.iter().any(|x| x.kind == "actor" && x.props.iter().any(|p| p.name == "entity id" && p.value == id));
    let have_exit = |s: &Scene, m: i64, l: i64| {
        s.objects.iter().any(|x| {
            x.kind == "exit"
                && x.props.iter().any(|p| p.name == "destination map" && p.value == m)
                && x.props.iter().any(|p| p.name == "locator" && p.value == l)
        })
    };
    for o in doc.objects.iter().filter(|o| !o.deleted) {
        match o.kind.as_str() {
            "actor" if o.party_member.is_none() => {
                let Some(id) = o.entity_id else { continue };
                if have_actor(&s, id) {
                    continue;
                }
                let prop = |name: &str, value: i64| Prop { name: name.into(), offset: String::new(), ty: "u16".into(), value, editable: false, hint: String::new() };
                let mut x = exit_object_2d(o);
                x.id = format!("2d_actor_{}", o.record_offset);
                x.kind = "actor".into();
                x.props = vec![prop("entity class", 0x200), prop("entity id", id)];
                s.objects.push(x);
            }
            "exit" => {
                let (m, l) = (o.destination_map.unwrap_or(0), o.locator.unwrap_or(0));
                if !have_exit(&s, m, l) {
                    s.objects.push(exit_object_2d(o));
                }
            }
            _ => {}
        }
    }
    s
}

/// Shared "Sign text" Inspector section for both 3D and 2D signboards: edits the Text ID (0..255),
/// previews the region's `book_ie` talk entry in the 3D or 2D dialogue box, and allows inline text editing.
/// Returns `true` when `sign_id` was modified.
pub(crate) fn sign_text_section(
    app: &mut ViewerApp,
    ui: &mut egui::Ui,
    level_id: &str,
    obj_id: &str,
    region: i32,
    sign_id: &mut i64,
    mode2d: bool,
) -> bool {
    let mut changed = false;
    let mut jump_to: Option<(String, Option<u64>)> = None;
    crate::ui::widgets::section_card(ui, "insp_Sign text", "Sign text", true, |ui| {
        let mut v = (*sign_id).clamp(0, 255);
        ui.horizontal(|ui| {
            ui.label(theme::dim_label("Text ID"));
            if ui.add(egui::DragValue::new(&mut v).range(0..=255)).changed() {
                *sign_id = v;
                changed = true;
            }
            if ui.add_enabled(v != 255, egui::Button::new("Empty (255)").small()).clicked() {
                *sign_id = 255;
                v = 255;
                changed = true;
            }
        });
        let book_bank = if region >= 0 {
            let region_key = (region + 1).to_string();
            NPC_TALKS
                .get()
                .and_then(|t| t["regions"][&region_key]["bank"].as_str())
                .and_then(|b| b.strip_suffix("npc_ie").map(|dir| format!("{dir}book_ie")))
                .unwrap_or_else(|| format!("param/region/r{:03}/book_ie", region + 1))
        } else {
            String::new()
        };
        if v == 255 {
            ui.label(theme::faint_label("255 = default empty sign message."));
        } else if !book_bank.is_empty() {
            crate::ui::panels::dialogues::DialoguesPanel::prepare(app, ui.ctx());
            if !app.panels.dialogues.ready() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(theme::faint_label("loading text banks\u{2026}"));
                });
            } else {
                match app.panels.dialogues.open_bank_key(&book_bank) {
                    Ok(true) => {
                        let lines = app.panels.dialogues.talk_entries(v as usize);
                        let dirty = app.panels.dialogues.dirty_count();
                        ui.horizontal(|ui| {
                            ui.label(theme::faint_label(format!("talk[{v}] \u{b7} {book_bank}")));
                            if dirty > 0 && crate::ui::widgets::btn_small(ui, &format!("Save {dirty} edit(s) to mod")).clicked() {
                                let mut panel = std::mem::take(&mut app.panels.dialogues);
                                panel.save_now(app);
                                app.panels.dialogues = panel;
                            }
                        });
                        if lines.is_empty() {
                            ui.label(theme::faint_label(format!("No talk[{v}] entries in {book_bank}.")));
                            if crate::ui::widgets::btn_small(ui, "Open bank in Game text").clicked() {
                                jump_to = Some((book_bank.clone(), None));
                            }
                        } else {
                            let multi_variant = lines.iter().map(|l| l.2).collect::<std::collections::BTreeSet<_>>().len() > 1;
                            let mut last_variant: Option<usize> = None;
                            for (entry_idx, offset, variant, line_no, speaker) in lines {
                                if multi_variant && last_variant != Some(variant) {
                                    ui.label(egui::RichText::new(format!("Story variant {variant}")).color(theme::ACCENT).size(11.5));
                                    last_variant = Some(variant);
                                }
                                let Some(mut text) = app.panels.dialogues.line_text(entry_idx) else { continue };
                                let page_id = ui.make_persistent_id(("signline_page", mode2d, level_id, obj_id, entry_idx));
                                let mut page: usize = ui.data(|d| d.get_temp(page_id).unwrap_or(0));
                                egui::Frame::new()
                                    .fill(theme::BG_INPUT)
                                    .corner_radius(4.0)
                                    .inner_margin(egui::Margin::symmetric(8, 6))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            if !speaker.is_empty() {
                                                ui.label(egui::RichText::new(readable(&speaker)).color(theme::ACCENT).strong().size(12.0));
                                            } else {
                                                ui.label(theme::faint_label(format!("Line {}", line_no + 1)));
                                            }
                                            let original = app.panels.dialogues.original_text(entry_idx);
                                            let modified = original.as_deref().is_some_and(|o| o != text);
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                if crate::ui::widgets::btn_small(ui, "Edit in Game text").on_hover_text("Jump directly to this entry in the Dialogues tab").clicked() {
                                                    jump_to = Some((book_bank.clone(), Some(offset)));
                                                }
                                                if modified {
                                                    if crate::ui::widgets::btn_danger_small(ui, "Revert").on_hover_text("Back to the text of the game file").clicked()
                                                        && let Some(o) = original.clone()
                                                    {
                                                        app.panels.dialogues.set_line_text(entry_idx, o.clone());
                                                        text = o;
                                                    }
                                                    ui.label(egui::RichText::new("\u{25cf}").color(theme::ACCENT).size(10.0));
                                                }
                                            });
                                        });
                                        let width = ui.available_width();
                                        let shown = crate::ui::talk_preview::show(app, ui, mode2d, &speaker, &text, page, width, false);
                                        page_nav(ui, &mut page, shown.pages);
                                        for note in &shown.notes {
                                            ui.label(egui::RichText::new(note).color(theme::WARN).size(11.0));
                                        }
                                        let before = text.clone();
                                        ui.add(
                                            egui::TextEdit::multiline(&mut text)
                                                .id_salt(("signline_edit", mode2d, level_id, obj_id, entry_idx))
                                                .desired_rows(2)
                                                .desired_width(f32::INFINITY)
                                                .font(egui::TextStyle::Monospace),
                                        )
                                        .on_hover_text("The raw text with its tags: a new line is a line break ({CR} before it waits for a button), {PAGE} starts a new box, {PLAYER}");
                                        if text != before {
                                            app.panels.dialogues.set_line_text(entry_idx, text);
                                        }
                                    });
                                ui.data_mut(|d| d.insert_temp(page_id, page));
                                ui.add_space(4.0);
                            }
                        }
                    }
                    Ok(false) => {
                        ui.label(theme::faint_label(format!("Text bank {book_bank} not found.")));
                    }
                    Err(other) => {
                        ui.label(egui::RichText::new(format!("{other} has unsaved dialogue edits. Save them first to view {book_bank}.")).color(theme::WARN));
                        if crate::ui::widgets::btn(ui, "Save those edits to the mod").clicked() {
                            let mut panel = std::mem::take(&mut app.panels.dialogues);
                            panel.save_now(app);
                            app.panels.dialogues = panel;
                        }
                    }
                }
            }
        } else {
            ui.label(theme::faint_label("Sign dialogue comes from the region's book_ie text bank."));
        }
    });
    if let Some((bank, offset)) = jump_to {
        let ok = match offset {
            Some(off) => app.panels.dialogues.focus_entry(&bank, off),
            None => app.panels.dialogues.open_bank_key(&bank),
        };
        if let Ok(true) = ok {
            app.section = crate::app::Section::Dialogues;
        }
    }
    changed
}

#[cfg(test)]
#[path = "editor_save_tests.rs"]
mod save_tests;
#[cfg(test)]
#[path = "mod_save_tests.rs"]
mod mod_save_tests;
#[cfg(test)]
#[path = "undo_tests.rs"]
mod undo_tests;
#[cfg(test)]
#[path = "changes_tests.rs"]
mod changes_tests;
#[cfg(test)]
#[path = "projects_tests.rs"]
mod projects_tests;
#[cfg(test)]
#[path = "start_here_tests.rs"]
mod start_here_tests;
#[cfg(test)]
#[path = "update_tests.rs"]
mod update_tests;
#[cfg(test)]
#[path = "recovery_tests.rs"]
mod recovery_tests;

#[cfg(test)]
#[path = "shopkeeper_tests.rs"]
mod shopkeeper_tests;
#[cfg(test)]
#[path = "shops_tests.rs"]
mod shops_tests;
#[cfg(test)]
#[path = "skills_tests.rs"]
mod skills_tests;
