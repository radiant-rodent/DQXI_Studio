//! Shared, user-friendly loot editor for both the 3D and 2D Level Editors.
//!
//! Handles all three loot mechanisms in DQXI 3DS:
//!   1. `fixed_drop_param.bxon` (chests, pots, barrels, dressers, wardrobes, drawers):
//!      774 rows of `(u16 item_id, u16 count, u16 gold, u16 casino_coins)`.
//!   2. `glitter_drop_param.bxon` (sparkly spots):
//!      520 rows of `(u16 item_id, u16 flags)` where `0xFFFF` = random area materials.
//!   3. Direct `u16 item_id` on bookshelf records (`level3d +0x2A0 +0x3C`, `level2d +0x170 +0x1A`).
//!
//! Includes a categorized Item Picker Modal with live in-game icon previews, search,
//! subcategories, upgrade-tier filtering, and item descriptions.
//!
//! Custom table row edits are persisted to `editor_projects/loot_tables.json` so they are shared
//! across all levels and between 2D and 3D views, and staged into `mod/romfs/fieldcmn.pack` on
//! Save to mod (`tools/asset_replace.py`).

use dqxi_formats::paths::Shown;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use eframe::egui;

use crate::theme;

const CATEGORIES: &[&str] = &[
    "All",
    "Consumables",
    "Weapons",
    "Armour",
    "Accessories",
    "Materials",
    "Recipes",
    "Key Items",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedDropRow {
    pub item: u16,
    pub count: u16,
    pub gold: u16,
    pub coins: u16,
}

impl FixedDropRow {
    pub fn is_empty(self) -> bool {
        self.item == 0xFFFF && self.gold == 0 && self.coins == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FixedLootKind {
    Empty,
    Item,
    Gold,
    Coins,
}

#[derive(Clone, Debug)]
struct ItemMeta {
    id: u16,
    name: String,
    name_lower: String,
    desc: String,
    desc_lower: String,
    icon: String,
    cat: String,
    sub: String,
    upg: u8,
    buy: u32,
    sell: u32,
}

#[derive(Default, Debug, Clone)]
pub struct LootEditAction {
    /// True if the object's own field (`drop_row`, `glitter_row`, `book_item`) changed.
    pub record_changed: bool,
    /// True if a row in `editor_projects/loot_tables.json` changed (needs Save to mod).
    pub table_changed: bool,
    /// Optional status message to surface in the editor status bar.
    pub message: Option<String>,
}

struct ItemModalState {
    /// The `id_salt` of the inspector widget that opened the modal, or `None` when closed.
    open_for: Option<String>,
    /// Currently highlighted item in the modal.
    selected: Option<u16>,
    /// Live search query.
    search: String,
    /// Active top-level category tab.
    category: String,
    /// Active subcategory pill (`"All"` = no subcategory filter).
    subcategory: String,
    /// Hide forged `+1`/`+2`/`+3` variants for cleaner browsing.
    base_only: bool,
    /// Focus the search bar on the first frame after opening.
    focus_search: bool,
}

impl Default for ItemModalState {
    fn default() -> Self {
        Self {
            open_for: None,
            selected: None,
            search: String::new(),
            category: "All".into(),
            subcategory: "All".into(),
            base_only: true,
            focus_search: false,
        }
    }
}

struct LootStore {
    root: PathBuf,
    retail_fixed: Vec<FixedDropRow>,
    fixed: Vec<FixedDropRow>,
    fixed_overrides: BTreeMap<usize, FixedDropRow>,
    /// Retail levels using each fixed_drop_param row (tools/drop_row_users.py). A row is also the container's
    /// "opened" bit in the save, so a row another room uses is never handed out or edited for this container.
    row_users: HashMap<usize, Vec<String>>,
    /// In-game place names by area code (`b005` -> Gallopolis), for the "shared with" note.
    area_names: HashMap<String, String>,

    retail_glitter: Vec<u16>,
    glitter: Vec<u16>,
    glitter_overrides: BTreeMap<usize, u16>,

    item_names: HashMap<u32, String>,
    /// Rich item catalog (from `game_assets/maps/item_catalog.json`, with fallback to `item_names.json`).
    catalog: Vec<ItemMeta>,
    /// Lookup `item_id -> index in catalog`.
    catalog_by_id: HashMap<u16, usize>,
    /// Lazy icon texture cache: `icon_stem -> Option<TextureHandle>`.
    icons: HashMap<String, Option<egui::TextureHandle>>,
    /// Shared item-picker modal state.
    modal: ItemModalState,
}

static STORE: OnceLock<Mutex<LootStore>> = OnceLock::new();

fn read_u16_le(bytes: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([bytes[off], bytes[off + 1]])
}

fn read_u32_le(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

/// The retail rows, then the rows tools/table_extend.py added to the mod (new chests, rows 774 and up).
fn load_retail_fixed(root: &Path) -> Vec<FixedDropRow> {
    let mut rows = load_fixed_rows(&root.join("game_data/packs/fieldcmn/fixed_drop_param.bxon"));
    let grown = load_fixed_rows(&crate::data::new_ids::table_path(root, "fieldcmn/fixed_drop_param"));
    if grown.len() > rows.len() {
        let n = rows.len();
        rows.extend_from_slice(&grown[n..]);
    }
    rows
}

fn load_fixed_rows(path: &Path) -> Vec<FixedDropRow> {
    let Ok(raw) = std::fs::read(path) else {
        return Vec::new();
    };
    if raw.len() < 0x2C {
        return Vec::new();
    }
    let count = read_u32_le(&raw, 0x20) as usize;
    let mut rows = Vec::with_capacity(count);
    for i in 0..count {
        let base = 0x2C + i * 8;
        if base + 8 > raw.len() {
            break;
        }
        rows.push(FixedDropRow {
            item: read_u16_le(&raw, base),
            count: read_u16_le(&raw, base + 2),
            gold: read_u16_le(&raw, base + 4),
            coins: read_u16_le(&raw, base + 6),
        });
    }
    rows
}

/// `game_assets/maps/drop_row_users.json` (dqxi_formats::editor_index, the Rust port of `tools/drop_row_users.py`;
/// made here when missing).
fn load_row_users(root: &Path) -> HashMap<usize, Vec<String>> {
    let path = root.join("game_assets/maps/drop_row_users.json");
    if !path.is_file() {
        let _ = dqxi_formats::editor_index::drop_row_users(root);
    }
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("rows").and_then(|r| r.as_object()).cloned())
        .map(|o| {
            o.into_iter()
                .filter_map(|(k, v)| {
                    let levels = v.as_array()?.iter().filter_map(|l| l.as_str().map(str::to_string)).collect();
                    Some((k.parse().ok()?, levels))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The room of a level: `b005_101a`, `b005_101b` and `b005_101c` are one room in different story stages and share
/// their containers.
fn room_of(level: &str) -> &str {
    level.get(..8).unwrap_or(level)
}

/// Retail containers in OTHER rooms than `level` that use row `idx`.
fn users_elsewhere<'a>(store: &'a LootStore, idx: usize, level: &str) -> Vec<&'a str> {
    let room = room_of(level);
    store
        .row_users
        .get(&idx)
        .map(|u| u.iter().map(String::as_str).filter(|l| room_of(l) != room).collect())
        .unwrap_or_default()
}

fn load_retail_glitter(root: &Path) -> Vec<u16> {
    let path = root.join("game_data/packs/fieldcmn/glitter_drop_param.bxon");
    let Ok(raw) = std::fs::read(&path) else {
        return Vec::new();
    };
    if raw.len() < 0x2C {
        return Vec::new();
    }
    let count = read_u32_le(&raw, 0x20) as usize;
    let mut rows = Vec::with_capacity(count);
    for i in 0..count {
        let base = 0x2C + i * 4;
        if base + 2 > raw.len() {
            break;
        }
        rows.push(read_u16_le(&raw, base));
    }
    rows
}

fn load_catalog(root: &Path) -> (HashMap<u32, String>, Vec<ItemMeta>, HashMap<u16, usize>) {
    let mut names: HashMap<u32, String> = std::fs::read_to_string(root.join("game_assets/maps/item_names.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .map(|o| {
            o.into_iter()
                .filter_map(|(k, v)| Some((k.parse().ok()?, v.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();

    let mut catalog: Vec<ItemMeta> = Vec::new();
    if let Ok(text) = std::fs::read_to_string(root.join("game_assets/maps/item_catalog.json"))
        && let Ok(serde_json::Value::Array(arr)) = serde_json::from_str::<serde_json::Value>(&text) {
            for entry in arr {
                let Some(id) = entry.get("id").and_then(|v| v.as_u64()).and_then(|n| u16::try_from(n).ok()) else {
                    continue;
                };
                let name = entry.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                if name.is_empty() {
                    continue;
                }
                names.entry(id as u32).or_insert_with(|| name.clone());
                let desc = entry.get("desc").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                let icon = entry.get("icon").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                let cat = entry.get("cat").and_then(|v| v.as_str()).unwrap_or("Other").to_string();
                let sub = entry.get("sub").and_then(|v| v.as_str()).unwrap_or("Other").to_string();
                let upg = entry.get("upg").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
                let buy = entry.get("buy").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                let sell = entry.get("sell").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                catalog.push(ItemMeta {
                    id,
                    name_lower: name.to_lowercase(),
                    name,
                    desc_lower: desc.to_lowercase(),
                    desc,
                    icon,
                    cat,
                    sub,
                    upg,
                    buy,
                    sell,
                });
            }
        }

    // Fallback if item_catalog.json is missing
    if catalog.is_empty() {
        for (&id, name) in &names {
            let Ok(id16) = u16::try_from(id) else { continue };
            if name.trim().is_empty() {
                continue;
            }
            catalog.push(ItemMeta {
                id: id16,
                name_lower: name.to_lowercase(),
                name: name.clone(),
                desc: String::new(),
                desc_lower: String::new(),
                icon: String::new(),
                cat: "Other".into(),
                sub: "Other".into(),
                upg: 0,
                buy: 0,
                sell: 0,
            });
        }
    }

    catalog.sort_by(|a, b| a.id.cmp(&b.id));
    let mut by_id = HashMap::with_capacity(catalog.len());
    for (idx, item) in catalog.iter().enumerate() {
        by_id.insert(item.id, idx);
    }
    (names, catalog, by_id)
}

fn load_overrides(
    root: &Path,
    fixed: &mut [FixedDropRow],
    glitter: &mut [u16],
) -> (BTreeMap<usize, FixedDropRow>, BTreeMap<usize, u16>) {
    let mut fixed_overrides = BTreeMap::new();
    let mut glitter_overrides = BTreeMap::new();
    let path = root.join("editor_projects/loot_tables.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return (fixed_overrides, glitter_overrides);
    };
    let Ok(doc) = serde_json::from_str::<serde_json::Value>(&text) else {
        return (fixed_overrides, glitter_overrides);
    };
    if let Some(obj) = doc.get("fixed_drop_param").and_then(|v| v.as_object()) {
        for (k, v) in obj {
            let Ok(idx) = k.parse::<usize>() else { continue };
            if idx >= fixed.len() {
                continue;
            }
            let row = FixedDropRow {
                item: v.get("item").and_then(|n| n.as_u64()).unwrap_or(0xFFFF) as u16,
                count: v.get("count").and_then(|n| n.as_u64()).unwrap_or(1) as u16,
                gold: v.get("gold").and_then(|n| n.as_u64()).unwrap_or(0) as u16,
                coins: v.get("coins").and_then(|n| n.as_u64()).unwrap_or(0) as u16,
            };
            fixed[idx] = row;
            fixed_overrides.insert(idx, row);
        }
    }
    if let Some(obj) = doc.get("glitter_drop_param").and_then(|v| v.as_object()) {
        for (k, v) in obj {
            let Ok(idx) = k.parse::<usize>() else { continue };
            if idx >= glitter.len() {
                continue;
            }
            let item = v.get("item").and_then(|n| n.as_u64()).unwrap_or(0xFFFF) as u16;
            glitter[idx] = item;
            glitter_overrides.insert(idx, item);
        }
    }
    (fixed_overrides, glitter_overrides)
}

fn save_overrides(root: &Path, store: &LootStore) -> Result<(), String> {
    super::editor::shared_drafts_changed();
    let dir = root.join("editor_projects");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("loot_tables.json");
    if store.fixed_overrides.is_empty() && store.glitter_overrides.is_empty() {
        if path.is_file() {
            let _ = std::fs::remove_file(&path);
        }
        return Ok(());
    }
    let mut fixed_map = serde_json::Map::new();
    for (&idx, row) in &store.fixed_overrides {
        fixed_map.insert(
            idx.to_string(),
            serde_json::json!({
                "item": row.item,
                "count": row.count,
                "gold": row.gold,
                "coins": row.coins,
            }),
        );
    }
    let mut glitter_map = serde_json::Map::new();
    for (&idx, &item) in &store.glitter_overrides {
        glitter_map.insert(idx.to_string(), serde_json::json!({ "item": item }));
    }
    let doc = serde_json::json!({
        "format": "DQXI_LOOT_TABLES",
        "fixed_drop_param": fixed_map,
        "glitter_drop_param": glitter_map,
    });
    let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.shown()))
}

pub fn ensure_loaded(root: &Path) {
    let _ = STORE.get_or_init(|| Mutex::new(load(root)));
}

/// Reads the tables again after their files changed.
pub fn reload(root: &Path) {
    if let Some(mut s) = STORE.get().and_then(|s| s.lock().ok()).filter(|s| s.root == root) {
        *s = load(root);
    }
}

fn load(root: &Path) -> LootStore {
        let retail_fixed = load_retail_fixed(root);
        let mut fixed = retail_fixed.clone();
        let retail_glitter = load_retail_glitter(root);
        let mut glitter = retail_glitter.clone();
        let (item_names, catalog, catalog_by_id) = load_catalog(root);
        let (fixed_overrides, glitter_overrides) = load_overrides(root, &mut fixed, &mut glitter);
        let row_users = load_row_users(root);
        let area_names: HashMap<String, String> = std::fs::read_to_string(root.join("game_assets/maps/area_names.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        LootStore {
            root: root.to_path_buf(),
            retail_fixed,
            fixed,
            fixed_overrides,
            row_users,
            area_names,
            retail_glitter,
            glitter,
            glitter_overrides,
            item_names,
            catalog,
            catalog_by_id,
            icons: HashMap::new(),
            modal: ItemModalState::default(),
        }
}

/// Re-read the item catalog after the Items panel saved (renamed / new items show up in the pickers).
pub fn reload_catalog(root: &Path) {
    let Some(store) = STORE.get() else { return };
    let (item_names, catalog, catalog_by_id) = load_catalog(root);
    if let Ok(mut g) = store.lock() {
        g.item_names = item_names;
        g.catalog = catalog;
        g.catalog_by_id = catalog_by_id;
        g.icons.clear();
    }
}

fn item_name_from(map: &HashMap<u32, String>, item: u32) -> String {
    map.get(&item).cloned().unwrap_or_else(|| format!("Item #{item}"))
}

fn display_name_with_upg(meta: &ItemMeta) -> String {
    if meta.upg > 0 {
        format!("{} +{}", meta.name, meta.upg)
    } else {
        meta.name.clone()
    }
}

fn icon_texture(
    ctx: &egui::Context,
    root: &Path,
    icons: &mut HashMap<String, Option<egui::TextureHandle>>,
    icon_stem: &str,
) -> Option<egui::TextureHandle> {
    if icon_stem.is_empty() {
        return None;
    }
    if let Some(cached) = icons.get(icon_stem) {
        return cached.clone();
    }
    let path = root.join("game_assets/textures/ui/item").join(format!("{icon_stem}.png"));
    let handle = crate::utils::decode_image(&path, None)
        .ok()
        .map(|img| ctx.load_texture(format!("item_icon/{icon_stem}"), img, egui::TextureOptions::NEAREST));
    icons.insert(icon_stem.to_string(), handle.clone());
    handle
}

fn draw_icon_or_placeholder(ui: &mut egui::Ui, tex: Option<&egui::TextureHandle>, size: f32, upgrade: i64) {
    let dim = egui::vec2(size, size);
    if let Some(t) = tex {
        let r = ui.add(egui::Image::new((t.id(), dim)).fit_to_exact_size(dim));
        crate::ui::widgets::upgrade_badge(ui, r.rect, upgrade);
    } else {
        let (rect, _) = ui.allocate_exact_size(dim, egui::Sense::hover());
        ui.painter().rect_filled(rect, 4.0, theme::BG_INPUT);
        ui.painter().rect_stroke(rect, 4.0, egui::Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
    }
}

/// Draw an item's in-game icon (or subtle placeholder) using the shared loot icon cache.
pub(crate) fn paint_item_icon(ui: &mut egui::Ui, root: &Path, item_id: u16, size: f32) {
    ensure_loaded(root);
    let ctx = ui.ctx().clone();
    let tex = STORE.get().and_then(|s| {
        let mut g = s.lock().ok()?;
        let (icon, upgrade) = g
            .catalog_by_id
            .get(&item_id)
            .and_then(|&idx| g.catalog.get(idx))
            .map(|m| (m.icon.clone(), m.upg))?;
        Some((icon_texture(&ctx, root, &mut g.icons, &icon)?, upgrade))
    });
    draw_icon_or_placeholder(ui, tex.as_ref().map(|t| &t.0), size, tex.as_ref().map_or(0, |t| t.1.into()));
}

/// The item and its +1, +2 and +3. One without them, like a herb, stays the same item.
pub(crate) fn with_upgrades(root: &Path, item: u16) -> [u16; 4] {
    ensure_loaded(root);
    match STORE.get().and_then(|s| s.lock().ok()) {
        Some(g) => upgrades_of(&g.catalog, &g.catalog_by_id, item),
        None => upgrades_of(&[], &HashMap::new(), item),
    }
}

fn upgrades_of(catalog: &[ItemMeta], by_id: &HashMap<u16, usize>, item: u16) -> [u16; 4] {
    // a list without upgrades is the short one, which does not know them: every recipe of the game counts on by one
    let known = catalog.iter().any(|m| m.upg > 0);
    let upgrade = |id: u16| by_id.get(&id).and_then(|&i| catalog.get(i)).map_or(0, |m| usize::from(m.upg));
    std::array::from_fn(|k| item.checked_add(k as u16).filter(|id| !known || upgrade(*id) == k).unwrap_or(item))
}

/// Reusable categorized Item Picker Modal button (with live in-game icon preview,
/// search, subcategories, and item descriptions).
pub(crate) fn pick_item_button(
    ui: &mut egui::Ui,
    root: &Path,
    id_salt: &str,
    current_item: u16,
    default_category: &str,
) -> Option<u16> {
    ensure_loaded(root);
    let store = STORE.get()?;
    let mut g = store.lock().ok()?;
    item_picker_modal_button(ui, root, &mut g, id_salt, current_item, default_category)
}

/// The same picker behind a button of the caller's own: `open` is its click.
pub(crate) fn pick_item(ui: &mut egui::Ui, root: &Path, id_salt: &str, open: bool, current: u16) -> Option<u16> {
    ensure_loaded(root);
    let mut g = STORE.get()?.lock().ok()?;
    if open {
        open_item_picker(&mut g, id_salt, current, "All");
    }
    item_picker_window(&ui.ctx().clone(), root, &mut g, id_salt)
}

pub fn format_fixed_row(map: &HashMap<u32, String>, row: FixedDropRow) -> String {
    let mut parts = Vec::new();
    if row.item != 0xFFFF {
        let name = item_name_from(map, row.item as u32);
        if row.count > 1 {
            parts.push(format!("{name} \u{00d7}{}", row.count));
        } else {
            parts.push(format!("{name} \u{00d7}1"));
        }
    }
    if row.gold > 0 {
        parts.push(format!("{} G", row.gold));
    }
    if row.coins > 0 {
        parts.push(format!("{} Casino Coins", row.coins));
    }
    if parts.is_empty() {
        "Empty row".into()
    } else {
        parts.join(" + ")
    }
}

pub fn describe_fixed_row(row: i64) -> Option<String> {
    if row == 0xFFFF {
        return Some("Nothing (empty)".into());
    }
    let idx = usize::try_from(row).ok()?;
    let guard = STORE.get()?.lock().ok()?;
    let entry = *guard.fixed.get(idx)?;
    Some(format_fixed_row(&guard.item_names, entry))
}

pub fn describe_glitter_row(row: i64) -> Option<String> {
    let idx = usize::try_from(row).ok()?;
    let guard = STORE.get()?.lock().ok()?;
    let item = *guard.glitter.get(idx)?;
    if item == 0xFFFF {
        Some(format!("Random materials of the area (glitter row #{idx})"))
    } else {
        Some(format!("{} (glitter row #{idx})", item_name_from(&guard.item_names, item as u32)))
    }
}

pub fn describe_book_item(item: i64) -> String {
    if item == 0xFFFF || item < 0 {
        return "No recipe / item".into();
    }
    if let Some(guard) = STORE.get().and_then(|m| m.lock().ok()) {
        item_name_from(&guard.item_names, item as u32)
    } else {
        format!("Item #{item}")
    }
}

/// Renders the compact current-item preview card + "Browse…" button in the inspector,
/// and displays the full categorized Item Picker Modal when opened for `id_salt`.
/// Returns `Some(new_item_id)` on the frame the user confirms a choice.
fn item_picker_modal_button(
    ui: &mut egui::Ui,
    root: &Path,
    store: &mut LootStore,
    id_salt: &str,
    current_item: u16,
    default_category: &str,
) -> Option<u16> {
    let ctx = ui.ctx().clone();
    let cur_meta = store.catalog_by_id.get(&current_item).and_then(|&idx| store.catalog.get(idx)).cloned();
    let cur_tex = cur_meta
        .as_ref()
        .and_then(|m| icon_texture(&ctx, root, &mut store.icons, &m.icon));

    // Compact clickable preview card in the Inspector
    let mut open_clicked = false;
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                draw_icon_or_placeholder(ui, cur_tex.as_ref(), 28.0, cur_meta.as_ref().map_or(0, |m| m.upg.into()));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    if let Some(ref m) = cur_meta {
                        ui.label(egui::RichText::new(display_name_with_upg(m)).color(theme::TEXT).strong());
                        ui.label(theme::faint_label(format!("{} \u{00b7} #{}", m.sub, m.id)));
                    } else if current_item == 0xFFFF {
                        ui.label(theme::faint_label("No item selected"));
                    } else {
                        ui.label(egui::RichText::new(item_name_from(&store.item_names, current_item as u32)).strong());
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::ui::widgets::btn(ui, "Choose item\u{2026}").clicked() {
                        open_clicked = true;
                    }
                });
            });
        });

    if open_clicked {
        open_item_picker(store, id_salt, current_item, default_category);
    }
    item_picker_window(&ctx, root, store, id_salt)
}

fn open_item_picker(store: &mut LootStore, id_salt: &str, current_item: u16, default_category: &str) {
    let cur_meta = store.catalog_by_id.get(&current_item).and_then(|&idx| store.catalog.get(idx)).cloned();
    let initial_cat = if default_category != "All" {
        default_category.to_string()
    } else if let Some(ref m) = cur_meta {
        if CATEGORIES.contains(&m.cat.as_str()) {
            m.cat.clone()
        } else {
            "All".to_string()
        }
    } else {
        "All".to_string()
    };
    store.modal.open_for = Some(id_salt.to_string());
    store.modal.selected = if current_item != 0xFFFF { Some(current_item) } else { None };
    store.modal.category = initial_cat;
    store.modal.subcategory = "All".into();
    store.modal.search.clear();
    // If current item is a +1/+2/+3 variant, uncheck base_only so it's immediately visible
    store.modal.base_only = cur_meta.as_ref().map(|m| m.upg == 0).unwrap_or(true);
    store.modal.focus_search = true;
}

fn item_picker_window(ctx: &egui::Context, root: &Path, store: &mut LootStore, id_salt: &str) -> Option<u16> {
    if store.modal.open_for.as_deref() != Some(id_salt) {
        return None;
    }

    // Draw the categorized Item Picker Modal
    let mut confirmed: Option<u16> = None;
    let mut keep_open = true;

    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        keep_open = false;
    }

    let screen = ctx.content_rect();
    let win_size = egui::vec2(
        (screen.width() - 48.0).clamp(560.0, 820.0),
        (screen.height() - 64.0).clamp(380.0, 560.0),
    );
    crate::ui::window::AppWindow::modal("loot_choose_item", "Choose item")
        .size(win_size.x, win_size.y)
        .fixed_height(win_size.y)
        .dismiss_outside(true)
        .show(ctx, &mut keep_open, |ui| {
            // 1. Search bar + base-only toggle
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Search").color(theme::TEXT_DIM));
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut store.modal.search)
                        .hint_text("Type item name, description, or #ID\u{2026}")
                        .desired_width(280.0),
                );
                if store.modal.focus_search {
                    resp.request_focus();
                    store.modal.focus_search = false;
                }
                if !store.modal.search.is_empty() && crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Clear search").clicked() {
                    store.modal.search.clear();
                }
                ui.separator();
                ui.checkbox(&mut store.modal.base_only, "Base items only (hide +1/+2/+3)")
                    .on_hover_text("Hide forged +1, +2, +3 equipment tiers so the list is ~3x shorter");
            });

            ui.add_space(4.0);

            // 2. Category tabs with counts
            let needle = store.modal.search.trim().to_lowercase();
            let base_only = store.modal.base_only;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for &cat in CATEGORIES {
                    let count = store
                        .catalog
                        .iter()
                        .filter(|m| {
                            (!base_only || m.upg == 0)
                                && (cat == "All" || m.cat == cat)
                                && (needle.is_empty()
                                    || m.name_lower.contains(&needle)
                                    || m.desc_lower.contains(&needle)
                                    || m.id.to_string().contains(&needle))
                        })
                        .count();
                    let active = store.modal.category == cat;
                    let label = format!("{cat} ({count})");
                    if ui.selectable_label(active, label).clicked() && !active {
                        store.modal.category = cat.to_string();
                        store.modal.subcategory = "All".into();
                    }
                }
            });

            // 3. Subcategory pills when a multi-subcategory category is active
            let mut subcats: Vec<String> = Vec::new();
            if store.modal.category != "All" {
                for m in &store.catalog {
                    if m.cat == store.modal.category && !subcats.contains(&m.sub) {
                        subcats.push(m.sub.clone());
                    }
                }
            }
            if subcats.len() > 1 {
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(4.0, 3.0);
                    if ui.selectable_label(store.modal.subcategory == "All", "All").clicked() {
                        store.modal.subcategory = "All".into();
                    }
                    for sub in &subcats {
                        let active = store.modal.subcategory == *sub;
                        if ui.selectable_label(active, sub).clicked() {
                            store.modal.subcategory = sub.clone();
                        }
                    }
                });
            }

            ui.separator();

            // Filtered item indices
            let active_cat = store.modal.category.clone();
            let active_sub = store.modal.subcategory.clone();
            let filtered: Vec<usize> = store
                .catalog
                .iter()
                .enumerate()
                .filter(|(_, m)| {
                    (!base_only || m.upg == 0)
                        && (active_cat == "All" || m.cat == active_cat)
                        && (active_sub == "All" || m.sub == active_sub)
                        && (needle.is_empty()
                            || m.name_lower.contains(&needle)
                            || m.desc_lower.contains(&needle)
                            || m.id.to_string().contains(&needle))
                })
                .map(|(i, _)| i)
                .collect();

            // 4. Split view: Left = 2-column virtualized icon grid, Right = detailed preview pane
            let avail = ui.available_size();
            let preview_w = 220.0_f32.min(avail.x * 0.32);
            let list_w = (avail.x - preview_w - 28.0).max(240.0);
            let body_h = (avail.y - 46.0).max(160.0);

            ui.horizontal_top(|ui| {
                // Left: scrollable 2-column card grid
                ui.allocate_ui_with_layout(
                    egui::vec2(list_w, body_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        if filtered.is_empty() {
                            ui.add_space(24.0);
                            ui.label(theme::faint_label("No items match this filter."));
                        } else {
                            let cols = if list_w >= 460.0 { 2 } else { 1 };
                            let row_count = filtered.len().div_ceil(cols);
                            let card_h = 52.0;
                            let card_w = (list_w - 18.0 - (cols as f32 - 1.0) * 6.0) / cols as f32;

                            crate::ui::show_rows_scrolled(ui, "item_picker_grid_scroll", card_h, 4.0, row_count, None, |ui, row_range| {
                                    for r in row_range {
                                        ui.horizontal_top(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            for c in 0..cols {
                                                let pos = r * cols + c;
                                                let Some(&cat_idx) = filtered.get(pos) else { break };
                                                let meta = store.catalog[cat_idx].clone();
                                                let is_sel = store.modal.selected == Some(meta.id);
                                                let tex = icon_texture(&ctx, root, &mut store.icons, &meta.icon);

                                                let fill = if is_sel {
                                                    theme::ACCENT.linear_multiply(0.22)
                                                } else {
                                                    theme::BG_RAISED
                                                };
                                                let stroke = if is_sel {
                                                    egui::Stroke::new(1.5, theme::ACCENT)
                                                } else {
                                                    egui::Stroke::new(1.0, theme::BORDER)
                                                };

                                                let frame_resp = egui::Frame::new()
                                                    .fill(fill)
                                                    .stroke(stroke)
                                                    .corner_radius(5.0)
                                                    .inner_margin(egui::Margin::symmetric(6, 4))
                                                    .show(ui, |ui| {
                                                        ui.set_width((card_w - 14.0).max(120.0));
                                                        ui.set_height(card_h - 10.0);
                                                        ui.horizontal_centered(|ui| {
                                                            draw_icon_or_placeholder(ui, tex.as_ref(), 32.0, meta.upg.into());
                                                            ui.vertical(|ui| {
                                                                ui.spacing_mut().item_spacing.y = 1.0;
                                                                // lines as high as their text: at button height the card outgrows its row
                                                                ui.spacing_mut().interact_size.y = 0.0;
                                                                ui.horizontal(|ui| {
                                                                    ui.add(
                                                                        egui::Label::new(
                                                                            egui::RichText::new(&meta.name)
                                                                                .color(theme::TEXT)
                                                                                .strong()
                                                                                .size(12.5),
                                                                        )
                                                                        .truncate(),
                                                                    );
                                                                    if meta.upg > 0 {
                                                                        ui.label(
                                                                            egui::RichText::new(format!("+{}", meta.upg))
                                                                                .color(theme::WARN)
                                                                                .strong()
                                                                                .size(11.0),
                                                                        );
                                                                    }
                                                                });
                                                                let sub_line = if meta.buy > 0 {
                                                                    format!("{} \u{00b7} {} G \u{00b7} #{}", meta.sub, meta.buy, meta.id)
                                                                } else {
                                                                    format!("{} \u{00b7} #{}", meta.sub, meta.id)
                                                                };
                                                                ui.add(egui::Label::new(theme::faint_label(sub_line)).truncate());
                                                            });
                                                        });
                                                    });

                                                let interact = ui.interact(
                                                    frame_resp.response.rect,
                                                    ui.make_persistent_id(("item_card", meta.id)),
                                                    egui::Sense::click(),
                                                );
                                                if interact.clicked() {
                                                    store.modal.selected = Some(meta.id);
                                                }
                                                if interact.double_clicked() {
                                                    store.modal.selected = Some(meta.id);
                                                    confirmed = Some(meta.id);
                                                }
                                            }
                                        });
                                    }
                                });
                        }
                    },
                );

                ui.separator();

                // Right: detailed item preview panel
                ui.allocate_ui_with_layout(
                    egui::vec2(preview_w, body_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        let sel_meta = store
                            .modal
                            .selected
                            .and_then(|id| store.catalog_by_id.get(&id).copied())
                            .and_then(|idx| store.catalog.get(idx))
                            .cloned();

                        if let Some(m) = sel_meta {
                            let big_tex = icon_texture(&ctx, root, &mut store.icons, &m.icon);
                            ui.vertical_centered(|ui| {
                                ui.add_space(6.0);
                                egui::Frame::new()
                                    .fill(theme::BG_INPUT)
                                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                                    .corner_radius(8.0)
                                    .inner_margin(egui::Margin::same(10))
                                    .show(ui, |ui| {
                                        draw_icon_or_placeholder(ui, big_tex.as_ref(), 56.0, m.upg.into());
                                    });
                                ui.add_space(6.0);
                                ui.label(egui::RichText::new(display_name_with_upg(&m)).color(theme::TEXT).strong().size(15.0));
                                ui.label(theme::faint_label(format!("{} \u{203a} {}", m.cat, m.sub)));
                            });
                            ui.add_space(8.0);
                            ui.separator();
                            ui.add_space(4.0);
                            if !m.desc.is_empty() {
                                ui.label(egui::RichText::new(&m.desc).color(theme::TEXT_DIM).size(12.0));
                                ui.add_space(8.0);
                            }
                            egui::Grid::new("item_preview_stats").num_columns(2).spacing([8.0, 3.0]).show(ui, |ui| {
                                ui.label(theme::faint_label("Item ID"));
                                ui.label(theme::mono(format!("#{}", m.id)));
                                ui.end_row();
                                if m.buy > 0 {
                                    ui.label(theme::faint_label("Buy price"));
                                    ui.label(theme::mono(format!("{} G", m.buy)));
                                    ui.end_row();
                                }
                                if m.sell > 0 {
                                    ui.label(theme::faint_label("Sell price"));
                                    ui.label(theme::mono(format!("{} G", m.sell)));
                                    ui.end_row();
                                }
                                if m.upg > 0 {
                                    ui.label(theme::faint_label("Forge tier"));
                                    ui.label(egui::RichText::new(format!("+{}", m.upg)).color(theme::WARN));
                                    ui.end_row();
                                }
                            });
                        } else {
                            ui.add_space(32.0);
                            ui.vertical_centered(|ui| {
                                ui.label(theme::faint_label("Click an item to preview it,\nor double-click to select."));
                            });
                        }
                    },
                );
            });

            ui.separator();

            // 5. Bottom action bar
            ui.horizontal(|ui| {
                ui.label(theme::faint_label(format!("Showing {} item(s) \u{00b7} double-click to pick", filtered.len())));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let can_pick = store.modal.selected.is_some();
                    if ui.add_enabled(can_pick, egui::Button::new("Select Item")).clicked() {
                        confirmed = store.modal.selected;
                    }
                    if crate::ui::widgets::btn(ui, "Cancel").clicked() {
                        confirmed = None;
                        // close below
                        store.modal.open_for = None;
                    }
                });
            });
        });

    if !keep_open || confirmed.is_some() {
        store.modal.open_for = None;
    }

    confirmed
}

/// Allocate an unused empty row from `fixed_drop_param` (scanning the retail rows from the back, 773..0): empty, not
/// edited, and not used by any retail level (an empty row can still be a real, empty chest: row 162 in Gallopolis).
/// New rows (774 and up) belong to the containers they were made for and are never handed out again.
fn allocate_free_fixed_row(store: &LootStore) -> Option<usize> {
    let retail = store.retail_fixed.len().min(774);
    (0..retail).rev().find(|&i| {
        store.retail_fixed[i].is_empty() && !store.fixed_overrides.contains_key(&i) && !store.row_users.contains_key(&i)
    })
}

/// Rows a chest can still get beyond the game's 774: the save extension has 1,984 "opened" bits (tools/save_ext.py).
const CHEST_ROW_LIMIT: usize = 1984;

/// A NEW fixed_drop_param row holding `row`, with its own "opened" bit (tools/table_extend.py: grows the table in
/// mod/, patches code.bin, moves the save's chest bits when needed). Returns the row.
fn create_new_fixed_row(root: &Path, store: &mut LootStore, row: FixedDropRow) -> Result<usize, String> {
    if store.fixed.len() >= CHEST_ROW_LIMIT {
        return Err(format!("the save can track {CHEST_ROW_LIMIT} chests; all are used"));
    }
    let rep = dqxi_formats::table_extend::editor_add_chest(
        root,
        row.item as u32,
        row.count.max(1) as u32,
        row.gold as u32,
        row.coins as u32,
    )?;
    let v: serde_json::Value = serde_json::to_value(&rep).map_err(|e| e.to_string())?;
    let idx = v.get("chest_row").and_then(|n| n.as_u64()).ok_or("table_extend gave no row")? as usize;
    crate::data::new_ids::invalidate();
    let empty = FixedDropRow { item: 0xFFFF, count: 0, gold: 0, coins: 0 };
    while store.fixed.len() <= idx {
        store.fixed.push(empty);
        store.retail_fixed.push(empty);
    }
    store.fixed[idx] = row;
    store.retail_fixed[idx] = row;
    Ok(idx)
}

fn set_fixed_row(root: &Path, store: &mut LootStore, idx: usize, row: FixedDropRow) -> Result<(), String> {
    if idx >= store.fixed.len() {
        return Err(format!("Drop row #{idx} is out of range"));
    }
    store.fixed[idx] = row;
    if store.retail_fixed.get(idx) == Some(&row) {
        store.fixed_overrides.remove(&idx);
    } else {
        store.fixed_overrides.insert(idx, row);
    }
    save_overrides(root, store)
}

/// User-friendly editor for containers backed by `fieldcmn/fixed_drop_param`
/// (chests, pots, barrels, dressers, wardrobes, drawers).
pub fn fixed_drop_editor(
    ui: &mut egui::Ui,
    root: &Path,
    current_row: &mut i64,
    id_salt: &str,
    level: &str,
) -> LootEditAction {
    ensure_loaded(root);
    let mut action = LootEditAction::default();
    let Some(mutex) = STORE.get() else {
        ui.label(theme::faint_label("Loot table not loaded."));
        return action;
    };
    let Ok(mut store) = mutex.lock() else {
        return action;
    };

    let row_idx = usize::try_from(*current_row).ok().filter(|&i| i < store.fixed.len());
    let cur_entry = row_idx.map(|i| store.fixed[i]).unwrap_or(FixedDropRow {
        item: 0xFFFF,
        count: 1,
        gold: 0,
        coins: 0,
    });
    let is_modified = row_idx.map(|i| store.fixed_overrides.contains_key(&i)).unwrap_or(false);

    // 1. Clear summary header
    ui.horizontal_wrapped(|ui| {
        let summary = if *current_row == 0xFFFF {
            "Nothing (empty)".to_string()
        } else if row_idx.is_some() {
            format_fixed_row(&store.item_names, cur_entry)
        } else {
            format!("Unknown drop row #{}", *current_row)
        };
        ui.label(egui::RichText::new(summary).color(theme::TEXT).strong());
        if let Some(idx) = row_idx {
            ui.label(theme::faint_label(format!("(row #{idx})")));
        } else if *current_row == 0xFFFF {
            ui.label(theme::faint_label("(65535)"));
        }
        if is_modified {
            ui.label(egui::RichText::new("edited").color(theme::WARN).small());
        }
    });

    if let Some(idx) = row_idx {
        let others = users_elsewhere(&store, idx, level);
        if !others.is_empty() {
            let mut rooms: Vec<&str> = others.iter().map(|l| room_of(l)).collect();
            rooms.dedup();
            ui.label(theme::faint_label(format!(
                "Shared with a container in {}: changing the contents gives this one a row of its own.",
                {
                    let area = rooms[0].get(..4).unwrap_or("");
                    let name = store.area_names.get(area).cloned().unwrap_or_else(|| "another area".into());
                    if level.starts_with(area) { format!("another room of {name}") } else { name }
                }
            )))
            .on_hover_text(format!(
                "Drop row #{idx} is also used in {}. A row is also the \"opened\" mark in the save, so containers on one row give the same thing and open together.",
                others.join(", ")
            ));
        }
    }

    // Determine active loot kind
    let cur_kind = if *current_row == 0xFFFF || cur_entry.is_empty() {
        FixedLootKind::Empty
    } else if cur_entry.item != 0xFFFF {
        FixedLootKind::Item
    } else if cur_entry.gold > 0 {
        FixedLootKind::Gold
    } else {
        FixedLootKind::Coins
    };

    let kind_id = ui.make_persistent_id((id_salt, "loot_kind", *current_row));
    let mut kind: FixedLootKind = ui.data_mut(|d| d.get_temp(kind_id).unwrap_or(cur_kind));
    if cur_kind != FixedLootKind::Empty && kind == FixedLootKind::Empty {
        kind = cur_kind;
    }

    // 2. Loot type selector
    let mut switched_kind = false;
    ui.horizontal_wrapped(|ui| {
        for (k, label) in [
            (FixedLootKind::Empty, "Empty"),
            (FixedLootKind::Item, "Item"),
            (FixedLootKind::Gold, "Gold"),
            (FixedLootKind::Coins, "Casino Coins"),
        ] {
            if ui.selectable_label(kind == k, label).clicked() && kind != k {
                kind = k;
                switched_kind = true;
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(kind_id, kind));

    // Helper: apply a desired FixedDropRow to this container
    // A row is also the container's "opened" bit, so a container never takes over a row another room uses: it edits
    // its row in place only when the row is its own, else it gets a row of its own first.
    let apply_desired = |store: &mut LootStore, current_row: &mut i64, desired: FixedDropRow, action: &mut LootEditAction| {
        if let Some(idx) = usize::try_from(*current_row)
            .ok()
            .filter(|&i| i < store.fixed.len() && users_elsewhere(store, i, level).is_empty())
        {
            match set_fixed_row(root, store, idx, desired) {
                Ok(()) => {
                    action.table_changed = true;
                    action.message = Some(format!(
                        "Updated drop row #{idx} -> {} (click Save to mod to apply to 2D & 3D)",
                        format_fixed_row(&store.item_names, desired)
                    ));
                }
                Err(e) => action.message = Some(format!("Loot save error: {e}")),
            }
        } else if let Some(free_idx) = allocate_free_fixed_row(store) {
            match set_fixed_row(root, store, free_idx, desired) {
                Ok(()) => {
                    *current_row = free_idx as i64;
                    action.record_changed = true;
                    action.table_changed = true;
                    action.message = Some(format!(
                        "Assigned new drop row #{free_idx} -> {} (click Save to mod)",
                        format_fixed_row(&store.item_names, desired)
                    ));
                }
                Err(e) => action.message = Some(format!("Loot save error: {e}")),
            }
        } else {
            match create_new_fixed_row(root, store, desired) {
                Ok(idx) => {
                    *current_row = idx as i64;
                    action.record_changed = true;
                    action.message = Some(format!(
                        "New drop row #{idx} -> {} (its own \"opened\" mark in the save; click Save to mod)",
                        format_fixed_row(&store.item_names, desired)
                    ));
                }
                Err(e) => action.message = Some(format!("Could not add a drop row: {e}")),
            }
        }
    };

    if switched_kind {
        match kind {
            FixedLootKind::Empty => {
                if *current_row != 0xFFFF {
                    *current_row = 0xFFFF;
                    action.record_changed = true;
                }
            }
            FixedLootKind::Item => {
                let default_item = if cur_entry.item != 0xFFFF { cur_entry.item } else { 0 }; // Medicinal herb
                let desired = FixedDropRow { item: default_item, count: cur_entry.count.max(1), gold: 0, coins: 0 };
                apply_desired(&mut store, current_row, desired, &mut action);
            }
            FixedLootKind::Gold => {
                let desired = FixedDropRow { item: 0xFFFF, count: 1, gold: cur_entry.gold.max(100), coins: 0 };
                apply_desired(&mut store, current_row, desired, &mut action);
            }
            FixedLootKind::Coins => {
                let desired = FixedDropRow { item: 0xFFFF, count: 1, gold: 0, coins: cur_entry.coins.max(100) };
                apply_desired(&mut store, current_row, desired, &mut action);
            }
        }
    }

    let row_idx = usize::try_from(*current_row).ok().filter(|&i| i < store.fixed.len());
    let cur_entry = row_idx.map(|i| store.fixed[i]).unwrap_or(FixedDropRow {
        item: 0xFFFF,
        count: 1,
        gold: 0,
        coins: 0,
    });

    // 3. Kind-specific direct controls
    match kind {
        FixedLootKind::Empty => {
            ui.label(theme::faint_label("This container gives nothing when searched. Pick Item, Gold, or Casino Coins above to put loot inside."));
        }
        FixedLootKind::Item => {
            let mut desired = cur_entry;
            let mut dirty = false;
            if let Some(new_item) = item_picker_modal_button(ui, root, &mut store, id_salt, desired.item, "All") {
                desired.item = new_item;
                if desired.count == 0 {
                    desired.count = 1;
                }
                desired.gold = 0;
                desired.coins = 0;
                dirty = true;
            }
            ui.horizontal(|ui| {
                ui.label(theme::faint_label("Quantity"));
                let mut qty = desired.count.max(1) as i32;
                if ui.add(egui::DragValue::new(&mut qty).range(1..=99).speed(0.2)).changed() {
                    desired.count = qty as u16;
                    dirty = true;
                }
            });
            if dirty && desired.item != 0xFFFF {
                apply_desired(&mut store, current_row, desired, &mut action);
            }
        }
        FixedLootKind::Gold => {
            let mut desired = cur_entry;
            ui.horizontal(|ui| {
                ui.label(theme::faint_label("Gold"));
                let mut gold = desired.gold.max(1) as i32;
                if ui.add(egui::DragValue::new(&mut gold).range(1..=65535).speed(5.0).suffix(" G")).changed() {
                    desired.item = 0xFFFF;
                    desired.count = 1;
                    desired.gold = gold as u16;
                    desired.coins = 0;
                    apply_desired(&mut store, current_row, desired, &mut action);
                }
            });
        }
        FixedLootKind::Coins => {
            let mut desired = cur_entry;
            ui.horizontal(|ui| {
                ui.label(theme::faint_label("Coins"));
                let mut coins = desired.coins.max(1) as i32;
                if ui.add(egui::DragValue::new(&mut coins).range(1..=65535).speed(5.0).suffix(" Coins")).changed() {
                    desired.item = 0xFFFF;
                    desired.count = 1;
                    desired.gold = 0;
                    desired.coins = coins as u16;
                    apply_desired(&mut store, current_row, desired, &mut action);
                }
            });
        }
    }

    // 4. Secondary convenience actions
    if let Some(idx) = usize::try_from(*current_row).ok().filter(|&i| i < store.fixed.len()) {
        let modified_now = store.fixed_overrides.contains_key(&idx);
        ui.horizontal_wrapped(|ui| {
            if crate::ui::widgets::btn_small(ui, "Use dedicated row")
                .on_hover_text("Copy this loot onto a row of its own so editing it only affects this container. When the game's unused rows run out, a new row is added after them (tools/table_extend.py, code.bin patched automatically).")
                .clicked()
            {
                let entry = store.fixed[idx];
                if let Some(free_idx) = allocate_free_fixed_row(&store) {
                    match set_fixed_row(root, &mut store, free_idx, entry) {
                        Ok(()) => {
                            *current_row = free_idx as i64;
                            action.record_changed = true;
                            action.table_changed = true;
                            action.message = Some(format!("Assigned dedicated drop row #{free_idx}"));
                        }
                        Err(e) => action.message = Some(format!("Loot save error: {e}")),
                    }
                } else {
                    match create_new_fixed_row(root, &mut store, entry) {
                        Ok(new_idx) => {
                            *current_row = new_idx as i64;
                            action.record_changed = true;
                            action.message = Some(format!("Assigned new drop row #{new_idx}"));
                        }
                        Err(e) => action.message = Some(format!("Could not add a drop row: {e}")),
                    }
                }
            }
            if modified_now && crate::ui::widgets::btn_small(ui, "Reset row to retail").clicked() {
                let retail = store.retail_fixed[idx];
                match set_fixed_row(root, &mut store, idx, retail) {
                    Ok(()) => {
                        action.table_changed = true;
                        action.message = Some(format!("Reset drop row #{idx} to retail"));
                    }
                    Err(e) => action.message = Some(format!("Loot save error: {e}")),
                }
            }
        });
    }

    // 5. Collapsible advanced raw row selector
    egui::CollapsingHeader::new(theme::faint_label("Advanced: drop row #"))
        .id_salt((id_salt, "adv_fixed"))
        .default_open(false)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::faint_label("Row"));
                let mut v = *current_row;
                if ui.add(egui::DragValue::new(&mut v).range(0..=0xFFFF).speed(0.5)).changed() {
                    *current_row = v;
                    action.record_changed = true;
                }
                ui.label(theme::faint_label("65535 = empty"));
            });
        });

    action
}

/// User-friendly editor for sparkly spots backed by `fieldcmn/glitter_drop_param`.
pub fn glitter_drop_editor(
    ui: &mut egui::Ui,
    root: &Path,
    current_row: &mut i64,
    id_salt: &str,
) -> LootEditAction {
    ensure_loaded(root);
    let mut action = LootEditAction::default();
    let Some(mutex) = STORE.get() else {
        ui.label(theme::faint_label("Glitter table not loaded."));
        return action;
    };
    let Ok(mut store) = mutex.lock() else {
        return action;
    };

    let row_idx = usize::try_from(*current_row).ok().filter(|&i| i < store.glitter.len());
    let cur_item = row_idx.map(|i| store.glitter[i]).unwrap_or(0xFFFF);
    let is_modified = row_idx.map(|i| store.glitter_overrides.contains_key(&i)).unwrap_or(false);

    ui.horizontal_wrapped(|ui| {
        let summary = if cur_item == 0xFFFF {
            "Random materials of the area".to_string()
        } else {
            item_name_from(&store.item_names, cur_item as u32)
        };
        ui.label(egui::RichText::new(summary).color(theme::TEXT).strong());
        ui.label(theme::faint_label(format!("(glitter row #{})", *current_row)));
        if is_modified {
            ui.label(egui::RichText::new("edited").color(theme::WARN).small());
        }
    });

    if let Some(idx) = row_idx {
        let is_random = cur_item == 0xFFFF;
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(!is_random, "Specific Item").clicked() && is_random {
                let default_item = 125u16; // Flintstone
                store.glitter[idx] = default_item;
                if store.retail_glitter.get(idx) == Some(&default_item) {
                    store.glitter_overrides.remove(&idx);
                } else {
                    store.glitter_overrides.insert(idx, default_item);
                }
                match save_overrides(root, &store) {
                    Ok(()) => {
                        action.table_changed = true;
                        action.message = Some(format!(
                            "Updated sparkly spot row #{idx} -> {} (click Save to mod)",
                            item_name_from(&store.item_names, default_item as u32)
                        ));
                    }
                    Err(e) => action.message = Some(format!("Loot save error: {e}")),
                }
            }
            if ui.selectable_label(is_random, "Random area materials").clicked() && !is_random {
                store.glitter[idx] = 0xFFFF;
                if store.retail_glitter.get(idx) == Some(&0xFFFF) {
                    store.glitter_overrides.remove(&idx);
                } else {
                    store.glitter_overrides.insert(idx, 0xFFFF);
                }
                match save_overrides(root, &store) {
                    Ok(()) => {
                        action.table_changed = true;
                        action.message = Some(format!("Updated sparkly spot row #{idx} -> random area materials"));
                    }
                    Err(e) => action.message = Some(format!("Loot save error: {e}")),
                }
            }
        });

        let cur_item = store.glitter[idx];
        if cur_item != 0xFFFF {
            if let Some(new_item) = item_picker_modal_button(ui, root, &mut store, id_salt, cur_item, "Materials") {
                store.glitter[idx] = new_item;
                if store.retail_glitter.get(idx) == Some(&new_item) {
                    store.glitter_overrides.remove(&idx);
                } else {
                    store.glitter_overrides.insert(idx, new_item);
                }
                match save_overrides(root, &store) {
                    Ok(()) => {
                        action.table_changed = true;
                        action.message = Some(format!(
                            "Updated sparkly spot row #{idx} -> {} (click Save to mod)",
                            item_name_from(&store.item_names, new_item as u32)
                        ));
                    }
                    Err(e) => action.message = Some(format!("Loot save error: {e}")),
                }
            }
        } else {
            ui.label(theme::faint_label("Draws a random crafting material from this area's material table."));
        }

        if store.glitter_overrides.contains_key(&idx) && crate::ui::widgets::btn_small(ui, "Reset row to retail").clicked() {
            let retail = store.retail_glitter[idx];
            store.glitter[idx] = retail;
            store.glitter_overrides.remove(&idx);
            match save_overrides(root, &store) {
                Ok(()) => {
                    action.table_changed = true;
                    action.message = Some(format!("Reset sparkly spot row #{idx} to retail"));
                }
                Err(e) => action.message = Some(format!("Loot save error: {e}")),
            }
        }
    }

    egui::CollapsingHeader::new(theme::faint_label("Advanced: glitter row #"))
        .id_salt((id_salt, "adv_glitter"))
        .default_open(false)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::faint_label("Row"));
                let mut v = *current_row;
                if ui.add(egui::DragValue::new(&mut v).range(0..=0xFFFF).speed(0.5)).changed() {
                    *current_row = v;
                    action.record_changed = true;
                }
            });
        });

    action
}

/// User-friendly editor for bookshelves (direct `u16 item_id`, `65535` = no recipe/item).
pub fn book_item_editor(
    ui: &mut egui::Ui,
    root: &Path,
    current_item: &mut i64,
    id_salt: &str,
) -> LootEditAction {
    ensure_loaded(root);
    let mut action = LootEditAction::default();
    let Some(mutex) = STORE.get() else {
        ui.label(theme::faint_label("Item catalog not loaded."));
        return action;
    };
    let Ok(mut store) = mutex.lock() else {
        return action;
    };

    let is_empty = *current_item == 0xFFFF || *current_item < 0;
    let summary = if is_empty {
        "No recipe / item".to_string()
    } else {
        format!("{} (#{})", item_name_from(&store.item_names, *current_item as u32), *current_item)
    };
    ui.label(egui::RichText::new(summary).color(theme::TEXT).strong());

    ui.horizontal_wrapped(|ui| {
        if ui.selectable_label(is_empty, "Empty").clicked() && !is_empty {
            *current_item = 0xFFFF;
            action.record_changed = true;
        }
        if ui.selectable_label(!is_empty, "Item / Recipe Book").clicked() && is_empty {
            *current_item = 2615; // The Devil's in the Details (recipe book)
            action.record_changed = true;
        }
    });

    if *current_item != 0xFFFF && *current_item >= 0 {
        if let Some(new_item) =
            item_picker_modal_button(ui, root, &mut store, id_salt, *current_item as u16, "Recipes")
        {
            *current_item = new_item as i64;
            action.record_changed = true;
        }
    } else {
        ui.label(theme::faint_label("This bookshelf holds no recipe book or item. Select 'Item / Recipe Book' above to add one."));
    }

    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_fixed_row_covers_item_gold_coins_and_empty() {
        let mut names = HashMap::new();
        names.insert(4, "Antidotal herb".to_string());
        assert_eq!(
            format_fixed_row(&names, FixedDropRow { item: 4, count: 1, gold: 0, coins: 0 }),
            "Antidotal herb \u{00d7}1"
        );
        assert_eq!(
            format_fixed_row(&names, FixedDropRow { item: 4, count: 3, gold: 0, coins: 0 }),
            "Antidotal herb \u{00d7}3"
        );
        assert_eq!(
            format_fixed_row(&names, FixedDropRow { item: 0xFFFF, count: 1, gold: 500, coins: 0 }),
            "500 G"
        );
        assert_eq!(
            format_fixed_row(&names, FixedDropRow { item: 0xFFFF, count: 1, gold: 0, coins: 200 }),
            "200 Casino Coins"
        );
        assert_eq!(
            format_fixed_row(&names, FixedDropRow { item: 0xFFFF, count: 0, gold: 0, coins: 0 }),
            "Empty row"
        );
    }

    #[test]
    fn loads_retail_fixed_glitter_and_item_catalog() {
        let root = Path::new("..");
        if !root.join("game_data/packs/fieldcmn/fixed_drop_param.bxon").is_file() {
            return;
        }
        let fixed = load_retail_fixed(root);
        assert!(fixed.len() >= 774, "retail rows, then the mod's new rows");
        assert_eq!(fixed[1].gold, 5000);
        assert_eq!(fixed[616].coins, 500);
        let glitter = load_retail_glitter(root);
        assert_eq!(glitter.len(), 520);
        let (_, catalog, by_id) = load_catalog(root);
        assert!(catalog.len() > 2500);
        let book = &catalog[by_id[&2615]];
        assert_eq!(book.cat, "Recipes");
        assert!(!book.icon.is_empty());
    }

    #[test]
    fn free_rows_skip_rows_a_level_uses() {
        let root = Path::new("..");
        if !root.join("game_assets/maps/drop_row_users.json").is_file() {
            return;
        }
        let retail_fixed = load_retail_fixed(root);
        let mut store = LootStore {
            root: PathBuf::new(),
            fixed: retail_fixed.clone(),
            retail_fixed,
            fixed_overrides: BTreeMap::new(),
            row_users: load_row_users(root),
            area_names: HashMap::new(),
            retail_glitter: Vec::new(),
            glitter: Vec::new(),
            glitter_overrides: BTreeMap::new(),
            item_names: HashMap::new(),
            catalog: Vec::new(),
            catalog_by_id: HashMap::new(),
            icons: HashMap::new(),
            modal: ItemModalState::default(),
        };
        // row 162 is empty but is the Gallopolis chest (b005_101a/b/c): never handed out
        assert!(store.retail_fixed[162].is_empty());
        assert!(store.row_users.contains_key(&162));
        let mut handed = std::collections::HashSet::new();
        while let Some(i) = allocate_free_fixed_row(&store) {
            assert!(!store.row_users.contains_key(&i) && store.retail_fixed[i].is_empty(), "row {i}");
            handed.insert(i);
            store.fixed_overrides.insert(i, FixedDropRow { item: 0, count: 1, gold: 0, coins: 0 });
        }
        assert!(!handed.contains(&162));
        assert_eq!(handed.len(), 102);
        // the room's own variants share the row; any other room does not
        assert!(users_elsewhere(&store, 162, "b005_101b").is_empty());
        assert_eq!(users_elsewhere(&store, 162, "b002_101a").len(), 3);
    }
}

#[cfg(test)]
mod upgrade_tests {
    use super::*;

    #[test]
    fn a_recipe_makes_the_upgrades_of_its_item() {
        let Some(real) = Path::new(env!("CARGO_MANIFEST_DIR")).parent() else { return };
        let (_, catalog, by_id) = load_catalog(real);
        let Ok(recipes) = std::fs::read(real.join("game_data/packs/gamecmn/recipe.bxon")) else { return };
        if catalog.is_empty() {
            return;
        }
        for row in 0..read_u32_le(&recipes, 0x20) as usize {
            let made = std::array::from_fn(|k| read_u16_le(&recipes, 0x2C + row * 40 + k * 4));
            assert_eq!(upgrades_of(&catalog, &by_id, made[0]), made, "recipe {row}");
        }
        let herb = catalog.iter().find(|m| m.name == "Medicinal herb").expect("a herb").id;
        assert_eq!(upgrades_of(&catalog, &by_id, herb), [herb; 4]);
        assert_eq!(upgrades_of(&[], &HashMap::new(), 7), [7, 8, 9, 10]);
    }
}
