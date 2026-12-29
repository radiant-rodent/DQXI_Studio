//! Level category ("Town", "Dungeon", "Field", "Camp" ...) read from the game's own tables.
//!
//! * `syscmn/level_map.bxon`: 28-byte rows (name pointer at +0); the byte at **+6** is the map type.
//! * `gamecmn/level_mapType.bxon` (`MapTypeCommonParam`): one 38-byte row per map type. Its byte **+23** is set
//!   exactly on the dungeon, field and world-map types and clear on towns, interiors, camps and event maps, so it is
//!   read as "monsters can appear here". That flag is a data inference (it fits every level group), not an
//!   emulator-proven field.
//!
//! The type names are ours: the game stores only numbers. They were chosen from what the levels of each type are
//! (type 0 = every town's outdoor map, 3 = d### dungeons, 6 = f### field areas, 8 = the f###_3xx camps, ...).

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use eframe::egui::Color32;

#[derive(Clone, Copy, Debug)]
pub struct LevelKind {
    /// map type number (row of level_mapType)
    pub map_type: u8,
    pub name: &'static str,
    pub color: Color32,
    /// the map type allows monsters (random / roaming encounters); towns, interiors and camps are safe zones
    pub monsters: bool,
    /// `level_mapType` byte `+16`: true on outdoor map types that apply the 24-hour time-of-day light cycle
    pub uses_24h: bool,
}

/// Matching counterpart map type when toggling a level between 24-hour lighting and fixed BCH lighting,
/// preserving safe-zone vs. monster-encounter behavior.
pub fn toggle_24h_map_type(t: u8) -> u8 {
    match t {
        0 => 1,      // Town (24h) -> Interior (fixed)
        1 | 2 => 0,  // Interior (fixed) -> Town (24h)
        3 | 4 => 5,  // Dungeon (fixed) -> Dungeon open air (24h)
        5 => 3,      // Dungeon open air (24h) -> Dungeon (fixed)
        6 => 7,      // Field (24h) -> Field fixed
        7 => 6,      // Field fixed -> Field (24h)
        8 => 1,      // Camp (24h) -> Interior (fixed)
        9 | 10 => 0, // Event (fixed) -> Town (24h)
        11 => 7,     // World (24h) -> Field fixed
        _ => 0,
    }
}

static KINDS: crate::data::reload_cell::ReloadCell<HashMap<String, LevelKind>> = crate::data::reload_cell::ReloadCell::new();

pub fn type_name(t: u8) -> (&'static str, Color32) {
    match t {
        0 => ("Town", Color32::from_rgb(232, 184, 75)),
        1 | 2 => ("Interior", Color32::from_rgb(196, 160, 120)),
        3 | 4 => ("Dungeon", Color32::from_rgb(228, 104, 96)),
        5 => ("Dungeon (open air)", Color32::from_rgb(228, 128, 96)),
        6 | 7 => ("Field", Color32::from_rgb(94, 201, 138)),
        8 => ("Camp", Color32::from_rgb(108, 178, 245)),
        9 | 10 => ("Event map", Color32::from_rgb(170, 150, 230)),
        11 => ("World map", Color32::from_rgb(80, 200, 220)),
        _ => ("Special", Color32::from_rgb(150, 150, 160)),
    }
}

fn u32_at(raw: &[u8], at: usize) -> Option<u32> {
    raw.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn load(root: &Path) -> HashMap<String, LevelKind> {
    let mut out = HashMap::new();
    let packs = root.join("game_data").join("packs");
    let Ok(lm) = std::fs::read(packs.join("syscmn").join("level_map.bxon")) else { return out };
    let mt = std::fs::read(packs.join("gamecmn").join("level_mapType.bxon")).unwrap_or_default();
    const BASE: usize = 0x2C;
    let type_rows = mt.len().saturating_sub(BASE) / 38;
    let monsters = |t: u8| -> bool {
        let t = t as usize;
        t < type_rows && mt.get(BASE + t * 38 + 23).copied().unwrap_or(0) != 0
    };
    let uses_24h = |t: u8| -> bool {
        let idx = t as usize;
        if idx < type_rows {
            mt.get(BASE + idx * 38 + 16).copied().unwrap_or(0) != 0
        } else {
            matches!(t, 0 | 5 | 6 | 8 | 11)
        }
    };
    // 1,454 real rows; what follows is the string pool (docs/reference/LEVEL_FORMAT.md)
    for i in 0..1454usize {
        let b = BASE + i * 28;
        let Some(rel) = u32_at(&lm, b) else { break };
        let at = (b as u32).wrapping_add(rel) as usize;
        let Some(bytes) = lm.get(at..(at + 24).min(lm.len())) else { continue };
        let end = bytes.iter().position(|&c| c == 0).unwrap_or(bytes.len());
        let Ok(name) = std::str::from_utf8(&bytes[..end]) else { continue };
        if name.is_empty() || !name.is_ascii() {
            continue;
        }
        let t = lm[b + 6];
        let (n, color) = type_name(t);
        out.insert(
            name.to_string(),
            LevelKind {
                map_type: t,
                name: n,
                color,
                monsters: t != 255 && monsters(t),
                uses_24h: t != 255 && uses_24h(t),
            },
        );
    }
    out
}

pub fn ensure_loaded(root: &Path) {
    KINDS.get_or_init(|| load(root));
    ROWS.get_or_init(|| load_rows(root));
    if OVERRIDES.get().is_none() {
        reload_overrides(root);
    }
}

/// Level slots whose `level_map` row the mod changed (Clone level into slot copies the source's row): map type and region
/// by level name, from `editor_projects/level_map_overrides.json` (written by tools/new_map.py).
static OVERRIDES: OnceLock<std::sync::RwLock<HashMap<String, (u8, i32)>>> = OnceLock::new();

/// Re-reads the overrides file (call after a clone so the slot shows its new type and characters at once).
pub fn reload_overrides(root: &Path) {
    let map: HashMap<String, (u8, i32)> = std::fs::read_to_string(root.join("editor_projects").join("level_map_overrides.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .map(|o| {
            o.into_iter()
                .filter_map(|(k, v)| Some((k, (v["map_type"].as_u64()? as u8, v["region"].as_i64()? as i32))))
                .collect()
        })
        .unwrap_or_default();
    let lock = OVERRIDES.get_or_init(|| std::sync::RwLock::new(HashMap::new()));
    if let Ok(mut w) = lock.write() {
        *w = map;
    }
}

fn override_of(map: &str) -> Option<(u8, i32)> {
    OVERRIDES.get()?.read().ok()?.get(map).copied()
}

/// The region the mod gives a level slot (low byte of its level_map word at +4), if the mod changed it.
pub fn region_override(map: &str) -> Option<i32> {
    override_of(map).map(|o| o.1)
}

pub fn level_kind(map: &str) -> Option<LevelKind> {
    if let Some((t, _)) = override_of(map) {
        let (name, color) = type_name(t);
        // the monsters & uses_24h flags come from the map type's row
        let sample = KINDS.get().and_then(|k| k.values().find(|v| v.map_type == t));
        let monsters = sample.map(|v| v.monsters).unwrap_or(false);
        let uses_24h = sample.map(|v| v.uses_24h).unwrap_or_else(|| matches!(t, 0 | 5 | 6 | 8 | 11));
        return Some(LevelKind { map_type: t, name, color, monsters, uses_24h });
    }
    KINDS.get()?.get(map).copied()
}

/// One line for tooltips: "Dungeon (map type 3) · monsters can appear".
pub fn describe(k: &LevelKind) -> String {
    format!(
        "{} (map type {}) \u{b7} {}",
        k.name,
        k.map_type,
        if k.monsters { "monsters can appear (dungeon / field type)" } else { "safe zone: no monster encounters" }
    )
}

/// Readable room name from the level code: "Outdoors 1", "Interior 5", "Campsite", "Area 3" (+ "(version B)").
pub fn room_name(code: &str, kind: Option<LevelKind>) -> String {
    // not one of the game's codes, like d020_003a: a level a tool made, which has its own title
    let digits = |r: std::ops::Range<usize>| code.get(r).is_some_and(|d| d.bytes().all(|b| b.is_ascii_digit()));
    if !(digits(1..4) && digits(5..8))
        && let Some(l) = super::editor::level_label(code)
        && !l.title.is_empty()
    {
        return l.title.rsplit(" \u{b7} ").next().unwrap_or(&l.title).to_string();
    }
    let n: u32 = code.get(5..8).and_then(|x| x.parse().ok()).unwrap_or(0);
    let is_town = code.starts_with('b');
    let mut name = if kind.is_some_and(|k| k.name == "Camp") || ((300..400).contains(&n) && !code.starts_with('d')) {
        if n % 100 > 1 { format!("Campsite {}", n % 100) } else { "Campsite".to_string() }
    } else if is_town && n < 100 {
        format!("Outdoors {n}")
    } else if is_town && n < 200 {
        format!("Interior {}", n - 100)
    } else {
        format!("Area {n}")
    };
    if let Some(v) = code.get(8..).filter(|v| !v.is_empty() && *v != "a") {
        name.push_str(&format!(" (version {})", v.to_uppercase()));
    }
    name
}

/// "The Sultan's Palace \u{b7} Interior 2" (or just "Interior 2" with `room_only`), for any level code.
pub fn readable_level(code: &str, room_only: bool) -> String {
    // a level added with its own map id (Level > New level): the title the user gave it
    if let Some(m) = crate::data::new_ids::current().map_by_name(code) {
        return m.title.clone();
    }
    let room = room_name(code, level_kind(code));
    if room_only {
        return room;
    }
    let place = super::editor::level_label(code)
        .and_then(|l| l.group.split_once(" \u{b7} ").map(|x| x.1.to_string()))
        .unwrap_or_else(|| code.chars().take(4).collect());
    format!("{place} \u{b7} {room}")
}

// ------------------------------------------------------------------------------------- region and area, by name
/// Retail `level_map` rows: (level, region byte +4, area byte +5). Both bytes are shared by many levels: the region
/// picks the people list and dialogue (param/region/r<region+1>), the area the area script and the music lists.
static ROWS: crate::data::reload_cell::ReloadCell<Vec<(String, u8, u8)>> = crate::data::reload_cell::ReloadCell::new();

fn load_rows(root: &Path) -> Vec<(String, u8, u8)> {
    let mut out = Vec::new();
    let Ok(lm) = std::fs::read(root.join("game_data").join("packs").join("syscmn").join("level_map.bxon")) else { return out };
    const BASE: usize = 0x2C;
    for i in 0..1454usize {
        let b = BASE + i * 28;
        let Some(rel) = u32_at(&lm, b) else { break };
        let at = (b as u32).wrapping_add(rel) as usize;
        let Some(bytes) = lm.get(at..(at + 24).min(lm.len())) else { continue };
        let end = bytes.iter().position(|&c| c == 0).unwrap_or(bytes.len());
        let Ok(name) = std::str::from_utf8(&bytes[..end]) else { continue };
        if name.is_empty() || !name.is_ascii() || name.starts_with("null") {
            continue;
        }
        if let (Some(&r), Some(&a)) = (lm.get(b + 4), lm.get(b + 5)) {
            out.push((name.to_string(), r, a));
        }
    }
    out
}

/// Which `level_map` byte a picker edits.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Shared {
    /// +4: people list and dialogue
    Region,
    /// +5: area script and music lists
    Area,
}

/// Retail levels whose row holds `value` in that byte.
pub fn levels_sharing(field: Shared, value: i64) -> Vec<&'static str> {
    ROWS.get()
        .map(|rows| {
            rows.iter()
                .filter(|(_, r, a)| (if field == Shared::Region { *r } else { *a }) as i64 == value)
                .map(|(n, _, _)| n.as_str())
                .collect()
        })
        .unwrap_or_default()
}

/// The place a level belongs to ("Heliodor"), from the level list; the code prefix when there is no label.
pub fn place_of(code: &str) -> String {
    super::editor::level_label(code)
        .and_then(|l| l.group.split_once(" \u{b7} ").map(|x| x.1.trim().to_string()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| code.chars().take(4).collect())
}

/// Is `place` a real name (from the level list) rather than the code prefix fallback?
fn named(place: &str) -> bool {
    !(place.len() == 4 && place.chars().skip(1).all(|c| c.is_ascii_digit()))
}

/// The places of these levels, the one to name the value after first: named places before bare codes, for the
/// people list a town (b### levels) before fields and dungeons, then by rooms.
fn places(field: Shared, levels: &[&str]) -> Vec<(String, usize)> {
    let mut count: HashMap<String, (usize, bool)> = HashMap::new();
    for l in levels {
        let e = count.entry(place_of(l)).or_default();
        e.0 += 1;
        e.1 |= l.starts_with('b');
    }
    let mut v: Vec<_> = count.into_iter().collect();
    v.sort_by(|a, b| {
        let key = |(p, (n, town)): &(String, (usize, bool))| (!named(p), !(field == Shared::Region && *town), usize::MAX - *n);
        key(a).cmp(&key(b)).then(a.0.cmp(&b.0))
    });
    v.into_iter().map(|(p, (n, _))| (p, n)).collect()
}

/// Every value retail levels use, as (value, name, rooms), sorted by name. The name is the main place of its rooms
/// ("Heliodor"); two values with the same main place get their second place added ("Heliodor / Hotto").
pub fn shared_choices(field: Shared) -> Vec<(i64, String, usize)> {
    let mut values: Vec<i64> = ROWS
        .get()
        .map(|rows| rows.iter().map(|(_, r, a)| (if field == Shared::Region { *r } else { *a }) as i64).collect())
        .unwrap_or_default();
    values.sort_unstable();
    values.dedup();
    let all: Vec<(i64, Vec<(String, usize)>, usize)> = values
        .into_iter()
        .map(|v| {
            let lv = levels_sharing(field, v);
            (v, places(field, &lv), lv.len())
        })
        .collect();
    let mut out: Vec<(i64, String, usize)> = all
        .iter()
        .map(|(v, p, n)| {
            let main = p.first().map(|x| x.0.clone()).unwrap_or_default();
            let twins = all.iter().filter(|(_, q, _)| q.first().map(|x| &x.0) == Some(&main)).count();
            let name = match (twins > 1, p.get(1)) {
                (true, Some(second)) => format!("{main} / {}", second.0),
                (true, None) => format!("{main} ({v})"),
                _ => main,
            };
            (*v, name, *n)
        })
        .collect();
    out.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(&b.0)));
    out
}

/// A readable name for a region / area value (the same as its drop-down entry).
pub fn shared_name(field: Shared, value: i64) -> String {
    shared_choices(field).into_iter().find(|c| c.0 == value).map(|c| c.1).unwrap_or_else(|| format!("Unused ({value})"))
}

/// A drop-down that picks a region / area by the place whose rooms use it. `level` = the level being edited (not
/// counted as one of the "other rooms"). Returns true when the value changed.
pub fn shared_picker(ui: &mut eframe::egui::Ui, id: &str, field: Shared, value: &mut i64, level: &str) -> bool {
    use eframe::egui;
    let before = *value;
    let what = match field {
        Shared::Region => "people and dialogue",
        Shared::Area => "area script and music",
    };
    let others: Vec<&str> = levels_sharing(field, *value).into_iter().filter(|l| *l != level).collect();
    let hover = {
        let mut t = match field {
            Shared::Region => format!(
                "The list of people the level's characters come from, and their dialogue.\nRegion {} (param/region/r{:03}).",
                *value,
                *value + 1
            ),
            Shared::Area => format!("The area script that runs the level's events, and its music lists.\nArea byte {} (level_map +0x05).", *value),
        };
        let p = places(field, &levels_sharing(field, *value));
        if !p.is_empty() {
            let list: Vec<String> = p.iter().map(|(name, n)| format!("{name} ({n})")).collect();
            t.push_str(&format!("\n\nRooms with the same value: {}", list.join(", ")));
        }
        t
    };
    ui.vertical(|ui| {
        egui::ComboBox::from_id_salt(("shared_pick", id))
            .selected_text(shared_name(field, *value))
            .width(180.0)
            .height(360.0)
            .show_ui(ui, |ui| {
                for (v, name, rooms) in shared_choices(field) {
                    ui.selectable_value(value, v, format!("{name}  \u{b7}  {rooms} room{}", if rooms == 1 { "" } else { "s" }))
                        .on_hover_text(match field {
                            Shared::Region => format!("Region {v}"),
                            Shared::Area => format!("Area byte {v}"),
                        });
                }
            })
            .response
            .on_hover_text(hover);
        let line = if others.is_empty() {
            format!("Its own {what}")
        } else {
            format!("Same {what} as {} other room{}", others.len(), if others.len() == 1 { "" } else { "s" })
        };
        ui.label(crate::theme::faint_label(line));
    });
    *value != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_levels_get_their_category() {
        let root = crate::utils::Dirs::detect().root;
        if !root.join("game_data/packs/syscmn/level_map.bxon").is_file() {
            return;
        }
        let k = load(&root);
        let get = |m: &str| k.get(m).copied().unwrap_or_else(|| panic!("{m} missing"));
        assert_eq!(get("b002_001a").name, "Town");
        assert!(!get("b002_001a").monsters);
        assert_eq!(get("b002_101a").name, "Interior");
        assert_eq!(get("d001_001a").name, "Dungeon");
        assert!(get("d001_001a").monsters);
        assert_eq!(get("f001_001a").name, "Field");
        assert!(get("f001_001a").monsters);
        assert_eq!(get("f001_301a").name, "Camp");
        assert!(!get("f001_301a").monsters);
    }
}
