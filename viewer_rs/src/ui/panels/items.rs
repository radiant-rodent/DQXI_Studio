//! Dedicated Item Editor & Creator backed by `syscmn/item.json` (`TableDoc`).
//!
//! Uses `game_assets/maps/item_catalog.json` for rich categories & subcategories
//! and `game_assets/textures/ui/item/<icon>.png` for live in-game icon previews,
//! matching the categorized icon-card browser from the Loot Picker (`loot_ui.rs`).
//! Only type-appropriate fields are shown for each item category (e.g. Weapons
//! show Attack + Forge tier + 3D models; Consumables show Name/Description/Prices).

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::Receiver;

use eframe::egui;

use crate::app::ViewerApp;
use crate::data::tables::{Field, TableDoc, Value};
use crate::theme;
use crate::ui::icons::{self, Icon};

const LIST_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::left("items_master_list", "Items", crate::ui::icons::Icon::Tree);

const ITEM_REL: &str = "syscmn/item.json";

/// The tables the panel edits.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Table {
    Items,
    Battle,
    Costumes,
}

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

/// Category chips of the New item dialog: (item_catalog category, label).
const NEW_ITEM_KINDS: &[(&str, &str)] = &[
    ("Consumables", "Use item"),
    ("Weapons", "Weapon"),
    ("Armour", "Armour"),
    ("Accessories", "Accessory"),
    ("Materials", "Material"),
    ("Key Items", "Key item"),
    ("Recipes", "Recipe"),
];

const SPECIAL_EFFECTS: &[(u8, &str)] = &[
    (0, "Poison on hit (%)"),
    (1, "Envenom on hit (%)"),
    (2, "Sleep on hit (%)"),
    (4, "Dazzle on hit (%)"),
    (7, "Confusion on hit (%)"),
    (8, "Beguile on hit (%)"),
    (9, "Instant death on hit (%)"),
    (10, "Lower Defence on hit (%)"),
    (11, "Lower Attack on hit (%)"),
    (13, "Lower elemental resist on hit (%)"),
    (25, "Extra damage vs Metal (%)"),
    (34, "Drain HP on hit (%)"),
    (37, "Fire damage reduction (%)"),
    (38, "Ice damage reduction (%)"),
    (39, "Wind damage reduction (%)"),
    (40, "Lightning damage reduction (%)"),
    (41, "Earth damage reduction (%)"),
    (42, "Dark damage reduction (%)"),
    (43, "Light damage reduction (%)"),
    (44, "All elemental reduction (%)"),
    (51, "Resist Sleep (%)"),
    (53, "Resist Confusion (%)"),
    (54, "Resist Beguile (%)"),
    (55, "Resist Fizzle (%)"),
    (56, "Resist Dazzle (%)"),
    (57, "Resist Paralysis (%)"),
    (58, "Resist Poison (%)"),
    (59, "Resist Instant Death (%)"),
    (60, "Resist Death / Curse (%)"),
    (61, "Resist Curse (%)"),
    (62, "Resist Hex / Drain (%)"),
    (63, "Resist Immobility (%)"),
    (64, "Resist Status (Group A) (%)"),
    (65, "Resist Status (Group B) (%)"),
    (66, "Resist Status (Group C) (%)"),
    (67, "Resist Status (Group D) (%)"),
    (70, "Reflect spells (%)"),
    (71, "Auto-heal HP / turn (%)"),
    (72, "Auto-heal MP / turn"),
    (73, "Auto-heal HP / turn"),
    (74, "Strike twice (Falcon)"),
    (75, "1 dmg or instant kill"),
    (76, "Hit all enemies in group"),
    (77, "+1 dmg to Metal monsters"),
    (81, "Reflect physical damage (%)"),
    (82, "Recover HP while walking"),
    (83, "Recover MP while walking"),
    (85, "Earn EXP while walking"),
    (86, "Recover MP when hit (%)"),
    (87, "Boost item drop rate (%)"),
    (89, "Bonus dmg vs Slimes (%)"),
    (90, "Bonus dmg vs Beasts (%)"),
    (91, "Bonus dmg vs Dragons (%)"),
    (92, "Bonus dmg vs Demons (%)"),
    (93, "Bonus dmg vs Plants (%)"),
    (94, "Bonus dmg vs Undead (%)"),
    (95, "Bonus dmg vs Bugs (%)"),
    (96, "Bonus dmg vs Birds (%)"),
    (97, "Bonus dmg vs Aquatic (%)"),
    (98, "Bonus dmg vs Material (%)"),
    (99, "Bonus dmg vs Machine (%)"),
    (100, "Bonus dmg vs Humanoid (%)"),
    (114, "Pep chance boost (%)"),
    (115, "Steal rate boost (%)"),
    (116, "Bonus EXP (%)"),
    (117, "Bonus Gold (%)"),
    (119, "Fire elemental attack"),
    (120, "Ice elemental attack"),
    (121, "Wind elemental attack"),
    (122, "Lightning elemental attack"),
    (125, "Light elemental attack"),
];

/// Special effects as (id, name): the game's own names from gamecmn/item_add_effect_text when that
/// table is there (row N names effect N), else the hand-written list above.
fn effect_list(names: &[String]) -> Vec<(u8, String)> {
    if names.is_empty() {
        return SPECIAL_EFFECTS.iter().map(|(k, n)| (*k, n.to_string())).collect();
    }
    names.iter().enumerate().filter(|(i, n)| *i < 255 && !n.is_empty()).map(|(i, n)| (i as u8, n.clone())).collect()
}

fn effect_label(names: &[String], id: u8) -> String {
    if id == 255 {
        return "None".into();
    }
    if let Some(n) = names.get(id as usize).filter(|n| !n.is_empty()) {
        return n.clone();
    }
    if let Some((_, name)) = SPECIAL_EFFECTS.iter().find(|(k, _)| *k == id) {
        name.to_string()
    } else {
        format!("Special effect #{id}")
    }
}

/// What the retail rows suggest about each bit of the item flag byte (+0x20); none is emulator-tested.
const FLAG_BITS: [&str; 8] = [
    "Bit 0: set on most items that shops buy; clear on Sage's stone, War drum, medals and tokens",
    "Bit 1: set on the cheap medicines (herbs, antidotes) and on many shop materials; meaning unknown",
    "Bit 2: like bit 0 (set on most items that shops buy)",
    "Bit 3: set on rare items: seeds, Yggdrasil leaf and dew, Elfin elixir",
    "Bit 4: set on items that are not used up (Sage's stone, War drum, Prayer ring) and some equipment",
    "Bit 5: when clear, the item never sells (all 128 such retail items have sell price 0)",
    "Bit 6: set on late-game equipment and a few special items; meaning unknown",
    "Bit 7: set on items with a special use (Yggdrasil leaf, Pep pips, spell-casting swords and staves)",
];

const PARTY_BITS: &[(&str, u16)] = &[
    ("Hero", 0x001),
    ("Erik", 0x002),
    ("Veronica", 0x004),
    ("Serena", 0x008 | 0x100),
    ("Sylvando", 0x010),
    ("Rab", 0x020),
    ("Jade", 0x040),
    ("Hendrik", 0x080),
];

#[derive(Clone, Debug)]
struct CatalogEntry {
    cat: String,
    sub: String,
}

#[derive(Default)]
struct NewItemDialog {
    open: bool,
    template_row: usize,
    cat: String,
    sub: String,
    icon: String,
    name: String,
    description: String,
    buy_price: u32,
    attack: u16,
    defence: u8,
    error: Option<String>,
    /// true: a NEW row with its own id (tools/table_extend.py), false: take over an unused placeholder row
    as_new_row: bool,
    /// template browser: category chip + search text
    browse_cat: String,
    search: String,
    /// the name was typed by hand (picking another template keeps it)
    name_touched: bool,
}

/// "Look in 3D" views
const LOOK_BATTLE: usize = 0;
const LOOK_FIELD: usize = 1;
const LOOK_IMPORT: usize = 2;
const LOOK_HERO_BATTLE: usize = 3;
const LOOK_HERO_FIELD: usize = 4;

const BATTLE_REL: &str = "battlecmn/battle_item.json";

/// How wide names and descriptions may be: the widest line and most lines of any retail item, measured
/// with the menu font (the way the translation project sized its texts: a table column's text box is as
/// big as its biggest entry).
pub struct TextLimits {
    font: Option<crate::data::dialogues::GlyphFont>,
    name_w: f32,
    name_lines: usize,
    desc_w: f32,
    desc_lines: usize,
    /// the retail items that set the limits
    name_widest: String,
    desc_widest: String,
}

pub struct ItemsPanel {
    doc: Option<TableDoc>,
    tried_load: bool,
    model_refs: Vec<(i64, String)>,
    /// Keyed by `item.bxon` row index (matching `item_catalog.json`'s `"id"` field).
    catalog_by_row: HashMap<usize, CatalogEntry>,
    icon_cache: HashMap<String, Option<egui::TextureHandle>>,
    query: String,
    category: String,
    subcategory: String,
    base_only: bool,
    only_modified: bool,
    rows: Vec<usize>,
    filter_dirty: bool,
    selected: usize,
    // Draft text buffers so typing doesn't spam the undo stack one char at a time
    draft_for: Option<usize>,
    name_draft: String,
    desc_draft: String,
    effect_search: String,
    new_dialog: NewItemDialog,
    save_job: Option<Receiver<Result<String, String>>>,
    /// the save rebuilt item_catalog.json: re-read it here, in the loot picker and the level editor
    catalog_stale: bool,
    /// icon picker / PNG import (tools/item_icon.py)
    icon_filter: String,
    icon_png: String,
    icon_job: crate::ui::tool_job::ToolJob,
    icon_target: Option<(usize, String)>,
    icon_msg: String,
    icon_files: Option<Vec<String>>,
    /// weapon model from a sprite or 3D OBJ (tools/weapon_model.py)
    weapon_mode: usize,
    weapon_png: String,
    weapon_grip: [f32; 2],
    weapon_px: f32,
    weapon_orient: usize,
    weapon_obj: String,
    weapon_obj_scale: f32,
    weapon_obj_offset: [f32; 3],
    weapon_obj_rot: [f32; 3],
    weapon_obj_nearest: bool,
    weapon_obj_double_sided: bool,
    weapon_free: Option<serde_json::Value>,
    weapon_pick: usize,
    weapon_job: crate::ui::tool_job::ToolJob,
    weapon_kind: String,
    weapon_target: Option<usize>,
    weapon_msg: String,
    status: String,
    status_bad: bool,
    /// special-effect names from the game's own table (row N = effect id N)
    effect_names: Vec<String>,
    /// res_model3d codes by row (1070 -> w0100)
    model_codes: Vec<String>,
    /// model file name -> exists in game_data/romfs/3d/model
    pack_exists: HashMap<String, bool>,
    look: super::items_look::LookPreview,
    /// LOOK_* : which picture the "Look in 3D" viewport shows
    look_view: usize,
    /// the look view was picked for this kind of item (weapons start on the character)
    look_view_for: Option<bool>,
    hero: super::items_hero::HeroPreview,
    /// the model picker window: Some(true) for the battle model, Some(false) for the field model
    model_pick: Option<bool>,
    model_picker: super::items_pick::Picker,
    /// the items using each model file, after this many edits
    owners: (Option<usize>, HashMap<String, Vec<(usize, String)>>),
    /// battlecmn/battle_item: how each item works in a fight (row N belongs to item row N)
    bdoc: Option<TableDoc>,
    /// battlecmn/battle_Message rows: (battle_Text row, alternative row)
    battle_msgs: Vec<(u16, u16)>,
    /// battle_Text row -> (string offset in the text bank, text)
    battle_text: HashMap<usize, (u64, String)>,
    /// spell id -> name (gamecmn/battle_act_text row 332 + id), for battle effect 39
    spell_names: Vec<String>,
    spell_search: String,
    /// (item row, party member) chosen for the character preview; otherwise picked from equip_mask
    look_who: Option<(usize, usize)>,
    pub(super) costume: super::items_costume::CostumePanel,
    /// which table each edit went to, oldest first, for undo and redo
    undo_order: Vec<Table>,
    redo_order: Vec<Table>,
    msg_search: String,
    /// (text bank, string offset) to open in the Game text editor
    jump_text: Option<(String, Option<u64>)>,
    text_limits: Option<TextLimits>,
    look_search: String,
    /// (model name, longest side) of the last retail model shown, to compare imports against
    ref_len: Option<(String, f32)>,
    sprite_tex: super::items_look::SpriteTex,
    /// DQXI_START_QUERY / navigation: a row number or a name to select once the table is open
    /// ("new:<row>" opens the New item dialog on that template)
    pending_select: Option<String>,
}

impl Default for ItemsPanel {
    fn default() -> Self {
        Self {
            doc: None,
            tried_load: false,
            model_refs: Vec::new(),
            catalog_by_row: HashMap::new(),
            icon_cache: HashMap::new(),
            query: String::new(),
            category: "All".into(),
            subcategory: "All".into(),
            base_only: true,
            only_modified: false,
            rows: Vec::new(),
            filter_dirty: true,
            selected: 0,
            draft_for: None,
            name_draft: String::new(),
            desc_draft: String::new(),
            effect_search: String::new(),
            new_dialog: NewItemDialog::default(),
            save_job: None,
            catalog_stale: false,
            icon_filter: String::new(),
            icon_png: String::new(),
            icon_job: Default::default(),
            icon_target: None,
            icon_msg: String::new(),
            icon_files: None,
            weapon_mode: 0,
            weapon_png: String::new(),
            weapon_grip: [3.0, 3.0],
            weapon_px: 0.06,
            weapon_orient: 0,
            weapon_obj: String::new(),
            weapon_obj_scale: 1.0,
            weapon_obj_offset: [0.0; 3],
            weapon_obj_rot: [0.0; 3],
            weapon_obj_nearest: false,
            weapon_obj_double_sided: false,
            weapon_free: None,
            weapon_pick: 0,
            weapon_job: Default::default(),
            weapon_kind: String::new(),
            weapon_target: None,
            weapon_msg: String::new(),
            status: String::new(),
            status_bad: false,
            effect_names: Vec::new(),
            model_codes: Vec::new(),
            pack_exists: HashMap::new(),
            look: Default::default(),
            look_view: LOOK_BATTLE,
            look_view_for: None,
            hero: Default::default(),
            model_pick: None,
            model_picker: Default::default(),
            owners: Default::default(),
            bdoc: None,
            battle_msgs: Vec::new(),
            battle_text: HashMap::new(),
            spell_names: Vec::new(),
            spell_search: String::new(),
            look_who: None,
            costume: Default::default(),
            undo_order: Vec::new(),
            redo_order: Vec::new(),
            msg_search: String::new(),
            jump_text: None,
            text_limits: None,
            look_search: String::new(),
            ref_len: None,
            sprite_tex: None,
            pending_select: None,
        }
    }
}

impl ItemsPanel {
    /// The selected item when it is a weapon (icon w_...): (row, name), for the Playtest panel's equip-look switch.
    pub fn selected_weapon(&self) -> Option<(usize, String)> {
        let doc = self.doc.as_ref()?;
        let icon = doc.text_value(self.selected, &field_by(doc, "icon")?);
        if !icon.starts_with("w_") {
            return None;
        }
        let name = field_by(doc, "name").map(|f| doc.text_value(self.selected, &f)).unwrap_or_default();
        Some((self.selected, name.split_whitespace().collect::<Vec<_>>().join(" ")))
    }

    pub fn request(&mut self, query: &str) {
        self.pending_select = Some(query.trim().to_string());
    }

    fn apply_pending_select(&mut self) {
        let Some(q) = self.pending_select.take() else { return };
        let Some(doc) = &self.doc else { return };
        let (new, q) = match q.strip_prefix("new:") {
            Some(rest) => (true, rest.to_string()),
            None => (false, q),
        };
        let row = q.parse::<usize>().ok().filter(|r| *r < doc.row_count()).or_else(|| {
            let ql = q.to_lowercase();
            let f = field_by(doc, "name")?;
            (0..doc.row_count()).find(|&r| doc.text_value(r, &f).split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase() == ql)
        });
        if let Some(r) = row {
            self.selected = r;
            self.draft_for = None;
            if new {
                self.open_new_dialog(r);
            }
        }
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn modified_cells(&self) -> usize {
        let mut n = self.costume.changed();
        for doc in [&self.doc, &self.bdoc].into_iter().flatten() {
            if !doc.has_changes() {
                continue;
            }
            for row in 0..doc.row_count() {
                for field in doc.fields() {
                    if doc.is_dirty(row, field) {
                        n += 1;
                    }
                }
            }
        }
        n
    }

    pub fn items_doc(&self) -> Option<&TableDoc> {
        self.doc.as_ref()
    }

    /// res_model3d names by row
    pub fn model_names(&self) -> &[String] {
        &self.model_codes
    }

    pub fn can_undo(&self) -> bool {
        self.edits().iter().any(|e| e.1 > 0)
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_order.is_empty()
    }

    fn edits(&self) -> [(Table, usize); 3] {
        let n = |d: &Option<TableDoc>| d.as_ref().map_or(0, |d| d.edit_count());
        [(Table::Items, n(&self.doc)), (Table::Battle, n(&self.bdoc)), (Table::Costumes, self.costume.edit_count())]
    }

    /// Notes the edits made since the last call.
    fn sync_order(&mut self) {
        for (table, n) in self.edits() {
            let known = self.undo_order.iter().filter(|t| **t == table).count();
            for _ in known..n {
                self.undo_order.push(table);
                self.redo_order.clear();
            }
            for _ in n..known {
                let at = self.undo_order.iter().rposition(|t| *t == table).expect("counted above");
                self.undo_order.remove(at);
            }
        }
    }

    /// Takes back the last edit of any table (`back`), or makes it again.
    fn step(&mut self, back: bool) {
        self.sync_order();
        let Some(table) = (if back { self.undo_order.pop() } else { self.redo_order.pop() }) else { return };
        let doc = |d: &mut Option<TableDoc>| d.as_mut().is_some_and(|d| if back { d.undo() } else { d.redo() });
        let done = match table {
            Table::Items => doc(&mut self.doc),
            Table::Battle => doc(&mut self.bdoc),
            Table::Costumes if back => self.costume.undo(),
            Table::Costumes => self.costume.redo(),
        };
        if done {
            if back { self.redo_order.push(table) } else { self.undo_order.push(table) }
        }
        self.draft_for = None;
        self.filter_dirty = true;
    }

    fn battle_row_ok(&self, row: usize) -> bool {
        self.bdoc.as_ref().is_some_and(|d| row < d.row_count())
    }

    fn ensure_loaded(&mut self, dirs: &crate::utils::Dirs, data: &mut crate::app::Data) {
        if self.tried_load {
            return;
        }
        self.tried_load = true;
        self.doc = TableDoc::open(dirs, ITEM_REL);
        self.bdoc = TableDoc::open(dirs, BATTLE_REL);
        self.costume.ensure(&dirs.root);
        (self.battle_msgs, self.battle_text) = load_battle_messages(&dirs.root);
        self.spell_names = load_spell_names(&dirs.root);
        self.model_refs = data.tables.reference_options(dirs, "gamecmn/res_model3d.json");
        self.catalog_by_row = load_catalog_meta(&dirs.root);
        self.effect_names = super::items_info::load_effect_names(&dirs.root);
        self.model_codes = super::items_info::load_model_codes(&dirs.root);
        self.filter_dirty = true;
        if let Some(doc) = &self.doc
            && let Some(id_f) = field_by(doc, "id")
                && let Some(first) = (0..doc.row_count()).find(|&r| int_val(doc, r, &id_f) != 0) {
                    self.selected = first;
                }
    }

    fn classify_row(&self, doc: &TableDoc, row: usize) -> (String, String) {
        if let Some(entry) = self.catalog_by_row.get(&row) {
            return (entry.cat.clone(), entry.sub.clone());
        }
        // Fallback for newly created items or entries missing from item_catalog.json
        let icon = field_by(doc, "icon").map(|f| doc.text_value(row, &f)).unwrap_or_default();
        let atk = field_by(doc, "attack").map(|f| int_val(doc, row, &f)).unwrap_or(0);
        let def = field_by(doc, "defence").map(|f| int_val(doc, row, &f)).unwrap_or(0);
        let grp = field_by(doc, "group").map(|f| int_val(doc, row, &f)).unwrap_or(0);
        if icon.starts_with("w_") || atk > 0 {
            ("Weapons".into(), "Weapon".into())
        } else if icon.starts_with("a_") || icon.starts_with("s_") || icon.starts_with("h_") || def > 0 {
            ("Armour".into(), "Armour".into())
        } else if icon.starts_with("i_acc") {
            ("Accessories".into(), "Accessory".into())
        } else if icon.starts_with("i_use") || grp == 37 || grp == 39 || grp == 45 {
            ("Consumables".into(), "Consumable".into())
        } else if icon.starts_with("i_mat") {
            ("Materials".into(), "Material".into())
        } else if icon.starts_with("i_rec") || grp == 7 {
            ("Recipes".into(), "Recipe".into())
        } else if icon.starts_with("i_key") || icon.starts_with("i_imp") {
            ("Key Items".into(), "Key Item".into())
        } else {
            ("Materials".into(), "Other".into())
        }
    }

    fn icon_tex(&mut self, ctx: &egui::Context, root: &Path, icon_stem: &str) -> Option<egui::TextureHandle> {
        if icon_stem.is_empty() {
            return None;
        }
        if let Some(cached) = self.icon_cache.get(icon_stem) {
            return cached.clone();
        }
        let path = root.join("game_assets/textures/ui/item").join(format!("{icon_stem}.png"));
        let handle = crate::utils::decode_image(&path, None)
            .ok()
            .map(|img| ctx.load_texture(format!("item_ed_icon/{icon_stem}"), img, egui::TextureOptions::NEAREST));
        self.icon_cache.insert(icon_stem.to_string(), handle.clone());
        handle
    }

    fn sync_drafts(&mut self) {
        if self.draft_for == Some(self.selected) {
            return;
        }
        let Some(doc) = &self.doc else { return };
        self.draft_for = Some(self.selected);
        self.name_draft = field_by(doc, "name")
            .map(|f| doc.text_value(self.selected, &f))
            .unwrap_or_default();
        self.desc_draft = field_by(doc, "description")
            .map(|f| doc.text_value(self.selected, &f))
            .unwrap_or_default();
    }

    fn rebuild_rows(&mut self) {
        self.filter_dirty = false;
        self.rows.clear();
        let Some(doc) = &self.doc else { return };
        let q = self.query.trim().to_lowercase();
        let f_id = field_by(doc, "id");
        let f_name = field_by(doc, "name");
        let f_desc = field_by(doc, "description");
        let f_icon = field_by(doc, "icon");
        let f_upg = field_by(doc, "upgrade_level");

        for row in 0..doc.row_count() {
            let id = f_id.as_ref().map(|f| int_val(doc, row, f)).unwrap_or(0);
            if id == 0 {
                continue;
            }
            let dirty = row_is_dirty(doc, row);
            if self.only_modified && !dirty {
                continue;
            }
            let upg = f_upg.as_ref().map(|f| int_val(doc, row, f)).unwrap_or(0);
            if self.base_only && upg > 0 && !self.only_modified {
                continue;
            }
            let (cat, sub) = self.classify_row(doc, row);
            if self.category != "All" && cat != self.category {
                continue;
            }
            if self.subcategory != "All" && sub != self.subcategory {
                continue;
            }
            if !q.is_empty() {
                let name = f_name.as_ref().map(|f| doc.text_value(row, f)).unwrap_or_default();
                let desc = f_desc.as_ref().map(|f| doc.text_value(row, f)).unwrap_or_default();
                let icon = f_icon.as_ref().map(|f| doc.text_value(row, f)).unwrap_or_default();
                let hit = name.to_lowercase().contains(&q)
                    || desc.to_lowercase().contains(&q)
                    || icon.to_lowercase().contains(&q)
                    || id.to_string().contains(&q);
                if !hit {
                    continue;
                }
            }
            self.rows.push(row);
        }
    }

    fn open_new_dialog(&mut self, template_row: usize) {
        if self.doc.is_none() {
            return;
        }
        self.new_dialog = NewItemDialog {
            open: true,
            as_new_row: self.doc.as_ref().is_some_and(|d| new_rows_left(d) > 0),
            ..Default::default()
        };
        self.apply_template(template_row);
        let cat = self.new_dialog.cat.clone();
        self.new_dialog.browse_cat = cat;
    }

    /// Fill the new-item form from a template row; a name typed by hand stays.
    fn apply_template(&mut self, template_row: usize) {
        let Some(doc) = &self.doc else { return };
        let (cat, sub) = self.classify_row(doc, template_row);
        let one_line = |s: String| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let name = field_by(doc, "name").map(|f| one_line(doc.text_value(template_row, &f))).unwrap_or_default();
        let desc = field_by(doc, "description").map(|f| doc.text_value(template_row, &f)).unwrap_or_default();
        let icon = field_by(doc, "icon").map(|f| doc.text_value(template_row, &f)).unwrap_or_default();
        let buy = field_by(doc, "buy_price").map(|f| int_val(doc, template_row, &f).max(0) as u32).unwrap_or(0);
        let atk = field_by(doc, "attack").map(|f| int_val(doc, template_row, &f).clamp(0, 400) as u16).unwrap_or(0);
        let def = field_by(doc, "defence").map(|f| int_val(doc, template_row, &f).clamp(0, 255) as u8).unwrap_or(0);
        let d = &mut self.new_dialog;
        d.template_row = template_row;
        d.cat = cat;
        d.sub = sub;
        d.icon = icon;
        if !d.name_touched {
            d.name = if name.is_empty() { "New item".into() } else { format!("{name} II") };
        }
        d.description = desc;
        d.buy_price = buy;
        d.attack = atk;
        d.defence = def;
        d.error = None;
    }

    fn poll_save(&mut self) {
        let done = self.save_job.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(result) = done {
            self.save_job = None;
            self.costume.saved(result.is_ok());
            match result {
                Ok(msg) => {
                    self.status = msg;
                    self.status_bad = false;
                    self.catalog_stale = true;
                }
                Err(err) => {
                    self.status = err;
                    self.status_bad = true;
                }
            }
        }
    }

    fn start_save(&mut self, root: &Path) {
        // the item table always (it feeds the item catalog), the battle table when it changed
        let mut jobs: Vec<(&'static str, Vec<u8>)> = Vec::new();
        for (rel, doc) in [(ITEM_REL, &self.doc), (BATTLE_REL, &self.bdoc)] {
            let Some(doc) = doc else { continue };
            if rel == BATTLE_REL && !doc.has_changes() {
                continue;
            }
            if let Some(error) = doc.validation_error() {
                self.status = format!("Cannot save: {error}");
                self.status_bad = true;
                return;
            }
            jobs.push((rel, doc.bytes.clone()));
        }
        match self.costume.start_save() {
            Ok(Some(bytes)) => jobs.push((super::items_costume::REL, bytes)),
            Ok(None) => {}
            Err(e) => {
                self.status = format!("Cannot save: {e}");
                self.status_bad = true;
                return;
            }
        }
        let mut outs = Vec::new();
        for (rel, bytes) in &jobs {
            let out = root.join("build").join("table_edits").join(rel).with_extension("bxon");
            if let Some(parent) = out.parent()
                && std::fs::create_dir_all(parent).is_err()
            {
                self.status = format!("Cannot create {}", parent.display());
                self.status_bad = true;
                return;
            }
            if let Err(err) = std::fs::write(&out, bytes) {
                self.status = format!("Cannot write {}: {err}", out.display());
                self.status_bad = true;
                return;
            }
            outs.push((*rel, out));
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.save_job = Some(rx);
        self.status = "Saving to the mod\u{2026}".into();
        self.status_bad = false;
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            // the pack rebuild runs in-process (dqxi_formats::modfs, the Rust port of `table_edit.py save-mod`)
            let mut lines = Vec::new();
            let mut failed = None;
            for (rel, out) in &outs {
                let result = std::fs::read(out)
                    .map_err(|e| format!("cannot read {}: {e}", out.display()))
                    .and_then(|data| dqxi_formats::modfs::save_mod(&root, rel, &data, None));
                match result {
                    Ok(line) => {
                        if *rel == ITEM_REL {
                            // names for the loot picker / chest summaries (docs/agents/EDITOR_GAPS_PLAN.md 5.4)
                            let _ = dqxi_formats::editor_index::item_catalog(&root, Some(out));
                        }
                        lines.push(line);
                    }
                    Err(e) => {
                        failed = Some(format!("Pack rebuild failed ({rel}): {e}"));
                        break;
                    }
                }
            }
            let message = match failed {
                Some(e) => Err(e),
                None => Ok(format!("Saved: {}", lines.join("; "))),
            };
            let _ = tx.send(message);
        });
    }
}

pub fn undo_active(app: &mut ViewerApp) {
    app.panels.items.step(true);
}

pub fn redo_active(app: &mut ViewerApp) {
    app.panels.items.step(false);
}

pub fn save_active(app: &mut ViewerApp) {
    if app.panels.items.save_job.is_none() && app.panels.items.modified_cells() > 0 {
        let root = app.dirs.root.clone();
        app.panels.items.start_save(&root);
    }
}

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    if !app.data().is_some_and(|d| d.tables.ready) {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("Indexing game tables\u{2026}"));
        });
        return;
    }
    let dirs = app.dirs.clone();
    if let Some(data) = app.data.as_mut() {
        app.panels.items.ensure_loaded(&dirs, data);
    }
    app.panels.items.poll_save();
    app.panels.items.sync_order();
    if std::mem::take(&mut app.panels.items.catalog_stale) {
        let root = app.dirs.root.clone();
        app.panels.items.catalog_by_row = load_catalog_meta(&root);
        crate::ui::panels::loot_ui::reload_catalog(&root);
        crate::ui::panels::editor::reload_item_names(&root);
        app.panels.items.filter_dirty = true;
    }
    poll_icon_job(&mut app.panels.items, ui.ctx());
    poll_weapon_job(&mut app.panels.items, ui.ctx());
    if app.panels.items.save_job.is_some() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
    }
    if app.panels.items.doc.is_none() {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("Could not open syscmn/item.json (check game_assets/tables/packs/syscmn/item.json)."));
        });
        return;
    }
    if app.panels.items.filter_dirty {
        app.panels.items.rebuild_rows();
    }
    app.panels.items.apply_pending_select();
    app.panels.items.sync_drafts();

    let ctx = ui.ctx().clone();
    let mut open_raw_table = false;
    let mut jump_model: Option<String> = None;
    let renderer = app.renderer.clone();

    // -- Top action bar ------------------------------------------------------
    let bar = egui::Frame::new()
        .fill(theme::BG_RAISED)
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let panel = &mut app.panels.items;
                if !panel.status.is_empty() {
                    let col = if panel.status_bad { theme::ERR } else { theme::OK };
                    ui.label(egui::RichText::new(&panel.status).color(col).size(12.0));
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let dirty_cells = panel.modified_cells();
                    let dirty = dirty_cells > 0;
                    let saving = panel.save_job.is_some();
                    let save_btn = theme::save_button(dirty_cells, saving);
                    if ui
                        .add_enabled(dirty && !saving, save_btn)
                        .on_hover_text("Write patched syscmn/item.bxon and rebuild mod/romfs/syscmn.pack  (Ctrl+S)")
                        .clicked()
                    {
                        panel.start_save(&dirs.root);
                    }
                    icons::icon_menu_button(ui, "items_more_menu", Icon::More, None, "More item table actions", |ui| {
                        if ui.add_enabled(dirty, egui::Button::new("Revert all changes").frame(false)).clicked() {
                            for doc in [&mut panel.doc, &mut panel.bdoc].into_iter().flatten() {
                                doc.revert();
                            }
                            panel.costume.revert();
                            panel.draft_for = None;
                            panel.filter_dirty = true;
                            panel.status = "Reverted all item edits".into();
                            panel.status_bad = false;
                            ui.close();
                        }
                        if ui.add(egui::Button::new("Open raw table in Tables\u{2026}").frame(false)).clicked() {
                            open_raw_table = true;
                            ui.close();
                        }
                    });
                    icons::vsep(ui);
                    if icons::icon_button(ui, Icon::Redo, false, panel.can_redo(), "Redo  (Ctrl+Y)").clicked() {
                        panel.step(false);
                    }
                    if icons::icon_button(ui, Icon::Undo, false, panel.can_undo(), "Undo  (Ctrl+Z)").clicked() {
                        panel.step(true);
                    }
                });
            });
        });
    let br = bar.response.rect;
    ui.painter().line_segment([egui::pos2(br.left(), br.bottom()), egui::pos2(br.right(), br.bottom())], egui::Stroke::new(1.0, theme::BORDER));

    // -- Left categorized icon-card browser (matching loot_ui.rs) ------------
    let panel = egui::Panel::left("items_master_list")
        .resizable(true)
        .default_size(450.0)
        .min_size(270.0)
        .max_size(680.0)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(10)));
    LIST_DOCK.show(ui, panel, |ui| {
            LIST_DOCK.header(ui, |ui| {
                let panel = &mut app.panels.items;
                let free_slots = panel.doc.as_ref().map(|d| d.free_rows().len()).unwrap_or(0);
                let new_left = panel.doc.as_ref().map(new_rows_left).unwrap_or(0);
                let tip = if free_slots + new_left > 0 {
                    format!(
                        "Create a new item, starting as a copy of the selected one (type, icon, stats)\nRoom for {} more: {new_left} new rows with their own id and {free_slots} unused placeholder rows of the game",
                        new_left + free_slots
                    )
                } else {
                    "No room left: the save cannot track more items and there are no unused placeholder slots".into()
                };
                if ui.add_enabled(free_slots + new_left > 0, theme::new_button("Item")).on_hover_text(tip).clicked() {
                    let tpl = panel.selected;
                    panel.open_new_dialog(tpl);
                }
            });
            let panel = &mut app.panels.items;

            // 1. Search + Base-only toggle
            if super::asset_chrome::search_bar(ui, &mut panel.query, "Search name, description, or #ID…") {
                panel.filter_dirty = true;
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui
                    .checkbox(&mut panel.base_only, "Base items only (hide +1/+2/+3)")
                    .on_hover_text("Hide forged +1, +2, +3 equipment tiers; switch tiers in the inspector header")
                    .changed()
                {
                    panel.filter_dirty = true;
                }
                let mod_count = panel.modified_cells();
                if mod_count > 0 || panel.only_modified {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let lbl = egui::RichText::new("\u{25cf} Edited").size(11.5).color(theme::ACCENT);
                        if ui.selectable_label(panel.only_modified, lbl).clicked() {
                            panel.only_modified = !panel.only_modified;
                            panel.filter_dirty = true;
                        }
                    });
                }
            });

            ui.add_space(4.0);

            // 2. Clean single-row Category + Subcategory dropdowns
            let mut subcats: Vec<String> = Vec::new();
            if panel.category != "All" {
                for entry in panel.catalog_by_row.values() {
                    if entry.cat == panel.category && !subcats.contains(&entry.sub) {
                        subcats.push(entry.sub.clone());
                    }
                }
                subcats.sort();
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let has_sub = subcats.len() > 1;
                let half_w = if has_sub {
                    ((ui.available_width() - 10.0) * 0.5).max(110.0)
                } else {
                    ui.available_width().max(140.0)
                };
                egui::ComboBox::from_id_salt("item_cat_combo")
                    .selected_text(format!("Category: {}", panel.category))
                    .width(half_w)
                    .show_ui(ui, |ui| {
                        for &cat in CATEGORIES {
                            if ui.selectable_label(panel.category == cat, cat).clicked() && panel.category != cat {
                                panel.category = cat.to_string();
                                panel.subcategory = "All".into();
                                panel.filter_dirty = true;
                            }
                        }
                    });
                if has_sub {
                    egui::ComboBox::from_id_salt("item_sub_combo")
                        .selected_text(format!("Type: {}", panel.subcategory))
                        .width(half_w)
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(panel.subcategory == "All", "All").clicked() {
                                panel.subcategory = "All".into();
                                panel.filter_dirty = true;
                            }
                            for sub in &subcats {
                                if ui.selectable_label(panel.subcategory == *sub, sub).clicked() {
                                    panel.subcategory = sub.clone();
                                    panel.filter_dirty = true;
                                }
                            }
                        });
                }
            });

            ui.add_space(2.0);
            ui.label(theme::faint_label(format!("{} items", panel.rows.len())));
            ui.separator();

            // 4. Virtualized 1- or 2-column icon card grid
            let list_w = ui.available_width();
            let cols = if list_w >= 400.0 { 2 } else { 1 };
            let card_h = 52.0;
            let gap = 6.0;
            let card_w = ((list_w - (cols as f32 - 1.0) * gap) / cols as f32).max(140.0);
            let row_count = panel.rows.len().div_ceil(cols);

            if panel.rows.is_empty() {
                ui.add_space(16.0);
                ui.label(theme::faint_label("No items match this filter."));
                return;
            }

            let rows_snapshot = panel.rows.clone();
            let selected_row = panel.selected;
            let mut newly_selected: Option<usize> = None;
            let mut scroll_row: Option<usize> = None;

            if !ui.ctx().egui_wants_keyboard_input() && !rows_snapshot.is_empty() {
                if cols == 1 {
                    if let Some((row, pos)) = crate::ui::list_nav(ui.ctx(), &rows_snapshot, Some(&selected_row)) {
                        newly_selected = Some(row);
                        scroll_row = Some(pos);
                    }
                } else {
                    let (left, right, up, down, pu, pd, home, end) = ui.ctx().input(|i| {
                        (
                            i.key_pressed(egui::Key::ArrowLeft),
                            i.key_pressed(egui::Key::ArrowRight),
                            i.key_pressed(egui::Key::ArrowUp),
                            i.key_pressed(egui::Key::ArrowDown),
                            i.key_pressed(egui::Key::PageUp),
                            i.key_pressed(egui::Key::PageDown),
                            i.key_pressed(egui::Key::Home),
                            i.key_pressed(egui::Key::End),
                        )
                    });
                    if left || right || up || down || pu || pd || home || end {
                        let last = rows_snapshot.len() - 1;
                        let cur = rows_snapshot.iter().position(|&r| r == selected_row).unwrap_or(0);
                        let next_pos = if home {
                            0
                        } else if end {
                            last
                        } else if left {
                            cur.saturating_sub(1)
                        } else if right {
                            (cur + 1).min(last)
                        } else if up {
                            cur.saturating_sub(cols)
                        } else if down {
                            (cur + cols).min(last)
                        } else if pu {
                            cur.saturating_sub(cols * 10)
                        } else {
                            (cur + cols * 10).min(last)
                        };
                        newly_selected = Some(rows_snapshot[next_pos]);
                        scroll_row = Some(next_pos / cols);
                    }
                }
            }

            crate::ui::show_rows_scrolled(
                ui,
                "items_card_grid_scroll",
                card_h,
                4.0,
                row_count,
                scroll_row,
                |ui, row_range| {
                    for r in row_range {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for c in 0..cols {
                                let pos = r * cols + c;
                                let Some(&row) = rows_snapshot.get(pos) else { break };
                                let Some(doc) = panel.doc.as_ref() else { break };
                                let dirty = row_is_dirty(doc, row);
                                // game names can hold line breaks ("Strong\nantidote"); one line reads better in a card
                                let raw_name = field_by(doc, "name").map(|f| doc.text_value(row, &f).split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
                                let raw_name = if raw_name.is_empty() { "Unnamed item".to_string() } else { raw_name };
                                let icon_stem = field_by(doc, "icon").map(|f| doc.text_value(row, &f)).unwrap_or_default();
                                let upg = field_by(doc, "upgrade_level").map(|f| int_val(doc, row, &f)).unwrap_or(0);
                                let atk = field_by(doc, "attack").map(|f| int_val(doc, row, &f)).unwrap_or(0);
                                let def = field_by(doc, "defence").map(|f| int_val(doc, row, &f)).unwrap_or(0);
                                let buy = field_by(doc, "buy_price").map(|f| int_val(doc, row, &f)).unwrap_or(0);
                                let (_cat, sub) = panel.classify_row(doc, row);

                                let title = if upg > 0 { format!("{raw_name} +{upg}") } else { raw_name };
                                let stat = if atk > 0 {
                                    format!("ATK {atk}")
                                } else if def > 0 {
                                    format!("DEF {def}")
                                } else if buy > 0 {
                                    format!("{buy} G")
                                } else {
                                    String::new()
                                };

                                let tex = panel.icon_tex(&ctx, &dirs.root, &icon_stem);
                                let is_sel = selected_row == row;
                                let fill = if is_sel {
                                    theme::ACCENT.linear_multiply(0.22)
                                } else {
                                    theme::BG_RAISED
                                };
                                let stroke = if is_sel {
                                    egui::Stroke::new(1.5, theme::ACCENT)
                                } else if dirty {
                                    egui::Stroke::new(1.0, theme::ACCENT_DIM)
                                } else {
                                    egui::Stroke::new(1.0, theme::BORDER)
                                };

                                let frame_resp = egui::Frame::new()
                                    .fill(fill)
                                    .stroke(stroke)
                                    .corner_radius(5.0)
                                    .inner_margin(egui::Margin::symmetric(6, 4))
                                    .show(ui, |ui| {
                                        ui.set_width((card_w - 15.0).max(120.0));
                                        ui.set_height(card_h - 10.0);
                                        ui.horizontal_centered(|ui| {
                                            draw_icon(ui, tex.as_ref(), 32.0);
                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 1.0;
                                                // lines as high as their text: at button height the card outgrows its row
                                                ui.spacing_mut().interact_size.y = 0.0;
                                                ui.horizontal(|ui| {
                                                    if dirty {
                                                        ui.label(egui::RichText::new("\u{25cf}").color(theme::ACCENT).size(10.0));
                                                    }
                                                    ui.add(
                                                        egui::Label::new(
                                                            egui::RichText::new(&title)
                                                                .color(if is_sel { theme::TEXT } else { theme::TEXT_DIM })
                                                                .size(12.5)
                                                                .strong(),
                                                        )
                                                        .truncate(),
                                                    );
                                                });
                                                ui.horizontal(|ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            egui::RichText::new(if stat.is_empty() { sub.to_string() } else { format!("{sub} \u{b7} {stat}") })
                                                                .color(theme::TEXT_FAINT)
                                                                .size(10.5),
                                                        )
                                                        .truncate(),
                                                    );
                                                });
                                            });
                                        });
                                    });
                                let resp = ui.interact(frame_resp.response.rect, ui.scope_id().with(("item_card", row)), egui::Sense::click());
                                if resp.hovered() && !is_sel {
                                    ui.painter().rect_stroke(frame_resp.response.rect, 5.0, egui::Stroke::new(1.0, theme::BORDER_LIGHT), egui::StrokeKind::Inside);
                                }
                                if resp.clicked() {
                                    newly_selected = Some(row);
                                }
                            }
                        });
                    }
                },
            );
            if let Some(r) = newly_selected {
                panel.selected = r;
            }
        });

    // -- Right detail inspector (type-aware cards!) --------------------------
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::same(14)))
        .show(ui, |ui| {
            let panel = &mut app.panels.items;
            let row = panel.selected;
            egui::ScrollArea::vertical().id_salt("items_detail_scroll").auto_shrink([false, false]).show(ui, |ui| {
                // very wide windows get a third column on the right: the item as the player sees it
                let full_w = ui.available_width();
                let preview_w = if full_w >= 1760.0 { (full_w * 0.24).clamp(420.0, 560.0) } else { 0.0 };
                // Cap the content width without growing past the viewport (set_max_width can widen the ui).
                let content_w = if preview_w > 0.0 {
                    (1560.0 + PREVIEW_GAP + preview_w).min(full_w - 16.0)
                } else {
                    full_w.min(1560.0)
                };
                ui.set_max_width(content_w.max(0.0));
                let Some(doc) = panel.doc.as_ref() else { return };
                let f_name = field_by(doc, "name");
                let f_desc = field_by(doc, "description");
                let f_icon = field_by(doc, "icon");
                let f_id = field_by(doc, "id");
                let f_buy = field_by(doc, "buy_price");
                let f_sell = field_by(doc, "sell_price");
                let f_group = field_by(doc, "group");
                let f_upg = field_by(doc, "upgrade_level");
                let f_atk = field_by(doc, "attack");
                let f_def = field_by(doc, "defence");
                let f_fmod = field_by(doc, "field_model");
                let f_bmod = field_by(doc, "battle_model");
                let f_mvar = field_by(doc, "model_variant");

                let cur_name = f_name.as_ref().map(|f| doc.text_value(row, f)).unwrap_or_default();
                let cur_icon = f_icon.as_ref().map(|f| doc.text_value(row, f)).unwrap_or_default();
                let cur_desc = f_desc.as_ref().map(|f| doc.text_value(row, f)).unwrap_or_default();
                let cur_id = f_id.as_ref().map(|f| int_val(doc, row, f)).unwrap_or(0);
                let cur_upg = f_upg.as_ref().map(|f| int_val(doc, row, f)).unwrap_or(0);
                let cur_atk = f_atk.as_ref().map(|f| int_val(doc, row, f)).unwrap_or(0);
                let cur_def = f_def.as_ref().map(|f| int_val(doc, row, f)).unwrap_or(0);
                let cur_buy = f_buy.as_ref().map(|f| int_val(doc, row, f)).unwrap_or(0);
                let cur_sell = f_sell.as_ref().map(|f| int_val(doc, row, f)).unwrap_or(0);
                // same rule as "+ New Item": a free placeholder row or room for a new row
                let free_slots = doc.free_rows().len() + new_rows_left(doc);
                let (cat, sub) = panel.classify_row(doc, row);
                let summary = {
                    let g = |n: &str| field_by(doc, n).map(|f| int_val(doc, row, &f));
                    let mut parts = Vec::new();
                    if let Some(e) = g("use_effect").filter(|e| *e != 0) {
                        parts.push(super::items_info::use_sentence(e, g("use_amount").unwrap_or(0), g("use_variance").unwrap_or(0), g("use_target").unwrap_or(0)));
                        match g("used_up_chance") {
                            Some(100) => parts.push("used up".into()),
                            Some(0) => parts.push("never used up".into()),
                            Some(c) => parts.push(format!("breaks {c}% of the time")),
                            None => {}
                        }
                    }
                    if let Some(slot) = g("equip_slot").filter(|s| *s != 255) {
                        parts.push(format!("equipped in: {}", super::items_info::slot_name(slot)));
                    }
                    parts.join(" \u{b7} ")
                };

                // Determine which cards/fields apply to this item's type
                let is_weapon = cat == "Weapons";
                let is_armour = cat == "Armour";
                let is_accessory = cat == "Accessories";
                let is_equip = is_weapon || is_armour || is_accessory;
                let show_prices = !matches!(cat.as_str(), "Key Items" | "Recipes") || cur_buy > 0 || cur_sell > 0;
                let show_attack = is_weapon || cur_atk > 0;
                let show_defence = is_armour || is_accessory || cur_def > 0;
                // only what is held in the hand has a model of its own; clothes change the character (Costume)
                let show_models = kind_has_model(doc, row);
                let show_costume = super::items_costume::slot_of(doc, row).is_some();

                // Detect forge upgrade family (+0..+3 consecutive rows sharing the same name)
                let forge_base = row.saturating_sub(cur_upg.clamp(0, 3) as usize);
                let forge_group: Vec<(usize, i64)> = if is_equip {
                    if let (Some(fnm), Some(fup)) = (&f_name, &f_upg) {
                        (0..4usize)
                            .filter_map(|k| {
                                let r = forge_base + k;
                                if r < doc.row_count() && doc.text_value(r, fnm) == cur_name && int_val(doc, r, fup) == k as i64 {
                                    Some((r, k as i64))
                                } else {
                                    None
                                }
                            })
                            .collect()
                    } else {
                        Vec::new()
                    }
                } else {
                    Vec::new()
                };

                let header_tex = panel.icon_tex(&ctx, &dirs.root, &cur_icon);

                // -- Header with 48×48 live icon preview ---------------------
                ui.horizontal(|ui| {
                    draw_icon(ui, header_tex.as_ref(), 48.0);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let heading = if cur_upg > 0 { format!("{cur_name} +{cur_upg}") } else { cur_name.clone() };
                        let mut tip = format!("Item #{cur_id} \u{b7} table row {row}");
                        if !cur_icon.is_empty() {
                            tip.push_str(&format!("\nIcon file: {cur_icon}"));
                        }
                        ui.label(theme::heading(if heading.is_empty() { "Unnamed item".to_string() } else { heading })).on_hover_text(&tip);
                        let crumb = if cat == sub || sub.is_empty() { cat.to_string() } else { format!("{cat} \u{203a} {sub}") };
                        ui.label(egui::RichText::new(crumb).color(theme::ACCENT).size(12.0)).on_hover_text(tip);
                        if !summary.is_empty() {
                            ui.label(theme::faint_label(summary.as_str()));
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(free_slots > 0, egui::Button::new("Clone as new item"))
                            .on_hover_text(if free_slots > 0 {
                                "Create a new item starting from this one's type, stats and icon"
                            } else {
                                "No room left: the save cannot track more items and there are no unused placeholder slots"
                            })
                            .clicked()
                        {
                            panel.open_new_dialog(row);
                        }
                        let row_dirty = panel.doc.as_ref().is_some_and(|d| row_is_dirty(d, row))
                            || panel.bdoc.as_ref().is_some_and(|d| row < d.row_count() && row_is_dirty(d, row));
                        if row_dirty && crate::ui::widgets::btn_danger(ui, "Revert item").on_hover_text("Revert every field on this item back to retail").clicked() {
                            if let Some(doc) = panel.doc.as_mut() {
                                doc.revert_row(row);
                            }
                            if panel.battle_row_ok(row)
                                && let Some(d) = panel.bdoc.as_mut()
                            {
                                d.revert_row(row);
                            }
                            panel.draft_for = None;
                            panel.filter_dirty = true;
                        }
                    });
                });

                if forge_group.len() > 1 {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(theme::faint_label("Forge tier:"));
                        for (r, tier) in forge_group {
                            if ui.selectable_label(r == row, format!("+{tier}")).clicked() {
                                panel.selected = r;
                            }
                        }
                    });
                }
                ui.add_space(10.0);

                // Wide windows: what the item is (left) beside its numbers and look (right),
                // and on very wide ones the preview column beside both
                let split_top = ui.cursor().min;
                let split_w = ui.available_width();
                let (mut form_child, mut prev_child) = if preview_w > 0.0 {
                    let form_w = split_w - preview_w - PREVIEW_GAP;
                    let mk = |ui: &mut egui::Ui, x: f32, w: f32, salt: &str| {
                        ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(egui::Rect::from_min_size(egui::pos2(x, split_top.y), egui::vec2(w, f32::INFINITY)))
                                .layout(egui::Layout::top_down(egui::Align::Min))
                                .id_salt(salt),
                        )
                    };
                    (
                        Some(mk(ui, split_top.x, form_w, "items_form_area")),
                        Some(mk(ui, split_top.x + form_w + PREVIEW_GAP, preview_w, "items_preview_area")),
                    )
                } else {
                    (None, None)
                };
                let stacked_look = prev_child.is_some();
                if let Some(p) = prev_child.as_mut() {
                    let heading = if cur_upg > 0 { format!("{cur_name} +{cur_upg}") } else { cur_name.clone() };
                    let crumb = if cat == sub || sub.is_empty() { cat.to_string() } else { format!("{cat} \u{203a} {sub}") };
                    card(p, "Preview", |ui| {
                        item_preview(ui, header_tex.as_ref(), &heading, &crumb, show_prices.then_some((cur_buy, cur_sell)), &cur_desc, &summary);
                    });
                }
                let fui: &mut egui::Ui = match form_child.as_mut() {
                    Some(f) => f,
                    None => &mut *ui,
                };
                let mut cols = crate::ui::widgets::FormColumns::new(fui, 1180.0, 760.0);

                // -- Card 1: Identity & Text ---------------------------------
                card(cols.next_left(), "Identity & Text", |ui| {
                    let doc_name = f_name.as_ref().and_then(|f| panel.doc.as_ref().map(|d| d.text_value(row, f))).unwrap_or_default();
                    let doc_desc = f_desc.as_ref().and_then(|f| panel.doc.as_ref().map(|d| d.text_value(row, f))).unwrap_or_default();
                    let name_changed = panel.name_draft != doc_name;
                    let desc_changed = panel.desc_draft != doc_desc;

                    egui::Grid::new("item_text_grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                        ui.label(theme::dim_label("Name"));
                        ui.horizontal(|ui| {
                            // game names can hold a line break where they wrap in narrow menus ("Iron\nbroadsword");
                            // a single-line field would draw it as a missing-glyph box, so show it as a real second line
                            let rows = 1 + panel.name_draft.matches('\n').count();
                            let resp = ui
                                .add(egui::TextEdit::multiline(&mut panel.name_draft).desired_rows(rows).desired_width(320.0))
                                .on_hover_text("A line break here is where the game wraps the name in narrow menus. Enter adds one; delete it to keep the name on one line.");
                            let commit = resp.lost_focus() && name_changed;
                            if ((name_changed && crate::ui::widgets::btn_small(ui, "Apply").clicked()) || commit)
                                && let (Some(doc), Some(f)) = (panel.doc.as_mut(), f_name.as_ref()) {
                                    match doc.set(row, f, &Value::Text(panel.name_draft.clone())) {
                                        Ok(_) => {
                                            panel.status.clear();
                                            panel.status_bad = false;
                                            panel.filter_dirty = true;
                                        }
                                        Err(e) => {
                                            panel.status = e;
                                            panel.status_bad = true;
                                        }
                                    }
                                }
                            if let Some(f) = f_name.as_ref()
                                && revert_field_btn(ui, panel, row, f) {
                                    panel.draft_for = None;
                                }
                        });
                        ui.end_row();
                        ui.label("");
                        fit_note(ui, panel, &dirs.root, true);
                        ui.end_row();

                        ui.label(theme::dim_label("Description"));
                        ui.vertical(|ui| {
                            ui.horizontal_top(|ui| {
                                let resp = ui.add(
                                    egui::TextEdit::multiline(&mut panel.desc_draft)
                                        .desired_rows(3)
                                        .desired_width(440.0),
                                );
                                if let Some(f) = f_desc.as_ref()
                                    && revert_field_btn(ui, panel, row, f) {
                                        panel.draft_for = None;
                                    }
                                if desc_changed && resp.lost_focus()
                                    && let (Some(doc), Some(f)) = (panel.doc.as_mut(), f_desc.as_ref()) {
                                        let _ = doc.set(row, f, &Value::Text(panel.desc_draft.clone()));
                                    }
                            });
                            if desc_changed {
                                ui.horizontal(|ui| {
                                    if crate::ui::widgets::btn_small(ui, "Apply description").clicked()
                                        && let (Some(doc), Some(f)) = (panel.doc.as_mut(), f_desc.as_ref()) {
                                            match doc.set(row, f, &Value::Text(panel.desc_draft.clone())) {
                                                Ok(_) => {
                                                    panel.status.clear();
                                                    panel.status_bad = false;
                                                }
                                                Err(e) => {
                                                    panel.status = e;
                                                    panel.status_bad = true;
                                                }
                                            }
                                        }
                                    ui.label(theme::faint_label("Shown in the 2-3 line help box in-game"));
                                });
                            }
                            fit_note(ui, panel, &dirs.root, false);
                        });
                        ui.end_row();

                        if let Some(f) = f_icon.as_ref() {
                            ui.label(theme::dim_label("Icon"));
                            icon_row(ui, panel, &ctx, &dirs.root, row, f);
                            ui.end_row();
                        }
                    });
                });

                // -- Card: what the item is and what using it does -------------
                let bf = panel.doc.as_ref().map(|d| {
                    (
                        field_by(d, "item_kind"),
                        field_by(d, "equip_slot"),
                        field_by(d, "use_effect"),
                        field_by(d, "use_amount"),
                        field_by(d, "use_variance"),
                        field_by(d, "use_target"),
                        field_by(d, "not_in_battle"),
                        field_by(d, "used_up_chance"),
                    )
                });
                if let Some((f_kind, f_slot, f_use, f_amt, f_var, f_tgt, f_nib, f_used)) = bf {
                    card(cols.next_left(), "What it is and what it does", |ui| {
                        behaviour_card(ui, panel, row, [&f_kind, &f_slot, &f_use, &f_amt, &f_var, &f_tgt, &f_nib, &f_used]);
                    });
                }

                // -- Card 2: Prices (hidden for Key Items / Recipes unless set)
                if show_prices {
                    card(cols.next_right(), "Shop Prices", |ui| {
                        egui::Grid::new("item_price_grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                            if let (Some(fb), Some(fs)) = (f_buy.as_ref(), f_sell.as_ref()) {
                                let mut buy = panel.doc.as_ref().map(|d| int_val(d, row, fb)).unwrap_or(0);
                                let mut sell = panel.doc.as_ref().map(|d| int_val(d, row, fs)).unwrap_or(0);
                                ui.label(theme::dim_label("Buy / Sell"));
                                ui.horizontal(|ui| {
                                    if ui.add(egui::DragValue::new(&mut buy).range(0..=2_000_000).speed(5).suffix(" G")).changed() {
                                        set_int(panel, row, fb, buy);
                                    }
                                    revert_field_btn(ui, panel, row, fb);
                                    ui.label(theme::faint_label("/"));
                                    if ui.add(egui::DragValue::new(&mut sell).range(0..=2_000_000).speed(5).suffix(" G")).changed() {
                                        set_int(panel, row, fs, sell);
                                    }
                                    revert_field_btn(ui, panel, row, fs);
                                    if crate::ui::widgets::btn_small(ui, "= Buy / 2").on_hover_text("Set sell price to half of buy price").clicked() {
                                        set_int(panel, row, fs, buy / 2);
                                    }
                                });
                                ui.end_row();
                            }
                        });
                    });
                }

                // -- Card 3: Equipment Stats (only for Weapons / Armour / Accessories)
                if is_equip || show_attack || show_defence {
                    let stat_fields: Vec<(&str, Option<Field>, i64, &str)> = panel
                        .doc
                        .as_ref()
                        .map(|d| {
                            vec![
                                ("Attack", field_by(d, "attack"), 400, ""),
                                ("Defence", field_by(d, "defence"), 255, ""),
                                ("Max HP", field_by(d, "max_hp"), 255, ""),
                                ("Max MP", field_by(d, "max_mp"), 255, ""),
                                ("Magical Might", field_by(d, "magical_might"), 255, ""),
                                ("Magical Mending", field_by(d, "magical_mending"), 255, ""),
                                ("Agility", field_by(d, "agility"), 255, ""),
                                ("Deftness", field_by(d, "deftness"), 255, ""),
                                ("Charm", field_by(d, "charm"), 255, ""),
                                ("Evasion", field_by(d, "evasion"), 100, "%"),
                                ("Crit rate", field_by(d, "crit_rate"), 100, "%"),
                                ("Block rate", field_by(d, "block_rate"), 100, "%"),
                                ("MP absorb", field_by(d, "mp_absorb"), 100, "%"),
                            ]
                        })
                        .unwrap_or_default();

                    card(cols.next_right(), "Equipment Stats", |ui| {
                        egui::Grid::new("item_stats_grid").num_columns(4).spacing([14.0, 6.0]).show(ui, |ui| {
                            let mut col = 0;
                            for (lbl, f_opt, max_v, suffix) in &stat_fields {
                                let Some(f) = f_opt else { continue };
                                // Keep weapon/armour-specific secondary stats clean when zero
                                if *lbl == "Block rate" && !is_armour && panel.doc.as_ref().map(|d| int_val(d, row, f)).unwrap_or(0) == 0 {
                                    continue;
                                }
                                if *lbl == "MP absorb" && !is_weapon && panel.doc.as_ref().map(|d| int_val(d, row, f)).unwrap_or(0) == 0 {
                                    continue;
                                }
                                let mut v = panel.doc.as_ref().map(|d| int_val(d, row, f)).unwrap_or(0);
                                let lbl_col = if v > 0 { theme::TEXT } else { theme::TEXT_FAINT };
                                ui.label(egui::RichText::new(*lbl).color(lbl_col).size(12.0));
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    let dv = egui::DragValue::new(&mut v).range(0..=*max_v).suffix(*suffix);
                                    if ui.add(dv).changed() {
                                        set_int(panel, row, f, v);
                                    }
                                    revert_field_btn(ui, panel, row, f);
                                });
                                col += 1;
                                if col % 2 == 0 {
                                    ui.end_row();
                                }
                            }
                            if col % 2 != 0 {
                                ui.end_row();
                            }
                        });
                        if is_equip
                            && let Some(fu) = f_upg.as_ref() {
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    let upg = panel.doc.as_ref().map(|d| int_val(d, row, fu)).unwrap_or(0);
                                    ui.label(theme::dim_label("Forge upgrade"));
                                    if let Some(i) = icons::segmented(
                                        ui,
                                        &[
                                            ("+0", upg == 0, true, "Base equipment"),
                                            ("+1", upg == 1, true, "Forged +1"),
                                            ("+2", upg == 2, true, "Forged +2"),
                                            ("+3", upg == 3, true, "Forged +3"),
                                        ],
                                    ) {
                                        set_int(panel, row, fu, i as i64);
                                    }
                                    revert_field_btn(ui, panel, row, fu);
                                });
                            }
                    });

                    // -- Card 3b: Special Effects (4 slots) ------------------
                    let eff_slots: Vec<(Option<Field>, Option<Field>)> = panel
                        .doc
                        .as_ref()
                        .map(|d| {
                            [
                                ("effect_1_id", "effect_1_val"),
                                ("effect_2_id", "effect_2_val"),
                                ("effect_3_id", "effect_3_val"),
                                ("effect_4_id", "effect_4_val"),
                            ]
                            .into_iter()
                            .map(|(a, b)| (field_by(d, a), field_by(d, b)))
                            .collect()
                        })
                        .unwrap_or_default();

                    card(cols.next_right(), "Special Effects (up to 4)", |ui| {
                        let mut first_empty: Option<usize> = None;
                        let mut active_count = 0usize;
                        for (slot_idx, (fid_opt, fval_opt)) in eff_slots.iter().enumerate() {
                            let (Some(fid), Some(fval)) = (fid_opt, fval_opt) else { continue };
                            let cur_id = panel.doc.as_ref().map(|d| int_val(d, row, fid)).unwrap_or(255) as u8;
                            let mut cur_val = panel.doc.as_ref().map(|d| int_val(d, row, fval)).unwrap_or(0);
                            let slot_dirty = panel.doc.as_ref().is_some_and(|d| d.is_dirty(row, fid) || d.is_dirty(row, fval));
                            if cur_id == 255 && !slot_dirty {
                                if first_empty.is_none() {
                                    first_empty = Some(slot_idx);
                                }
                                continue;
                            }
                            active_count += 1;
                            ui.horizontal(|ui| {
                                ui.label(theme::faint_label(format!("#{}", slot_idx + 1)));
                                let mut picked_id: Option<u8> = None;
                                let effects = effect_list(&panel.effect_names);
                                egui::ComboBox::from_id_salt(("item_eff", row, slot_idx))
                                    .selected_text(effect_label(&panel.effect_names, cur_id))
                                    .width(300.0)
                                    .height(360.0)
                                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                                    .show_ui(ui, |ui| {
                                        ui.add(egui::TextEdit::singleline(&mut panel.effect_search).hint_text("Search effects\u{2026}"));
                                        let q = panel.effect_search.trim().to_lowercase();
                                        for (eid, ename) in &effects {
                                            if !q.is_empty() && !ename.to_lowercase().contains(&q) {
                                                continue;
                                            }
                                            if ui.selectable_label(cur_id == *eid, ename).on_hover_text(format!("effect id {eid}")).clicked() {
                                                ui.close();
                                                picked_id = Some(*eid);
                                            }
                                        }
                                    });
                                if let Some(new_id) = picked_id {
                                    set_int(panel, row, fid, new_id as i64);
                                }
                                if super::items_costume::HINTS.contains(&(cur_id as i64)) {
                                    // only words; the look itself is in the Costume card
                                    if show_costume && crate::ui::widgets::btn_small(ui, "Show costume").on_hover_text("This is only the text players read. What the wearer looks like is set under Costume.").clicked() {
                                        panel.costume.scroll_to = true;
                                    }
                                } else if ui.add(egui::DragValue::new(&mut cur_val).range(0..=255).prefix("strength ")).on_hover_text("How strong: usually a percentage (chance to poison, damage cut), for some effects a flat amount").changed() {
                                    set_int(panel, row, fval, cur_val);
                                }
                                if cur_id != 255 && crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Remove this special effect").clicked() {
                                    set_int(panel, row, fid, 255);
                                    set_int(panel, row, fval, 0);
                                }
                                if slot_dirty {
                                    let orig_tip = panel
                                        .doc
                                        .as_ref()
                                        .map(|d| format!("Revert slot #{} to original (id {}, val {})", slot_idx + 1, d.pristine_display(row, fid), d.pristine_display(row, fval)))
                                        .unwrap_or_default();
                                    if icons::icon_button_sized(ui, Icon::Undo, egui::vec2(20.0, 20.0), false, true, Some(theme::ACCENT), &orig_tip).clicked()
                                        && let Some(doc) = panel.doc.as_mut() {
                                            doc.revert_field(row, fid);
                                            doc.revert_field(row, fval);
                                        }
                                }
                            });
                        }
                        if active_count == 0 {
                            ui.label(theme::faint_label("No special effects on this item."));
                        }
                        if let Some(empty_idx) = first_empty {
                            ui.add_space(4.0);
                            if crate::ui::widgets::btn_small(ui, "+ Add special effect").clicked()
                                && let (Some(fid), Some(fval)) = &eff_slots[empty_idx] {
                                    set_int(panel, row, fid, 63); // Resist Immobility as a sensible default
                                    set_int(panel, row, fval, 10);
                                }
                        }
                    });

                    // -- Card 3c: Equippable By (party bitmask) --------------
                    let f_mask = panel.doc.as_ref().and_then(|d| field_by(d, "equip_mask"));
                    if let Some(fm) = f_mask.as_ref() {
                        let mask = panel.doc.as_ref().map(|d| int_val(d, row, fm)).unwrap_or(0) as u16;
                        card(cols.next_right(), "Equippable By", |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                for &(name, bits) in PARTY_BITS {
                                    let on = (mask & bits) != 0;
                                    if ui.selectable_label(on, name).clicked() {
                                        let next = if on { mask & !bits } else { mask | bits };
                                        set_int(panel, row, fm, next as i64);
                                    }
                                }
                                icons::vsep(ui);
                                if crate::ui::widgets::btn_small(ui, "All").clicked() {
                                    set_int(panel, row, fm, 0x1FF);
                                }
                                if crate::ui::widgets::btn_small(ui, "None").clicked() {
                                    set_int(panel, row, fm, 0);
                                }
                                revert_field_btn(ui, panel, row, fm);
                            });
                        });
                    }
                }

                // -- Card 4: what the wearer looks like (headgear, clothes, accessories)
                if show_costume {
                    let target: &mut egui::Ui = match prev_child.as_mut() {
                        Some(p) => {
                            p.add_space(10.0);
                            p
                        }
                        None => cols.next_right(),
                    };
                    let mut hint = None;
                    card(target, "Costume", |ui| {
                        let ItemsPanel { doc: Some(items), costume, model_codes, .. } = &mut *panel else { return };
                        let env = super::items_costume::Env { items, row, models: model_codes, data: app.data.as_deref(), renderer: renderer.clone(), root: &dirs.root, stacked: stacked_look };
                        hint = super::items_costume::card(ui, costume, env);
                    });
                    if let Some(effect) = hint {
                        add_effect(panel, row, effect);
                    }
                }

                // -- Card 4b: how it looks in 3D (weapons and shields) ----------
                if show_models {
                    let target: &mut egui::Ui = match prev_child.as_mut() {
                        Some(p) => {
                            p.add_space(10.0);
                            p
                        }
                        None => cols.next_right(),
                    };
                    card(target, "Look in 3D", |ui| {
                        look_card(ui, panel, row, is_weapon, [&f_fmod, &f_bmod, &f_mvar], app.data.as_deref(), renderer.clone(), &mut jump_model, &dirs.root, stacked_look);
                    });
                }

                cols.finish(fui);
                if let (Some(f), Some(p)) = (form_child.as_ref(), prev_child.as_ref()) {
                    let bottom = f.min_rect().bottom().max(p.min_rect().bottom());
                    ui.advance_cursor_after_rect(egui::Rect::from_min_max(split_top, egui::pos2(split_top.x + split_w, bottom)));
                }

                // -- Collapsible Advanced metadata (out of the way by default)
                ui.add_space(10.0);
                egui::CollapsingHeader::new(theme::faint_label("Advanced / table metadata"))
                    .default_open(false)
                    .show(ui, |ui| {
                        egui::Grid::new("item_adv_grid").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
                            if let Some(fg) = f_group.as_ref() {
                                let flags = panel.doc.as_ref().map(|d| int_val(d, row, fg)).unwrap_or(0);
                                ui.label(theme::dim_label("Flag bits")).on_hover_text(
                                    "Eight on/off switches the game keeps per item. Not all of them are understood yet: \
                                     hover a bit for what the retail items suggest. Leave them as the template had them unless you are experimenting.",
                                );
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    for (bit, tip) in FLAG_BITS.iter().enumerate() {
                                        let on = flags >> bit & 1 == 1;
                                        if ui.selectable_label(on, format!("{bit}")).on_hover_text(*tip).clicked() {
                                            set_int(panel, row, fg, flags ^ (1 << bit));
                                        }
                                    }
                                    revert_field_btn(ui, panel, row, fg);
                                });
                                ui.end_row();
                            }
                            ui.label(theme::dim_label("Table row"));
                            ui.label(theme::mono(format!("{row} (id #{cur_id})")));
                            ui.end_row();
                        });
                    });
            });
        });

    // -- New Item dialog: pick what to start from on the left, shape it on the right --------
    if app.panels.items.new_dialog.open {
        let mut open = true;
        let mut create_now = false;
        let root = dirs.root.clone();
        crate::ui::window::AppWindow::modal("items_new", "New item")
            .subtitle("starts as a copy of the item you pick")
            .width(760.0)
            .show(ui.ctx(), &mut open, |ui| {
                let panel = &mut app.panels.items;
                let free = panel.doc.as_ref().map(|d| d.free_rows().len()).unwrap_or(0);
                let new_left = panel.doc.as_ref().map(new_rows_left).unwrap_or(0);
                let unsaved = panel.modified_cells() > 0;

                ui.horizontal_top(|ui| {
                    // ---- left: what to start from
                    ui.allocate_ui_with_layout(egui::vec2(300.0, 420.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.set_width(300.0);
                        ui.label(egui::RichText::new("1  Start from").strong().color(theme::TEXT));
                        ui.label(theme::faint_label("The new item copies this one: its type, what it does, its stats and 3D look."));
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                            for (cat, label) in NEW_ITEM_KINDS {
                                if ui.selectable_label(panel.new_dialog.browse_cat == *cat, *label).clicked() {
                                    panel.new_dialog.browse_cat = cat.to_string();
                                }
                            }
                        });
                        ui.add_space(4.0);
                        ui.add(egui::TextEdit::singleline(&mut panel.new_dialog.search).hint_text("Search\u{2026}").desired_width(300.0));
                        ui.add_space(4.0);
                        let list: Vec<(usize, String, String, String)> = {
                            let doc = panel.doc.as_ref();
                            let q = panel.new_dialog.search.trim().to_lowercase();
                            let mut out = Vec::new();
                            if let Some(doc) = doc {
                                let (f_id, f_name, f_icon, f_upg) = (field_by(doc, "id"), field_by(doc, "name"), field_by(doc, "icon"), field_by(doc, "upgrade_level"));
                                for row in 0..doc.row_count() {
                                    if f_id.as_ref().map(|f| int_val(doc, row, f)).unwrap_or(0) == 0 || f_upg.as_ref().map(|f| int_val(doc, row, f)).unwrap_or(0) > 0 {
                                        continue;
                                    }
                                    let (cat, sub) = panel.classify_row(doc, row);
                                    if cat != panel.new_dialog.browse_cat {
                                        continue;
                                    }
                                    let name = f_name.as_ref().map(|f| doc.text_value(row, f).split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
                                    if name.is_empty() || (!q.is_empty() && !name.to_lowercase().contains(&q) && !sub.to_lowercase().contains(&q)) {
                                        continue;
                                    }
                                    out.push((row, name, f_icon.as_ref().map(|f| doc.text_value(row, f)).unwrap_or_default(), sub));
                                }
                            }
                            out
                        };
                        let mut picked = None;
                        egui::Frame::new().fill(theme::BG_INPUT).corner_radius(4.0).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                            ui.set_width(292.0);
                            if list.is_empty() {
                                ui.add_space(8.0);
                                ui.label(theme::faint_label("Nothing matches."));
                                ui.add_space(8.0);
                                return;
                            }
                            egui::ScrollArea::vertical().id_salt("new_item_templates").max_height(300.0).auto_shrink([false, true]).show_rows(ui, 30.0, list.len(), |ui, range| {
                                for (row, name, icon, sub) in &list[range] {
                                    let sel = *row == panel.new_dialog.template_row;
                                    let tex = panel.icon_tex(ui.ctx(), &root, icon);
                                    let bg = ui.painter().add(egui::Shape::Noop);
                                    let resp = ui
                                        .horizontal(|ui| {
                                            ui.set_height(28.0);
                                            draw_icon(ui, tex.as_ref(), 24.0);
                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 0.0;
                                                ui.label(egui::RichText::new(name).size(12.5).color(if sel { theme::ACCENT } else { theme::TEXT }));
                                                ui.label(egui::RichText::new(sub).size(10.5).color(theme::TEXT_FAINT));
                                            });
                                            ui.allocate_space(egui::vec2(ui.available_width(), 1.0));
                                        })
                                        .response;
                                    let resp = ui.interact(resp.rect, ui.scope_id().with(("tpl", *row)), egui::Sense::click());
                                    let fill = if sel {
                                        Some(theme::ACCENT.linear_multiply(0.16))
                                    } else if resp.hovered() {
                                        Some(theme::BG_HOVER)
                                    } else {
                                        None
                                    };
                                    if let Some(fill) = fill {
                                        ui.painter().set(bg, egui::epaint::RectShape::filled(resp.rect.expand2(egui::vec2(2.0, 1.0)), 3.0, fill));
                                    }
                                    if resp.clicked() {
                                        picked = Some(*row);
                                    }
                                }
                            });
                        });
                        if let Some(r) = picked {
                            panel.apply_template(r);
                        }
                    });

                    ui.add_space(12.0);
                    let (line, _) = ui.allocate_exact_size(egui::vec2(1.0, 400.0), egui::Sense::hover());
                    ui.painter().vline(line.center().x, line.y_range(), egui::Stroke::new(1.0, theme::BORDER));
                    ui.add_space(12.0);

                    // ---- right: make it yours
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width());
                        let cat = panel.new_dialog.cat.clone();
                        let is_weapon = cat == "Weapons";
                        let is_def = cat == "Armour" || cat == "Accessories";
                        let show_price = !matches!(cat.as_str(), "Key Items" | "Recipes");
                        ui.label(egui::RichText::new("2  Make it yours").strong().color(theme::TEXT));
                        ui.add_space(6.0);

                        // how it will read in the bag
                        let icon = panel.new_dialog.icon.clone();
                        let tex = panel.icon_tex(ui.ctx(), &root, &icon);
                        egui::Frame::new()
                            .fill(theme::BG_RAISED)
                            .stroke(egui::Stroke::new(1.0, theme::BORDER))
                            .corner_radius(6.0)
                            .inner_margin(egui::Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal_top(|ui| {
                                    draw_icon(ui, tex.as_ref(), 40.0);
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        let d = &panel.new_dialog;
                                        let name = if d.name.trim().is_empty() { "(no name yet)" } else { d.name.as_str() };
                                        ui.label(egui::RichText::new(name).size(15.0).strong().color(theme::TEXT));
                                        let mut facts = vec![if d.cat == d.sub || d.sub.is_empty() { d.cat.clone() } else { d.sub.clone() }];
                                        if is_weapon {
                                            facts.push(format!("Attack {}", d.attack));
                                        }
                                        if is_def {
                                            facts.push(format!("Defence {}", d.defence));
                                        }
                                        if show_price && d.buy_price > 0 {
                                            facts.push(format!("{} G", d.buy_price));
                                        }
                                        ui.label(egui::RichText::new(facts.join("  \u{b7}  ")).size(11.5).color(theme::ACCENT));
                                        ui.add_space(2.0);
                                        ui.label(egui::RichText::new(if d.description.trim().is_empty() { "(no description)" } else { d.description.as_str() }).size(12.0).color(theme::TEXT_DIM));
                                    });
                                });
                            });
                        ui.add_space(10.0);

                        egui::Grid::new("new_item_grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                            ui.label(theme::dim_label("Name"));
                            if ui.add(egui::TextEdit::singleline(&mut panel.new_dialog.name).desired_width(300.0)).changed() {
                                panel.new_dialog.name_touched = true;
                            }
                            ui.end_row();

                            ui.label(theme::dim_label("Description"));
                            ui.vertical(|ui| {
                                ui.add(egui::TextEdit::multiline(&mut panel.new_dialog.description).desired_rows(3).desired_width(300.0));
                                ui.label(theme::faint_label("The help box shows 2\u{2013}3 short lines."));
                            });
                            ui.end_row();

                            if show_price {
                                ui.label(theme::dim_label("Shop price"));
                                ui.horizontal(|ui| {
                                    ui.add(egui::DragValue::new(&mut panel.new_dialog.buy_price).range(0..=2_000_000).speed(5).suffix(" G"));
                                    ui.label(theme::faint_label(format!("sells back for {} G", panel.new_dialog.buy_price / 2)));
                                });
                                ui.end_row();
                            }
                            if is_weapon {
                                ui.label(theme::dim_label("Attack"));
                                ui.add(egui::Slider::new(&mut panel.new_dialog.attack, 0..=400));
                                ui.end_row();
                            }
                            if is_def {
                                ui.label(theme::dim_label("Defence"));
                                ui.add(egui::Slider::new(&mut panel.new_dialog.defence, 0..=255));
                                ui.end_row();
                            }
                        });
                        ui.add_space(6.0);
                        ui.label(theme::faint_label("Everything else (what it does, who can equip it, its 3D look) is edited after it is created."));
                    });
                });

                ui.add_space(8.0);
                ui.separator();
                // where the row goes: the default needs no thought, the other option is one click away
                ui.horizontal(|ui| {
                    let line = if panel.new_dialog.as_new_row {
                        format!("Added as a brand-new item ({new_left} more possible). Nothing existing changes.")
                    } else {
                        format!("Fills one of the game's {free} empty placeholder slots.")
                    };
                    ui.label(theme::faint_label(line));
                    let other_ok = if panel.new_dialog.as_new_row { free > 0 } else { new_left > 0 };
                    if other_ok
                        && ui
                            .link(egui::RichText::new(if panel.new_dialog.as_new_row { "use a placeholder slot instead" } else { "add a brand-new item instead" }).size(11.5))
                            .on_hover_text("New item: a new row after the game's items, with its own id (the game's item count in code.bin is raised for it). Placeholder slot: one of the empty rows the game ships with; no code change.")
                            .clicked()
                    {
                        panel.new_dialog.as_new_row = !panel.new_dialog.as_new_row;
                    }
                });
                if panel.new_dialog.as_new_row && unsaved {
                    ui.label(egui::RichText::new("Save to mod first: adding a new item reloads the item table, and unsaved edits would be lost.").color(theme::WARN).size(12.0));
                }
                if let Some(err) = &panel.new_dialog.error {
                    ui.label(egui::RichText::new(err).color(theme::ERR).size(12.0));
                }
                ui.add_space(4.0);
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 28.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let room = if panel.new_dialog.as_new_row { new_left > 0 && !unsaved } else { free > 0 };
                    let ok = !panel.new_dialog.name.trim().is_empty() && room;
                    if ui
                        .add_enabled(ok, theme::filled_button("Create item", theme::ACCENT))
                        .on_disabled_hover_text(if panel.new_dialog.name.trim().is_empty() { "Give it a name first" } else { "Save to mod first (see above)" })
                        .clicked()
                    {
                        create_now = true;
                    }
                    if crate::ui::widgets::btn(ui, "Cancel").clicked() {
                        panel.new_dialog.open = false;
                    }
                });
            });
        if !open {
            app.panels.items.new_dialog.open = false;
        }
        if create_now {
            let panel = &mut app.panels.items;
            let tpl = panel.new_dialog.template_row;
            let name = panel.new_dialog.name.clone();
            let desc = panel.new_dialog.description.clone();
            let cat = panel.new_dialog.cat.clone();
            let sub = panel.new_dialog.sub.clone();
            let buy = panel.new_dialog.buy_price as i64;
            let atk = panel.new_dialog.attack as i64;
            let def = panel.new_dialog.defence as i64;
            let as_new_row = panel.new_dialog.as_new_row;
            let claimed = if as_new_row {
                // a NEW row: grows the tables in mod/ and patches code.bin (dqxi_formats::table_extend), then the
                // grown table is reopened
                match dqxi_formats::table_extend::editor_add_item(&dirs.root, tpl, name.trim()) {
                    Ok(rep) => {
                        let v: serde_json::Value = serde_json::to_value(&rep).unwrap_or_default();
                        crate::data::new_ids::invalidate();
                        panel.doc = TableDoc::open(&dirs, ITEM_REL);
                        panel.bdoc = TableDoc::open(&dirs, BATTLE_REL);
                        v.get("item_row").and_then(|x| x.as_u64()).map(|r| r as usize).ok_or_else(|| "the tool gave no row".to_string())
                    }
                    Err(e) => Err(e),
                }
            } else {
                panel.doc.as_mut().map(|d| d.claim_row(tpl)).unwrap_or_else(|| Err("no item table".into()))
            };
            // the battle behaviour comes with the template (a grown row already got it from the tool)
            if !as_new_row
                && let Ok(new_row) = &claimed
                && let Some(d) = panel.bdoc.as_mut()
                && tpl < d.row_count()
                && *new_row < d.row_count()
            {
                let _ = d.copy_row_into(tpl, *new_row);
            }
            if let Some(doc) = panel.doc.as_mut() {
                match claimed {
                    Ok(new_row) => {
                        if let Some(f) = field_by(doc, "name") {
                            let _ = doc.set(new_row, &f, &Value::Text(name.clone()));
                        }
                        if let Some(f) = field_by(doc, "description") {
                            let _ = doc.set(new_row, &f, &Value::Text(desc));
                        }
                        if !matches!(cat.as_str(), "Key Items" | "Recipes") {
                            if let Some(f) = field_by(doc, "buy_price") {
                                let _ = doc.set(new_row, &f, &Value::Int(buy));
                            }
                            if let Some(f) = field_by(doc, "sell_price") {
                                let _ = doc.set(new_row, &f, &Value::Int(buy / 2));
                            }
                        }
                        if cat == "Weapons"
                            && let Some(f) = field_by(doc, "attack") {
                                let _ = doc.set(new_row, &f, &Value::Int(atk));
                            }
                        if (cat == "Armour" || cat == "Accessories")
                            && let Some(f) = field_by(doc, "defence") {
                                let _ = doc.set(new_row, &f, &Value::Int(def));
                            }
                        let new_id = field_by(doc, "id").map(|f| int_val(doc, new_row, &f)).unwrap_or(0);
                        panel.catalog_by_row.insert(new_row, CatalogEntry { cat, sub });
                        panel.selected = new_row;
                        panel.draft_for = None;
                        panel.filter_dirty = true;
                        panel.new_dialog.open = false;
                        panel.status = if as_new_row {
                            format!("Added \"{name}\" as new row {new_row} (#{new_id}) to the mod \u{2014} click Save to mod to keep its description and price")
                        } else {
                            format!("Created \"{name}\" (#{new_id}, row {new_row}) \u{2014} click Save to mod when ready")
                        };
                        panel.status_bad = false;
                    }
                    Err(e) => {
                        panel.new_dialog.error = Some(e);
                    }
                }
            }
        }
    }

    if open_raw_table {
        app.open_tables("item");
    }
    model_picker_window(app, &ctx);
    super::items_costume::picker(app, &ctx);
    if let Some(code) = jump_model {
        app.open_model(&code);
    }
    if let Some((bank, offset)) = app.panels.items.jump_text.take() {
        let ok = match offset {
            Some(off) => app.panels.dialogues.focus_entry(&bank, off),
            None => app.panels.dialogues.open_bank_key(&bank),
        };
        match ok {
            Ok(true) => app.section = crate::app::Section::Dialogues,
            Ok(false) => {
                app.panels.items.status = format!("Text bank {bank} not found (run the text export)");
                app.panels.items.status_bad = true;
            }
            Err(other) => {
                app.panels.items.status = format!("{other} has unsaved text edits; save them in Game text first");
                app.panels.items.status_bad = true;
            }
        }
    }
}

fn val(panel: &ItemsPanel, row: usize, f: &Option<Field>) -> Option<i64> {
    let (Some(d), Some(f)) = (panel.doc.as_ref(), f.as_ref()) else { return None };
    Some(int_val(d, row, f))
}

/// The catalog category an item kind belongs to (the list's filter, until a save rebuilds item_catalog.json).
fn category_of_kind(kind: u8) -> &'static str {
    match kind {
        0 | 37..=39 => "Consumables",
        1..=8 => "Materials",
        9 => "Key Items",
        10 => "Recipes",
        11..=20 => "Weapons",
        21..=27 => "Armour",
        _ => "Accessories",
    }
}

/// "What it is and what it does": item type (+ the equip slot that goes with it), the effect of using
/// it from the bag, how much, on whom, whether it gets used up and whether it works in battle.
fn behaviour_card(ui: &mut egui::Ui, panel: &mut ItemsPanel, row: usize, f: [&Option<Field>; 8]) {
    use super::items_info as info;
    let [f_kind, f_slot, f_use, f_amt, f_var, f_tgt, f_nib, f_used] = f;
    let kind = val(panel, row, f_kind).unwrap_or(0);
    let slot = val(panel, row, f_slot).unwrap_or(255);
    let effect = val(panel, row, f_use).unwrap_or(0);
    let amount = val(panel, row, f_amt).unwrap_or(0);
    let variance = val(panel, row, f_var).unwrap_or(0);
    let target = val(panel, row, f_tgt).unwrap_or(0);
    let used_up = val(panel, row, f_used);
    let battle_ok = panel.battle_row_ok(row);
    let battle_use = bval(panel, row, "use_kind").unwrap_or(0) != 0;

    egui::Grid::new(("item_behaviour", row)).num_columns(2).spacing([14.0, 9.0]).show(ui, |ui| {
        // ---- type (and the equip slot the game reads for it)
        if let Some(fk) = f_kind {
            ui.label(theme::dim_label("Type")).on_hover_text("What sort of item this is. For equipment it also decides the slot it goes in and which hand pose the game uses.");
            ui.horizontal(|ui| {
                let mut pick: Option<u8> = None;
                egui::ComboBox::from_id_salt(("item_kind", row)).selected_text(info::kind_name(kind)).width(200.0).height(420.0).show_ui(ui, |ui| {
                    let mut last = "";
                    for (title, range) in info::KIND_GROUPS {
                        if *title != last {
                            ui.label(theme::faint_label(*title));
                            last = title;
                        }
                        for k in info::KINDS.iter().filter(|k| range.contains(&k.0)) {
                            let r = ui.selectable_label(kind == k.0 as i64, format!("   {}", k.1));
                            let r = if k.2.is_empty() { r } else { r.on_hover_text(k.2) };
                            if r.clicked() {
                                pick = Some(k.0);
                            }
                        }
                    }
                });
                if let Some(k) = pick {
                    set_int(panel, row, fk, k as i64);
                    if let Some(fs) = f_slot {
                        set_int(panel, row, fs, info::slot_for_kind(k).map(|s| s as i64).unwrap_or(255));
                    }
                    panel.catalog_by_row.insert(row, CatalogEntry { cat: category_of_kind(k).into(), sub: info::kind_name(k as i64) });
                    panel.filter_dirty = true;
                }
                revert_field_btn(ui, panel, row, fk);
                let expected = info::slot_for_kind(kind.clamp(0, 255) as u8).map(|s| s as i64).unwrap_or(255);
                if slot != 255 {
                    ui.label(theme::faint_label(format!("equipped in: {}", info::slot_name(slot))));
                } else {
                    ui.label(theme::faint_label("cannot be equipped"));
                }
                if let Some(fs) = f_slot
                    && slot != expected
                {
                    let tip = format!("The equip slot byte says \"{}\" but a {} goes in \"{}\". Click to match them.", info::slot_name(slot), info::kind_name(kind), info::slot_name(expected));
                    if ui.small_button(egui::RichText::new("slot mismatch: fix").color(theme::WARN)).on_hover_text(tip).clicked() {
                        set_int(panel, row, fs, expected);
                    }
                }
            });
            ui.end_row();
        }

        // ---- what using it from the bag does
        if let Some(fu) = f_use {
            ui.label(theme::dim_label("Used from the bag")).on_hover_text("What happens when you pick Use on it from the bag outside battle. What it does in a fight is stored elsewhere (see below).");
            ui.horizontal(|ui| {
                let mut pick: Option<u8> = None;
                egui::ComboBox::from_id_salt(("item_use", row)).selected_text(info::use_effect_name(effect)).width(260.0).height(420.0).show_ui(ui, |ui| {
                    for e in info::USE_EFFECTS {
                        let r = ui.selectable_label(effect == e.0 as i64, e.1);
                        let r = if e.3.is_empty() { r } else { r.on_hover_text(format!("Retail examples: {}", e.3)) };
                        if r.clicked() {
                            pick = Some(e.0);
                        }
                    }
                });
                if let Some(e) = pick {
                    set_int(panel, row, fu, e as i64);
                    // a fresh effect on an item that did nothing: give it sensible numbers
                    if effect == 0 && e != 0 {
                        if let (Some(fa), Some(info::Amount::Heal)) = (f_amt, info::use_effect(e as i64).map(|x| x.2))
                            && amount == 0
                        {
                            set_int(panel, row, fa, 35);
                            if let Some(fv) = f_var {
                                set_int(panel, row, fv, 5);
                            }
                        }
                        if let Some(ft) = f_tgt
                            && target == 0
                            && !matches!(e, 13 | 32..=43)
                        {
                            set_int(panel, row, ft, 4);
                        }
                        if let Some(fc) = f_used
                            && used_up == Some(0)
                            && kind == 0
                        {
                            set_int(panel, row, fc, 100);
                        }
                    }
                }
                revert_field_btn(ui, panel, row, fu);
            });
            ui.end_row();
        }

        let shape = info::use_effect(effect).map(|e| e.2).unwrap_or(info::Amount::Stat);
        if effect != 0 {
            if shape != info::Amount::None
                && let Some(fa) = f_amt
            {
                ui.label(theme::dim_label(if shape == info::Amount::Heal { "How much" } else { "Amount" }));
                ui.horizontal(|ui| {
                    let mut a = amount;
                    if ui.add(egui::DragValue::new(&mut a).range(0..=9999).speed(1)).on_hover_text("999 = all of it").changed() {
                        set_int(panel, row, fa, a);
                    }
                    revert_field_btn(ui, panel, row, fa);
                    if shape == info::Amount::Heal
                        && let Some(fv) = f_var
                    {
                        ui.label(theme::faint_label("\u{b1}"));
                        let mut v = variance;
                        if ui.add(egui::DragValue::new(&mut v).range(0..=255)).on_hover_text("Random spread: the game picks a value between amount \u{2212} spread and amount + spread").changed() {
                            set_int(panel, row, fv, v);
                        }
                        revert_field_btn(ui, panel, row, fv);
                    }
                });
                ui.end_row();
            }
            if let Some(ft) = f_tgt {
                ui.label(theme::dim_label("Works on"));
                ui.horizontal(|ui| {
                    let known = info::TARGETS.iter().any(|t| t.0 as i64 == target);
                    let items: Vec<(&str, bool, bool, &str)> = info::TARGETS.iter().map(|t| (t.1, t.0 as i64 == target, true, "")).collect();
                    if let Some(i) = icons::segmented(ui, &items) {
                        set_int(panel, row, ft, info::TARGETS[i].0 as i64);
                    }
                    if !known {
                        ui.label(theme::faint_label(info::target_name(target)));
                    }
                    revert_field_btn(ui, panel, row, ft);
                });
                ui.end_row();
            }
        }

        // ---- can it be used at all?
        let usable = effect != 0 || battle_use;
        if kind == 0 && !usable {
            ui.label(theme::dim_label("Use"));
            ui.label(egui::RichText::new("Cannot be used, in or out of battle: it can only be sold or kept (like the Drasilian coins).").color(theme::TEXT_DIM).size(12.0));
            ui.end_row();
        }

        // ---- used up?
        if let (Some(fc), Some(cur)) = (f_used, used_up)
            && effect != 0
        {
            ui.label(theme::dim_label("Used up")).on_hover_text("When used from the bag. Read from the retail items: 100 on every medicine, 0 on Sage's stone and spell-casting staves (they never run out), 10 on the Prayer ring (it breaks now and then). In battle the item has its own switch below.");
            ui.horizontal(|ui| {
                let mode = if cur >= 100 { 0 } else if cur <= 0 { 1 } else { 2 };
                if let Some(i) = icons::segmented(
                    ui,
                    &[
                        ("Every time", mode == 0, true, "Gone after one use, like a Medicinal herb"),
                        ("Never", mode == 1, true, "Can be used again and again, like the Sage's stone"),
                        ("Sometimes", mode == 2, true, "Breaks with a chance, like the Prayer ring"),
                    ],
                ) {
                    set_int(panel, row, fc, [100, 0, 10][i]);
                }
                if mode == 2 {
                    let mut c = cur;
                    if ui.add(egui::DragValue::new(&mut c).range(1..=99).suffix(" % chance")).changed() {
                        set_int(panel, row, fc, c);
                    }
                }
                revert_field_btn(ui, panel, row, fc);
            });
            ui.end_row();
        }

        // ---- battle (battlecmn/battle_item, same row)
        if battle_ok && (kind == 0 || battle_use || effect != 0 || (11..=20).contains(&kind)) {
            ui.label(theme::dim_label("In battle")).on_hover_text("Whether the item has a Use command in a fight, from battlecmn/battle_item (one row per item).");
            ui.horizontal(|ui| {
                let opts = [
                    ("Cannot be used", !battle_use, true, "No Use command in a fight (coins, seeds, Holy water; plain weapons)"),
                    ("Can be used", battle_use, true, "Has a Use command in a fight, like medicine or the War drum"),
                ];
                if let Some(i) = icons::segmented(ui, &opts) {
                    let on = i == 1;
                    if on != battle_use {
                        set_battle_usable(panel, row, kind, on, f_nib);
                    }
                }
                brevert_btn(ui, panel, row, &["use_kind", "target_side", "target_scope", "battle_effect", "spell", "power", "power_spread"]);
            });
            ui.end_row();
        }
        if battle_ok && battle_use {
            battle_rows(ui, panel, row);
        }
    });

    // the one-line summary
    ui.add_space(6.0);
    if effect != 0 {
        ui.label(egui::RichText::new(format!("Outside battle: {}", info::use_sentence(effect, amount, variance, target))).color(theme::ACCENT).size(12.5));
    }
    if battle_ok && battle_use {
        ui.label(egui::RichText::new(format!("In battle: {}", battle_sentence(panel, row))).color(theme::ACCENT).size(12.5));
    }
    if effect != 0 {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(theme::faint_label("Outside battle the game picks the message from the effect (e.g. \u{201c}{TARGET} recovers {NUMBER} HP!\u{201d}), shared by every item with that effect."));
            if ui.link(egui::RichText::new("Edit those messages").size(11.5)).on_hover_text("Opens the field item messages (ui/common_3d/item_msg) in Game text").clicked() {
                panel.jump_text = Some(("ui/common_3d/item_msg".into(), None));
            }
        });
    }
}

/// The battle rows shown when the item can be used in a fight.
fn battle_rows(ui: &mut egui::Ui, panel: &mut ItemsPanel, row: usize) {
    use super::items_info as info;
    let eff = bval(panel, row, "battle_effect").unwrap_or(255);
    let side = bval(panel, row, "target_side").unwrap_or(1);
    let scope = bval(panel, row, "target_scope").unwrap_or(1);
    let power = bval(panel, row, "power").unwrap_or(0);
    let spread = bval(panel, row, "power_spread").unwrap_or(0);
    let status = bval(panel, row, "status").unwrap_or(65535);
    let kept = bval(panel, row, "kept_after_use").unwrap_or(0);

    // ---- effect
    ui.label(theme::dim_label("Effect in battle"));
    ui.horizontal(|ui| {
        let mut pick: Option<u8> = None;
        egui::ComboBox::from_id_salt(("battle_eff", row)).selected_text(info::battle_effect_name(eff)).width(260.0).height(420.0).show_ui(ui, |ui| {
            for e in info::BATTLE_EFFECTS {
                if ui.selectable_label(eff == e.0 as i64, e.1).on_hover_text(format!("Retail examples: {}", e.3)).clicked() {
                    pick = Some(e.0);
                }
            }
        });
        if let Some(e) = pick {
            bset(panel, row, "battle_effect", e as i64);
            bset(panel, row, "status", info::status_for_effect(e) as i64);
            // attacks hit enemies, everything else helps allies
            let attack = matches!(e, 15..=19 | 37);
            bset(panel, row, "target_side", if attack { 2 } else { 1 });
            bset(panel, row, "use_kind", if e == 19 { 1 } else { 2 });
            if let Some(x) = info::battle_effect(e as i64) {
                match x.2 {
                    info::BattleNum::Chance if power == 0 || eff != e as i64 => {
                        bset(panel, row, "power", 100);
                        bset(panel, row, "power_spread", 0);
                    }
                    info::BattleNum::Amount if power == 0 && e != 39 => {
                        bset(panel, row, "power", 35);
                        bset(panel, row, "power_spread", 5);
                    }
                    _ => {}
                }
            }
        }
        brevert_btn(ui, panel, row, &["battle_effect", "status"]);
    });
    ui.end_row();

    // ---- the spell (effect 39)
    if eff == 39 {
        let spell = bval(panel, row, "spell").unwrap_or(0);
        ui.label(theme::dim_label("Spell"));
        ui.horizontal(|ui| {
            let mut pick: Option<i64> = None;
            egui::ComboBox::from_id_salt(("battle_spell", row)).selected_text(spell_name(panel, spell)).width(260.0).height(420.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
                ui.add(egui::TextEdit::singleline(&mut panel.spell_search).hint_text("Search spells\u{2026}").desired_width(240.0));
                let q = panel.spell_search.to_lowercase();
                for (i, n) in panel.spell_names.iter().enumerate() {
                    if n.is_empty() || n == "None" || (!q.is_empty() && !n.to_lowercase().contains(&q)) {
                        continue;
                    }
                    if ui.selectable_label(spell == i as i64, n).on_hover_text(format!("Spell #{i}")).clicked() {
                        ui.close();
                        pick = Some(i as i64);
                    }
                }
            });
            if let Some(i) = pick {
                bset(panel, row, "spell", i);
            }
            brevert_btn(ui, panel, row, &["spell"]);
        });
        ui.end_row();
    }

    // ---- numbers
    let shape = info::battle_effect(eff).map(|e| e.2).unwrap_or(info::BattleNum::Amount);
    match shape {
        info::BattleNum::Amount => {
            ui.label(theme::dim_label(if eff == 19 || eff == 39 { "Power" } else { "How much" }));
            ui.horizontal(|ui| {
                let mut p = power;
                let tip = if eff == 39 {
                    "0 on most spell items (the spell's own strength). Some weapons set a value (Cautery sword 14 \u{b1} 4); what it changes is not checked in the emulator."
                } else {
                    "999 = all of it"
                };
                if ui.add(egui::DragValue::new(&mut p).range(0..=9999)).on_hover_text(tip).changed() {
                    bset(panel, row, "power", p);
                }
                ui.label(theme::faint_label("\u{b1}"));
                let mut v = spread;
                if ui.add(egui::DragValue::new(&mut v).range(0..=999)).on_hover_text("Random spread: the game picks a value between power \u{2212} spread and power + spread").changed() {
                    bset(panel, row, "power_spread", v);
                }
                brevert_btn(ui, panel, row, &["power", "power_spread"]);
            });
            ui.end_row();
        }
        info::BattleNum::Chance => {
            ui.label(theme::dim_label("Success chance"));
            ui.horizontal(|ui| {
                let mut p = power;
                if ui.add(egui::DragValue::new(&mut p).range(0..=100).suffix(" %")).on_hover_text("100 on every retail status item").changed() {
                    bset(panel, row, "power", p);
                }
                brevert_btn(ui, panel, row, &["power"]);
            });
            ui.end_row();
        }
        info::BattleNum::None => {}
    }
    if status != 65535 || matches!(eff, 8..=18 | 37) {
        ui.label(theme::dim_label("Ailment"));
        ui.horizontal(|ui| {
            let mut pick: Option<u16> = None;
            egui::ComboBox::from_id_salt(("battle_status", row)).selected_text(info::status_name(status)).width(180.0).show_ui(ui, |ui| {
                for s in info::STATUSES {
                    if ui.selectable_label(status == s.0 as i64, s.1).clicked() {
                        pick = Some(s.0);
                    }
                }
            });
            if let Some(s) = pick {
                bset(panel, row, "status", s as i64);
            }
            ui.label(theme::faint_label("the one it cures or causes"));
            brevert_btn(ui, panel, row, &["status"]);
        });
        ui.end_row();
    }

    // ---- targets
    ui.label(theme::dim_label("Works on"));
    ui.horizontal(|ui| {
        if let Some(i) = icons::segmented(ui, &[("Allies", side == 1, true, ""), ("Enemies", side == 2, true, "")]) {
            bset(panel, row, "target_side", [1, 2][i]);
        }
        ui.add_space(6.0);
        let scopes: [(&str, i64, &str); 4] = [
            ("One", 1, "A single target"),
            ("A group", 2, "One group of enemies"),
            ("All", 3, "Every enemy, or the whole party (Pep pop)"),
            ("Whole party", 4, "Used by Yggdrasil dew and Sage's stone"),
        ];
        let items: Vec<(&str, bool, bool, &str)> = scopes.iter().map(|s| (s.0, scope == s.1, true, s.2)).collect();
        if let Some(i) = icons::segmented(ui, &items) {
            bset(panel, row, "target_scope", scopes[i].1);
        }
        brevert_btn(ui, panel, row, &["target_side", "target_scope"]);
    });
    ui.end_row();

    // ---- used up in battle
    // kept_after_use = 1 never uses it up; 0 leaves it to the item's used-up chance (syscmn/item +0x45),
    // which is 100 on medicine, 10 on the Prayer ring and 0 on the Tempest shield
    let f_chance = panel.doc.as_ref().and_then(|d| field_by(d, "used_up_chance"));
    let chance = match (panel.doc.as_ref(), f_chance.as_ref()) {
        (Some(d), Some(f)) if row < d.row_count() => int_val(d, row, f),
        _ => 100,
    };
    let mode = if kept != 0 || chance <= 0 { 1 } else if chance >= 100 { 0 } else { 2 };
    ui.label(theme::dim_label("Used up in battle")).on_hover_text(
        "Two bytes decide this: battle_item +0xE0 (1 = never used up) and otherwise the item's used-up chance, \
         which is shared with using it from the bag.",
    );
    ui.horizontal(|ui| {
        if let Some(i) = icons::segmented(
            ui,
            &[
                ("Every time", mode == 0, true, "Gone after one use in a fight, like a Medicinal herb"),
                ("Never", mode == 1, true, "Stays in the bag, like the Sage's stone, the Battle drum and the Tempest shield"),
                ("Sometimes", mode == 2, true, "Breaks with a chance, like the Prayer ring"),
            ],
        ) {
            match i {
                1 => bset(panel, row, "kept_after_use", 1),
                _ => {
                    bset(panel, row, "kept_after_use", 0);
                    if let Some(f) = f_chance.as_ref() {
                        set_int(panel, row, f, if i == 0 { 100 } else { 10 });
                    }
                }
            }
        }
        if mode == 2
            && let Some(f) = f_chance.as_ref()
        {
            let mut c = chance;
            if ui.add(egui::DragValue::new(&mut c).range(1..=99).suffix(" % chance")).changed() {
                set_int(panel, row, f, c);
            }
        }
        brevert_btn(ui, panel, row, &["kept_after_use"]);
        if let Some(f) = f_chance.as_ref() {
            revert_field_btn(ui, panel, row, f);
        }
    });
    ui.end_row();

    // ---- messages
    for (field, label, none_text, tip) in [
        ("use_message", "Message when used", "Standard: \u{201c}{NAME} uses {ITEM}!\u{201d}", "The battle line shown when the item is used. Most items keep the standard line; Rockbomb shard \u{201c}tosses\u{201d} it, the Sage's stone is \u{201c}held aloft\u{201d}."),
        ("fail_message", "Message when it fails", "None", "Shown when the item has no effect (the Sage's stone: \u{201c}But nothing happens! {NAME} puts {ITEM} away.\u{201d})"),
    ] {
        ui.label(theme::dim_label(label)).on_hover_text(tip);
        ui.horizontal(|ui| {
            let cur = bval(panel, row, field).unwrap_or(65535);
            let shown = if cur == 65535 { none_text.to_string() } else { battle_msg_text(panel, cur).unwrap_or_else(|| format!("message #{cur}")) };
            let mut pick: Option<i64> = None;
            egui::ComboBox::from_id_salt((field, row)).selected_text(clip_text(&shown, 46)).width(330.0).height(380.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
                ui.add(egui::TextEdit::singleline(&mut panel.msg_search).hint_text("Search battle messages\u{2026}"));
                if ui.selectable_label(cur == 65535, none_text).clicked() {
                    ui.close();
                    pick = Some(65535);
                }
                let q = panel.msg_search.trim().to_lowercase();
                let mut n = 0;
                for i in 0..panel.battle_msgs.len() {
                    let Some(t) = battle_msg_text(panel, i as i64) else { continue };
                    if q.is_empty() && !t.contains("{ITEM}") || (!q.is_empty() && !t.to_lowercase().contains(&q)) {
                        continue;
                    }
                    if ui.selectable_label(cur == i as i64, clip_text(&t, 70)).on_hover_text(&t).clicked() {
                        ui.close();
                        pick = Some(i as i64);
                    }
                    n += 1;
                    if n >= 300 {
                        break;
                    }
                }
                if q.is_empty() {
                    ui.label(theme::faint_label("Showing the lines that name the item; search to find any battle line."));
                }
            });
            if let Some(v) = pick {
                bset(panel, row, field, v);
            }
            if cur != 65535
                && let Some(&(lo, _)) = panel.battle_msgs.get(cur as usize)
                && let Some((off, _)) = panel.battle_text.get(&(lo as usize))
                && icons::small_icon_button(ui, Icon::External, true, "Edit this line's wording in Game text (battlecmn/battle_Text). Other items or skills may share it.").clicked()
            {
                panel.jump_text = Some(("battlecmn/battle_Text".into(), Some(*off)));
            }
            brevert_btn(ui, panel, row, &[field]);
        });
        ui.end_row();
    }
}

/// "Restores 30-40 HP to one ally" for the battle side.
fn battle_sentence(panel: &ItemsPanel, row: usize) -> String {
    use super::items_info as info;
    let eff = bval(panel, row, "battle_effect").unwrap_or(255);
    let side = bval(panel, row, "target_side").unwrap_or(1);
    let scope = bval(panel, row, "target_scope").unwrap_or(1);
    let power = bval(panel, row, "power").unwrap_or(0);
    let spread = bval(panel, row, "power_spread").unwrap_or(0);
    let who = match (side, scope) {
        (2, 1) => "one enemy",
        (2, 2) => "a group of enemies",
        (2, _) => "every enemy",
        (_, 1) => "one ally",
        (_, 2) => "a group of allies",
        _ => "the whole party",
    };
    if eff == 39 {
        let spell = spell_name(panel, bval(panel, row, "spell").unwrap_or(0));
        let nums = if power > 0 { format!(" (power {power}{})", if spread > 0 { format!(" \u{b1} {spread}") } else { String::new() }) } else { String::new() };
        let kept = battle_kept_text(panel, row);
        return format!("Casts {spell}{nums} on {who}{kept}");
    }
    let name = info::battle_effect_name(eff);
    let nums = match info::battle_effect(eff).map(|e| e.2) {
        Some(info::BattleNum::Amount) if power >= 999 => " (all of it)".to_string(),
        Some(info::BattleNum::Amount) if spread > 0 => format!(" ({}\u{2013}{})", (power - spread).max(0), power + spread),
        Some(info::BattleNum::Amount) => format!(" ({power})"),
        Some(info::BattleNum::Chance) if power < 100 => format!(" ({power}% chance)"),
        _ => String::new(),
    };
    let kept = battle_kept_text(panel, row);
    format!("{name}{nums} on {who}{kept}")
}

pub(super) fn clip_text(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}\u{2026}", s.chars().take(n).collect::<String>()) }
}

/// ", not used up" / ", breaks N% of the time" / "" for the battle summary.
fn battle_kept_text(panel: &ItemsPanel, row: usize) -> String {
    if bval(panel, row, "kept_after_use").unwrap_or(0) != 0 {
        return ", not used up".into();
    }
    let chance = panel
        .doc
        .as_ref()
        .and_then(|d| field_by(d, "used_up_chance").filter(|_| row < d.row_count()).map(|f| int_val(d, row, &f)))
        .unwrap_or(100);
    match chance {
        c if c <= 0 => ", not used up".into(),
        c if c >= 100 => String::new(),
        c => format!(", used up {c}% of the time"),
    }
}

fn spell_name(panel: &ItemsPanel, id: i64) -> String {
    usize::try_from(id)
        .ok()
        .and_then(|i| panel.spell_names.get(i))
        .filter(|n| !n.is_empty())
        .cloned()
        .unwrap_or_else(|| format!("Spell #{id}"))
}

/// Spell names: gamecmn/battle_act_text rows 332.. (the same lookup the Monsters panel uses for enemy spells).
fn load_spell_names(root: &Path) -> Vec<String> {
    let Some(v) = std::fs::read_to_string(root.join("game_assets/text/banks/gamecmn/battle_act_text.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    else {
        return Vec::new();
    };
    let mut rows: HashMap<usize, String> = HashMap::new();
    for e in v["entries"].as_array().into_iter().flatten() {
        let loc = e["location"].as_str().unwrap_or("");
        if let Some(n) = loc.strip_prefix("row[").and_then(|r| r.split(']').next()).and_then(|r| r.parse::<usize>().ok()) {
            rows.entry(n).or_insert_with(|| e["text"].as_str().unwrap_or("").to_string());
        }
    }
    // spell ids fit a byte; gamecmn/spell.json has 191 rows
    (0..191).map(|i| rows.get(&(332 + i)).cloned().unwrap_or_default()).collect()
}

/// The text of battle_Message row `id` (its first battle_Text line).
fn battle_msg_text(panel: &ItemsPanel, id: i64) -> Option<String> {
    let &(lo, _) = panel.battle_msgs.get(usize::try_from(id).ok()?)?;
    panel.battle_text.get(&(lo as usize)).map(|(_, t)| super::items_info::plain_battle_text(t))
}

/// battle_Message rows and the battle_Text lines they point at (from the exported table and text bank).
fn load_battle_messages(root: &Path) -> (Vec<(u16, u16)>, HashMap<usize, (u64, String)>) {
    let read = |p: &str| std::fs::read_to_string(root.join(p)).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let msgs = read("game_assets/tables/packs/battlecmn/battle_Message.json")
        .and_then(|v| v["root"].as_array().cloned())
        .map(|rows| {
            rows.iter()
                .map(|r| {
                    let u = r["+0x00"]["u32"].as_u64().unwrap_or(0) as u32;
                    ((u & 0xffff) as u16, (u >> 16) as u16)
                })
                .collect()
        })
        .unwrap_or_default();
    let mut text = HashMap::new();
    if let Some(entries) = read("game_assets/text/banks/battlecmn/battle_Text.json").and_then(|v| v["entries"].as_array().cloned()) {
        for e in entries {
            // location "row[N].0": the table row the string belongs to
            let loc = e["location"].as_str().unwrap_or("");
            let Some(n) = loc.strip_prefix("row[").and_then(|r| r.split(']').next()).and_then(|r| r.parse::<usize>().ok()) else { continue };
            let off = e["offset"].as_u64().unwrap_or(0);
            text.entry(n).or_insert((off, e["text"].as_str().unwrap_or("").to_string()));
        }
    }
    (msgs, text)
}

fn bval(panel: &ItemsPanel, row: usize, name: &str) -> Option<i64> {
    let d = panel.bdoc.as_ref()?;
    if row >= d.row_count() {
        return None;
    }
    let f = field_by(d, name)?;
    Some(int_val(d, row, &f))
}

fn bset(panel: &mut ItemsPanel, row: usize, name: &str, value: i64) {
    let Some(d) = panel.bdoc.as_mut() else { return };
    let Some(f) = field_by(d, name) else { return };
    if row >= d.row_count() || int_val(d, row, &f) == value {
        return;
    }
    match d.set(row, &f, &Value::Int(value)) {
        Ok(_) => {
            panel.status.clear();
            panel.status_bad = false;
            panel.filter_dirty = true;
        }
        Err(e) => {
            panel.status = e;
            panel.status_bad = true;
        }
    }
}

/// Revert button for a group of battle fields (shown when any of them changed).
fn brevert_btn(ui: &mut egui::Ui, panel: &mut ItemsPanel, row: usize, names: &[&str]) {
    let Some(d) = panel.bdoc.as_ref() else { return };
    let fields: Vec<Field> = names.iter().filter_map(|n| field_by(d, n)).filter(|f| row < d.row_count() && d.is_dirty(row, f)).collect();
    if fields.is_empty() {
        return;
    }
    let tip = format!("Revert {} to the original", fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", "));
    if icons::icon_button_sized(ui, Icon::Undo, egui::vec2(20.0, 20.0), false, true, Some(theme::ACCENT), &tip).clicked() {
        if let Some(d) = panel.bdoc.as_mut() {
            for f in &fields {
                d.revert_field(row, f);
            }
        }
        panel.filter_dirty = true;
    }
}

/// Turn the battle Use command on or off. Bag items also switch their target side (4 = no battle use)
/// and the item table's matching flag, the way every retail item pairs them.
fn set_battle_usable(panel: &mut ItemsPanel, row: usize, kind: i64, on: bool, f_nib: &Option<Field>) {
    if on {
        bset(panel, row, "use_kind", 2);
        if bval(panel, row, "battle_effect").unwrap_or(255) == 255 {
            bset(panel, row, "battle_effect", 1);
            bset(panel, row, "power", 35);
            bset(panel, row, "power_spread", 5);
        }
        if bval(panel, row, "target_side").unwrap_or(4) == 4 {
            bset(panel, row, "target_side", 1);
            bset(panel, row, "target_scope", 1);
        }
    } else {
        bset(panel, row, "use_kind", 0);
        if kind == 0 {
            bset(panel, row, "target_side", 4);
            bset(panel, row, "battle_effect", 255);
        }
    }
    if kind == 0
        && let Some(f) = f_nib
    {
        set_int(panel, row, f, if on { 0 } else { 1 });
    }
}

/// The widest line / most lines of any retail item name and description, measured in the menu font.
fn text_limits(panel: &ItemsPanel, root: &Path) -> TextLimits {
    use crate::data::dialogues::{measure, GlyphFont};
    let font = std::fs::read(root.join("game_data/romfs/font/3D12.bffnt")).ok().and_then(|b| GlyphFont::parse("3D12", &b));
    let mut lim = TextLimits { font: None, name_w: 0.0, name_lines: 1, desc_w: 0.0, desc_lines: 1, name_widest: String::new(), desc_widest: String::new() };
    let (Some(doc), Some(font)) = (panel.doc.as_ref(), font) else { return lim };
    let (Some(fname), Some(fdesc)) = (field_by(doc, "name"), field_by(doc, "description")) else { return lim };
    // judge against the game's own texts, not this mod's edits
    for row in 0..doc.row_count() {
        for (f, is_name) in [(&fname, true), (&fdesc, false)] {
            let text = doc.pristine_display(row, f);
            if text.trim().is_empty() {
                continue;
            }
            let m = measure(&text, &font);
            let w = m.pages.iter().flatten().fold(0.0f32, |a, b| a.max(*b));
            let lines = m.pages.iter().map(|p| p.len()).max().unwrap_or(1);
            let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if is_name {
                if w > lim.name_w {
                    lim.name_w = w;
                    lim.name_widest = one_line;
                }
                lim.name_lines = lim.name_lines.max(lines);
            } else {
                if w > lim.desc_w {
                    lim.desc_w = w;
                    lim.desc_widest = one_line;
                }
                lim.desc_lines = lim.desc_lines.max(lines);
            }
        }
    }
    lim.font = Some(font);
    lim
}

/// A line under the name / description: how much room is left, or a warning when the text is wider or
/// taller than anything the game shows in that place, or uses letters the font does not have.
fn fit_note(ui: &mut egui::Ui, panel: &mut ItemsPanel, root: &Path, is_name: bool) {
    if panel.text_limits.is_none() {
        panel.text_limits = Some(text_limits(panel, root));
    }
    let Some(lim) = panel.text_limits.as_ref() else { return };
    let Some(font) = lim.font.as_ref() else { return };
    let text = if is_name { &panel.name_draft } else { &panel.desc_draft };
    if text.is_empty() {
        return;
    }
    let m = crate::data::dialogues::measure(text, font);
    let w = m.pages.iter().flatten().fold(0.0f32, |a, b| a.max(*b));
    let lines = m.pages.iter().map(|p| p.len()).max().unwrap_or(1);
    let (max_w, max_lines, widest, what) =
        if is_name { (lim.name_w, lim.name_lines, &lim.name_widest, "name") } else { (lim.desc_w, lim.desc_lines, &lim.desc_widest, "description") };
    let pct = if max_w > 0.0 { (w / max_w * 100.0).round() as i64 } else { 0 };
    let tip = format!(
        "Measured with the game's menu font (3D12). The longest retail {what} line is \u{201c}{widest}\u{201d} ({max_w:.0} px); the most lines any retail {what} uses is {max_lines}. \
         The game does not wrap these texts itself: a line break is where a new line starts. Not checked in the emulator for every menu."
    );
    let mut problems = Vec::new();
    if w > max_w + 0.5 {
        problems.push(format!("a line is {:.0} px, wider than any {what} in the game ({max_w:.0} px): menus may cut it off or overlap", w));
    }
    if lines > max_lines {
        problems.push(format!("{lines} lines, the game's {what}s use at most {max_lines}"));
    }
    if !m.missing.is_empty() {
        let list: String = m.missing.iter().take(8).collect();
        problems.push(format!("the font has no {list}: those show as blanks or boxes"));
    }
    if m.units > 255 {
        problems.push(format!("{} characters, more than the game's 255-unit text buffer", m.units));
    }
    if problems.is_empty() {
        ui.label(theme::faint_label(format!("Fits: widest line {pct}% of the longest retail {what}")).size(11.0)).on_hover_text(tip);
    } else {
        ui.label(egui::RichText::new(format!("\u{26a0} {}", problems.join("; "))).color(theme::WARN).size(11.5)).on_hover_text(tip);
    }
}

/// How many more items the game can get as new rows: the save's owned-item mask has room for 2,880.
fn new_rows_left(doc: &TableDoc) -> usize {
    crate::data::new_ids::ITEM_LIMIT.saturating_sub(doc.row_count())
}

fn load_catalog_meta(root: &Path) -> HashMap<usize, CatalogEntry> {
    let mut map = HashMap::new();
    let Ok(text) = std::fs::read_to_string(root.join("game_assets/maps/item_catalog.json")) else {
        return map;
    };
    let Ok(serde_json::Value::Array(arr)) = serde_json::from_str::<serde_json::Value>(&text) else {
        return map;
    };
    for entry in arr {
        let Some(row) = entry.get("id").and_then(|v| v.as_u64()).map(|n| n as usize) else {
            continue;
        };
        let cat = entry.get("cat").and_then(|v| v.as_str()).unwrap_or("Other").to_string();
        let sub = entry.get("sub").and_then(|v| v.as_str()).unwrap_or("Other").to_string();
        map.insert(row, CatalogEntry { cat, sub });
    }
    map
}

/// Icon files (ui/item/<stem>.bch) of the game, sorted.
fn icon_files(panel: &mut ItemsPanel, root: &Path) -> Vec<String> {
    panel
        .icon_files
        .get_or_insert_with(|| {
            let mut v: Vec<String> = std::fs::read_dir(root.join("game_data/romfs/ui/item"))
                .map(|rd| {
                    rd.flatten()
                        .filter_map(|e| e.path().file_name()?.to_str()?.strip_suffix(".bch").map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            v.sort();
            v
        })
        .clone()
}

/// Icon picker plus "Import PNG as new icon" (docs/agents/EDITOR_GAPS_PLAN.md 5.2). A new picture goes over an icon file no item
/// row names (LayeredFS cannot add files); tools/item_icon.py writes it into mod/romfs/ui/item and refreshes the preview.
fn icon_row(ui: &mut egui::Ui, panel: &mut ItemsPanel, ctx: &egui::Context, root: &Path, row: usize, f: &Field) {
    let cur = panel.doc.as_ref().map(|d| d.text_value(row, f)).unwrap_or_default();
    let files = icon_files(panel, root);
    let used: std::collections::HashSet<String> =
        panel.doc.as_ref().map(|d| (0..d.row_count()).map(|r| d.text_value(r, f)).collect()).unwrap_or_default();
    // icon file -> the names of the items that show it (so the picker can say "Medicinal herb", not "i_use_001")
    let mut users: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    if let Some(d) = panel.doc.as_ref()
        && let Some(fname) = field_by(d, "name") {
            for r in 0..d.row_count() {
                let n = d.text_value(r, &fname);
                if !n.is_empty() {
                    let v = users.entry(d.text_value(r, f)).or_default();
                    if !v.contains(&n) {
                        v.push(n);
                    }
                }
            }
        }
    let in_mod = |s: &str| root.join("mod/romfs/ui/item").join(format!("{s}.bch")).is_file();
    let free: Vec<String> = files.iter().filter(|s| !used.contains(*s) && !in_mod(s)).cloned().collect();
    let mut pick: Option<String> = None;
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            let tex = panel.icon_tex(ctx, root, &cur);
            draw_icon(ui, tex.as_ref(), 32.0);
            let shared = users.get(&cur).map(|v| v.len()).unwrap_or(0);
            let summary = match shared {
                0 if cur.is_empty() => "No icon".to_string(),
                0 | 1 => "Change icon\u{2026}".to_string(),
                2 => "Shared with 1 other item \u{2014} change\u{2026}".to_string(),
                n => format!("Shared with {} other items \u{2014} change\u{2026}", n - 1),
            };
            egui::ComboBox::from_id_salt("item_icon_pick").selected_text(summary).width(240.0).height(420.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
                ui.add(egui::TextEdit::singleline(&mut panel.icon_filter).hint_text("search by item name").desired_width(300.0));
                let q = panel.icon_filter.to_lowercase();
                let hits: Vec<&String> = files
                    .iter()
                    .filter(|s| q.is_empty() || s.to_lowercase().contains(&q) || users.get(*s).is_some_and(|v| v.iter().any(|n| n.to_lowercase().contains(&q))))
                    .take(400)
                    .collect();
                if hits.is_empty() {
                    ui.label(theme::faint_label("No icon matches. Try another item name."));
                }
                egui::ScrollArea::vertical().max_height(360.0).auto_shrink([false, true]).show(ui, |ui| {
                    egui::Grid::new("item_icon_grid").spacing([4.0, 4.0]).show(ui, |ui| {
                        for (i, s) in hits.iter().enumerate() {
                            let tex = panel.icon_tex(ctx, root, s);
                            let (rect, resp) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::click());
                            let selected = **s == cur;
                            let bg = if selected { theme::BG_SELECT } else if resp.hovered() { theme::BG_HOVER } else { theme::BG_INPUT };
                            ui.painter().rect_filled(rect, 4.0, bg);
                            if selected {
                                ui.painter().rect_stroke(rect, 4.0, egui::Stroke::new(1.5, theme::ACCENT), egui::StrokeKind::Inside);
                            }
                            if let Some(t) = tex {
                                ui.painter().image(t.id(), rect.shrink(3.0), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                            }
                            if !used.contains(*s) {
                                // unused icon: a small dot in the corner
                                ui.painter().circle_filled(rect.right_top() + egui::vec2(-5.0, 5.0), 2.5, theme::INFO);
                            }
                            let who = match users.get(*s).map(|v| v.as_slice()).unwrap_or(&[]) {
                                [] => "Not used by any item".to_string(),
                                [a] => a.clone(),
                                [a, b] => format!("{a}, {b}"),
                                [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
                            };
                            if resp.on_hover_text(format!("{who}\nFile: {s}")).clicked() {
                                pick = Some((*s).clone());
                                ui.close();
                            }
                            if i % 8 == 7 {
                                ui.end_row();
                            }
                        }
                    });
                });
                ui.label(theme::faint_label("Blue dot: an icon no item uses yet."));
            })
            .response
            .on_hover_text(format!("The picture this item shows in menus and shops. Items can share one.\nFile: ui/item/{cur}.bch"));
        });
        ui.horizontal(|ui| {
            // a PNG dropped on the window fills the path
            if let Some(path) = ctx.input(|i| i.raw.dropped_files.iter().next().map(|d| d.path().to_path_buf()))
                && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
                    panel.icon_png = path.to_string_lossy().into_owned();
                }
            crate::ui::file_pick::path_field(ui, "item_icon_png", &mut panel.icon_png, "a PNG picture (or drop it here)", "Choose a picture for the item icon", crate::ui::file_pick::Pick::File(crate::ui::file_pick::PNG), 200.0);
            let target = free.first().cloned();
            let busy = panel.icon_job.running();
            let tip = match &target {
                Some(t) => format!("Scale the PNG to 64x64 (sharp pixels up to 64 px, smooth above), write it over the unused icon file {t} in mod/romfs/ui/item and point this item at it. {} unused icon files left.", free.len()),
                None => "No unused icon file left: every icon file is named by an item row or already replaced in mod/.".to_string(),
            };
            if ui.add_enabled(!busy && target.is_some() && !panel.icon_png.trim().is_empty(), egui::Button::new("Import PNG as new icon")).on_hover_text(tip).clicked() {
                let t = target.unwrap_or_default();
                panel.icon_target = Some((row, t.clone()));
                panel.icon_msg = format!("Writing icon {t}\u{2026}");
                panel.icon_job.start(root, "Importing the icon", "tools.item_icon", vec!["import".into(), panel.icon_png.trim().to_string(), t], None);
            }
            if in_mod(&cur)
                && ui.add_enabled(!busy, egui::Button::new("Restore retail picture")).on_hover_text("Remove the imported picture of this icon file from mod/").clicked() {
                    panel.icon_target = Some((row, cur.clone()));
                    panel.icon_msg = format!("Restoring {cur}\u{2026}");
                    panel.icon_job.start(root, "Restoring the icon", "tools.item_icon", vec!["reset".into(), cur.clone()], None);
                }
        });
        if !panel.icon_msg.is_empty() {
            ui.label(egui::RichText::new(&panel.icon_msg).small().color(if panel.icon_msg.starts_with("Failed") { theme::ERR } else { theme::TEXT_DIM }));
        }
    });
    if let Some(name) = pick.filter(|n| *n != cur) {
        set_icon(panel, row, f, &name);
    }
}

fn set_icon(panel: &mut ItemsPanel, row: usize, f: &Field, name: &str) {
    // The schema keeps the icon column read-only so the generic table editor leaves it alone;
    // here the value comes from the icon picker or the import tool (always an existing ASCII id,
    // which set_text writes as ASCII), so the Items panel may write it.
    let mut f = f.clone();
    f.read_only = false;
    if let Some(doc) = panel.doc.as_mut() {
        match doc.set(row, &f, &Value::Text(name.to_string())) {
            Ok(_) => {
                panel.status.clear();
                panel.status_bad = false;
                panel.filter_dirty = true;
            }
            Err(e) => {
                panel.status = e;
                panel.status_bad = true;
            }
        }
    }
}

/// Free (field, battle) weapon model pairs with the same variant letter (one model_variant byte serves both).
fn weapon_pairs(v: &serde_json::Value) -> Vec<(serde_json::Value, serde_json::Value)> {
    let list = |k: &str| v[k].as_array().cloned().unwrap_or_default();
    let (field, battle) = (list("field"), list("battle"));
    let mut out = Vec::new();
    let mut used_b = std::collections::HashSet::new();
    for f in &field {
        if let Some((i, b)) = battle.iter().enumerate().find(|(i, b)| !used_b.contains(i) && b["variant"] == f["variant"]) {
            used_b.insert(i);
            out.push((f.clone(), b.clone()));
        }
    }
    out
}

/// Model file name for a res_model3d code + variant: "w0100" + 1 -> "w0100b" (codes that already end in
/// a letter are used as they are).
fn model_file(codes: &[String], id: i64, variant: i64) -> Option<String> {
    if id == 65535 {
        return None;
    }
    let code = codes.get(id as usize).filter(|c| !c.is_empty())?;
    let letter = super::items_info::VARIANT_LETTERS.get(variant.clamp(0, 3) as usize).copied().unwrap_or("a");
    Some(if code.ends_with(|c: char| c.is_ascii_alphabetic()) { code.clone() } else { format!("{code}{letter}") })
}

fn pack_exists(panel: &mut ItemsPanel, root: &Path, name: &str) -> bool {
    if let Some(&hit) = panel.pack_exists.get(name) {
        return hit;
    }
    let hit = root.join("game_data/romfs/3d/model").join(format!("{name}.pack")).is_file();
    panel.pack_exists.insert(name.to_string(), hit);
    hit
}

/// "Look in 3D": a live preview of the model the item uses (field or battle copy, or the OBJ being
/// imported), a one-click "look like another item" picker, the colour variant and the raw model picks.
#[allow(clippy::too_many_arguments)]
fn look_card(
    ui: &mut egui::Ui,
    panel: &mut ItemsPanel,
    row: usize,
    is_weapon: bool,
    f: [&Option<Field>; 3],
    data: Option<&crate::app::Data>,
    renderer: std::sync::Arc<std::sync::Mutex<crate::render::gpu::GlRenderer>>,
    jump_model: &mut Option<String>,
    root: &Path,
    stacked: bool,
) {
    use super::items_hero::{battle_stance, equippers, field_stance, pick_member, solo_stance, PARTY};
    use super::items_look::Xform;
    let [f_fmod, f_bmod, f_mvar] = f;
    let fmod = val(panel, row, f_fmod).unwrap_or(65535);
    let bmod = val(panel, row, f_bmod).unwrap_or(65535);
    let var = val(panel, row, f_mvar).unwrap_or(0);
    let kind = panel.doc.as_ref().and_then(|d| field_by(d, "item_kind").map(|f| int_val(d, row, &f))).unwrap_or(0);
    let field_name = model_file(&panel.model_codes, fmod, var);
    let battle_name = model_file(&panel.model_codes, bmod, var);
    let custom_ok = is_weapon && panel.weapon_mode == 1 && !panel.weapon_obj.trim().is_empty();
    // the party member to pose: the one picked below, else whoever can equip it (a one-member item
    // always goes on that member)
    let mask = panel.doc.as_ref().and_then(|d| field_by(d, "equip_mask").map(|f| int_val(d, row, &f))).unwrap_or(0x1FF) as u16;
    let allowed = equippers(mask);
    let member = match panel.look_who {
        Some((r, m)) if r == row && (allowed.is_empty() || allowed.contains(&m)) => m,
        _ => pick_member(kind, mask),
    };
    let hero_battle = battle_stance(kind, member).filter(|_| battle_name.is_some());
    let hero_field = field_stance(kind, member, field_name.is_some()).filter(|_| field_name.is_some() || battle_name.is_some());
    // weapons and shields open on the character; the rest on the bare model
    let wants_hero = hero_battle.is_some();
    if panel.look_view_for != Some(wants_hero) {
        panel.look_view_for = Some(wants_hero);
        panel.look_view = if wants_hero { LOOK_HERO_BATTLE } else if battle_name.is_some() { LOOK_BATTLE } else { LOOK_FIELD };
    }
    let view_ok = match panel.look_view {
        LOOK_IMPORT => custom_ok,
        LOOK_HERO_BATTLE => hero_battle.is_some(),
        LOOK_HERO_FIELD => hero_field.is_some(),
        LOOK_BATTLE => battle_name.is_some(),
        _ => field_name.is_some(),
    };
    if !view_ok {
        panel.look_view = if hero_battle.is_some() { LOOK_HERO_BATTLE } else if battle_name.is_some() { LOOK_BATTLE } else { LOOK_FIELD };
    }

    // ---- what the viewport should show
    let models_ready = data.is_some_and(|d| d.models.ready);
    let find_obj = |name: &str| data.and_then(|d| d.models.items.iter().find(|m| m.name.eq_ignore_ascii_case(name)).map(|m| m.obj.clone()));
    let xform = Xform { scale: panel.weapon_obj_scale, offset: panel.weapon_obj_offset, rot: panel.weapon_obj_rot };
    let shown_name = match panel.look_view {
        LOOK_FIELD => field_name.clone(),
        LOOK_HERO_FIELD => field_name.clone().or_else(|| battle_name.clone()),
        _ => battle_name.clone(),
    };
    if panel.look_view == LOOK_IMPORT {
        let path = panel.weapon_obj.trim().to_string();
        let key = format!("obj:{path}|{}|{:?}|{:?}", xform.scale, xform.offset, xform.rot);
        let obj = Some(std::path::PathBuf::from(&path)).filter(|p| p.is_file());
        panel.look.request(&key, obj, Some(xform), "That OBJ file was not found");
    } else if let Some(name) = &shown_name {
        if models_ready {
            let obj = find_obj(name);
            panel.look.request(&format!("model:{name}"), obj, None, &format!("{name} has no exported 3D files (run the asset export)"));
        } else {
            panel.look.request("pending", None, None, "Indexing models\u{2026}");
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
    } else {
        panel.look.request("none", None, None, "No model set");
    }
    let stance = match panel.look_view {
        LOOK_HERO_BATTLE => hero_battle.clone(),
        LOOK_HERO_FIELD => hero_field.clone(),
        // a whip on its own: coiled by its idle clip like in the game, not the straight bind shape
        LOOK_BATTLE if kind == 19 => {
            let pack = battle_stance(kind, member).map(|s| s.pack).filter(|p| p.ends_with("_whp")).unwrap_or_else(|| "pc003_001_whp".to_string());
            Some(solo_stance(pack))
        }
        _ => None,
    };
    let hero_frame = match (&stance, models_ready) {
        (Some(st), true) => {
            let item = shown_name.as_ref().and_then(|n| find_obj(n).map(|o| (n.clone(), o)));
            panel.hero.request(root, find_obj(&st.model), st, item);
            panel.hero.frame(ui.input(|i| i.time))
        }
        _ => None,
    };

    // beside its controls in the form; above them in the narrow preview column
    let layout = if stacked { egui::Layout::top_down(egui::Align::Min) } else { egui::Layout::left_to_right(egui::Align::Min) };
    ui.with_layout(layout, |ui| {
        // ---- viewport + which picture to show
        ui.vertical(|ui| {
            let view_w = if stacked { ui.available_width() } else { 300.0 };
            ui.set_width(view_w);
            panel.look.show(ui, renderer, egui::vec2(view_w, if stacked { view_w * 0.8 } else { 260.0 }), hero_frame);
            if matches!(panel.look_view, LOOK_BATTLE | LOOK_FIELD)
                && let (Some(name), Some(len)) = (&shown_name, panel.look.length)
            {
                panel.ref_len = Some((name.clone(), len));
            }
            ui.add_space(4.0);
            let who_b = hero_battle.as_ref().map(|s| format!("{} in battle", s.who)).unwrap_or_default();
            let mut views: Vec<(usize, String, bool, &str)> = Vec::new();
            if hero_battle.is_some() {
                views.push((LOOK_HERO_BATTLE, who_b, true, "The party member in their battle stance, holding the battle model where the game attaches it"));
            }
            if hero_field.is_some() {
                let tip = if field_name.is_some() {
                    "The party member standing in the field with the field model"
                } else {
                    "The party member standing in the field with the battle model (this item has no separate field model)"
                };
                views.push((LOOK_HERO_FIELD, format!("{} walking around", PARTY[member].name), true, tip));
            }
            views.push((LOOK_BATTLE, "Battle model".into(), battle_name.is_some(), "The model on its own: the bare weapon held in a fight"));
            if field_name.is_some() {
                views.push((LOOK_FIELD, "Field model".into(), true, "The model on its own: the copy carried while walking around (swords in their scabbard)"));
            }
            if is_weapon {
                views.push((LOOK_IMPORT, "Your import".into(), custom_ok, "The 3D model you are importing below, with its size, turn and position applied"));
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                for (id, label, enabled, tip) in &views {
                    if ui.add_enabled(*enabled, egui::Button::selectable(panel.look_view == *id, label.as_str())).on_hover_text(*tip).clicked() {
                        panel.look_view = *id;
                    }
                }
            });
            // several members can equip it: choose who holds it
            if matches!(panel.look_view, LOOK_HERO_BATTLE | LOOK_HERO_FIELD) && stance.is_some() && allowed.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                    ui.label(theme::faint_label("On:"));
                    for &m in &allowed {
                        if ui.add(egui::Button::selectable(m == member, PARTY[m].name).small()).on_hover_text("Show the item on this party member (from Equippable By)").clicked() {
                            panel.look_who = Some((row, m));
                        }
                    }
                });
            }
            if let Some(st) = &stance {
                if panel.hero.loading {
                    ui.label(theme::faint_label(format!("Loading {} and the {} pose\u{2026}", if st.who.is_empty() { "the model" } else { st.who }, st.pack)));
                } else if let Some(e) = &panel.hero.error {
                    ui.label(egui::RichText::new(format!("Could not pose {}: {e}", if st.who.is_empty() { "the model" } else { st.who })).size(11.0).color(theme::WARN));
                }
                if !st.note.is_empty() {
                    ui.label(egui::RichText::new(&st.note).size(11.0).color(theme::TEXT_FAINT));
                }
            } else if let Some(len) = panel.look.length {
                ui.label(theme::faint_label(format!("{len:.2} units long")));
            }
            if let Some(name) = &shown_name
                && panel.look_view != LOOK_IMPORT
                && root.join("mod/romfs/3d/model").join(format!("{name}.pack")).is_file()
            {
                ui.label(egui::RichText::new("Your mod replaces this model file; the preview shows the game's original.").size(11.0).color(theme::WARN));
            }
        });
        ui.add_space(10.0);

        // ---- right: choose the look
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            let slot = panel.doc.as_ref().and_then(|d| field_by(d, "equip_slot")).and_then(|f| panel.doc.as_ref().map(|d| int_val(d, row, &f)));
            ui.label(theme::dim_label("Look like another item"));
            ui.label(theme::faint_label("Copies that item's 3D models and colour."));
            let mut copy_from: Option<usize> = None;
            egui::ComboBox::from_id_salt(("look_like", row)).selected_text("Pick an item\u{2026}").width(250.0).height(380.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
                ui.add(egui::TextEdit::singleline(&mut panel.look_search).hint_text("Search\u{2026}"));
                let q = panel.look_search.trim().to_lowercase();
                let mut seen = std::collections::HashSet::new();
                let Some(doc) = panel.doc.as_ref() else { return };
                let (Some(fn_), Some(fs), Some(fb), Some(fu), Some(fv)) = (field_by(doc, "name"), field_by(doc, "equip_slot"), field_by(doc, "battle_model"), field_by(doc, "upgrade_level"), field_by(doc, "model_variant")) else { return };
                let mut shown = 0;
                for r in 0..doc.row_count() {
                    if r == row || int_val(doc, r, &fu) != 0 || int_val(doc, r, &fb) == 65535 || slot.is_some_and(|s| int_val(doc, r, &fs) != s) {
                        continue;
                    }
                    if !seen.insert((int_val(doc, r, &fb), int_val(doc, r, &fv))) {
                        continue;
                    }
                    let name = doc.text_value(r, &fn_).split_whitespace().collect::<Vec<_>>().join(" ");
                    if name.is_empty() || (!q.is_empty() && !name.to_lowercase().contains(&q)) {
                        continue;
                    }
                    if ui.selectable_label(false, &name).clicked() {
                        ui.close();
                        copy_from = Some(r);
                    }
                    shown += 1;
                    if shown >= 200 {
                        break;
                    }
                }
            });
            if let Some(src) = copy_from {
                for f in [f_fmod, f_bmod, f_mvar].into_iter().flatten() {
                    if let Some(v) = panel.doc.as_ref().map(|d| int_val(d, src, f)) {
                        set_int(panel, row, f, v);
                    }
                }
            }

            ui.add_space(8.0);
            let base_row = if bmod != 65535 { bmod } else { fmod };
            if let Some(fv) = f_mvar
                && base_row != 65535
            {
                ui.horizontal(|ui| {
                    ui.label(theme::dim_label("Colour")).on_hover_text(
                        "Same shape, different paint. The game adds this letter to both model file names (w0100a, w0100b, \u{2026}); \
                         the bronze and copper versions of a sword are the same model in two colours.",
                    );
                    let base = panel.model_codes.get(base_row as usize).cloned().unwrap_or_default();
                    let lettered = base.ends_with(|c: char| c.is_ascii_alphabetic());
                    let mut items: Vec<(String, bool, bool, String)> = Vec::new();
                    for (k, l) in super::items_info::VARIANT_LETTERS.iter().enumerate() {
                        let file = format!("{base}{l}");
                        let exists = lettered || pack_exists(panel, root, &file);
                        let tip = if exists { format!("Model file {file}") } else { format!("The game has no {file}") };
                        items.push((l.to_uppercase(), var == k as i64, exists, tip));
                    }
                    let refs: Vec<(&str, bool, bool, &str)> = items.iter().map(|(a, b, c, d)| (a.as_str(), *b, *c, d.as_str())).collect();
                    if let Some(i) = icons::segmented(ui, &refs) {
                        set_int(panel, row, fv, i as i64);
                    }
                    revert_field_btn(ui, panel, row, fv);
                });
            }

            ui.add_space(8.0);
            let two = is_weapon || field_name.is_some();
            ui.label(theme::dim_label(if two { "The two models" } else { "The model" }));
            if two {
                ui.label(theme::faint_label("One for fights, one for walking around. Without a field model the battle model is used for both."));
            }
            egui::Grid::new(("item_models_grid", row)).num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                for (label, field_opt, file, is_battle, tip) in [
                    ("Battle", f_bmod, &battle_name, true, "The bare weapon held in a fight"),
                    ("Field", f_fmod, &field_name, false, "Carried while walking around; swords are in their scabbard"),
                ] {
                    let Some(f) = field_opt else { continue };
                    if !two && !is_battle {
                        continue;
                    }
                    ui.label(theme::dim_label(if two { label } else { "Model" })).on_hover_text(tip);
                    ui.horizontal(|ui| {
                        let who = file.as_ref().map(|n| model_owner(panel, n, row)).unwrap_or_else(|| "none".into());
                        let r = ui.add(egui::Button::new(clip_text(&who, 22)).min_size(egui::vec2(150.0, 0.0)));
                        let tip = file.as_ref().map(|n| format!("Model file {n}. Click to choose another model.")).unwrap_or_else(|| "Click to choose a model".into());
                        if r.on_hover_text(tip).clicked() {
                            panel.model_pick = Some(is_battle);
                            panel.model_picker.open();
                        }
                        revert_field_btn(ui, panel, row, f);
                        if let Some(name) = file
                            && icons::small_icon_button(ui, Icon::External, true, "Open this model in the Models view").clicked()
                        {
                            *jump_model = Some(name.clone());
                        }
                    });
                    ui.end_row();
                }
            });
        });
    });

    if is_weapon {
        weapon_import(ui, panel, root, row);
    }
}

/// Weapons, shields and Tockle gear: the kinds whose battle or field model the game shows.
fn kind_has_model(doc: &TableDoc, row: usize) -> bool {
    let kind = field_by(doc, "item_kind").map_or(0, |f| int_val(doc, row, &f));
    matches!(kind, 11..=22 | 36)
}

/// Puts an effect into the first free of the four slots.
fn add_effect(panel: &mut ItemsPanel, row: usize, effect: i64) {
    for n in 1..=4 {
        let field = |what: &str| panel.doc.as_ref().and_then(|d| field_by(d, &format!("effect_{n}_{what}")));
        let (Some(id), Some(value)) = (field("id"), field("val")) else { continue };
        if panel.doc.as_ref().is_some_and(|d| int_val(d, row, &id) == 255) {
            set_int(panel, row, &id, effect);
            set_int(panel, row, &value, 0);
            return;
        }
    }
}

/// Model file -> the items using it (one per name), in table order.
fn model_owners(doc: &TableDoc, codes: &[String]) -> HashMap<String, Vec<(usize, String)>> {
    let mut out: HashMap<String, Vec<(usize, String)>> = HashMap::new();
    let (Some(fname), Some(fb), Some(ff), Some(fv)) = (field_by(doc, "name"), field_by(doc, "battle_model"), field_by(doc, "field_model"), field_by(doc, "model_variant")) else {
        return out;
    };
    for r in 0..doc.row_count() {
        for f in [&fb, &ff] {
            let Some(file) = model_file(codes, int_val(doc, r, f), int_val(doc, r, &fv)) else { continue };
            let name = doc.text_value(r, &fname).split_whitespace().collect::<Vec<_>>().join(" ");
            let list = out.entry(file).or_default();
            if !name.is_empty() && list.iter().all(|x| x.1 != name) {
                list.push((r, name));
            }
        }
    }
    out
}

/// A readable name for a model file: the first item that uses it ("Iron broadsword", another than `this_row`
/// if there is one), or "spare model" when no item does.
fn model_owner(panel: &mut ItemsPanel, file: &str, this_row: usize) -> String {
    let Some(doc) = panel.doc.as_ref() else { return file.to_string() };
    if panel.owners.0 != Some(doc.edit_count()) {
        panel.owners = (Some(doc.edit_count()), model_owners(doc, &panel.model_codes));
    }
    let list = panel.owners.1.get(file).map(Vec::as_slice).unwrap_or_default();
    list.iter().find(|x| x.0 != this_row).or(list.first()).map_or_else(|| format!("spare model {file}"), |x| x.1.clone())
}

/// The start of the model names of an item kind (battle, field); only the four kinds carried in a scabbard or
/// on the belt have field models of their own.
fn model_prefix(kind: i64, battle: bool) -> Option<&'static str> {
    Some(match (kind, battle) {
        (11, false) => "w13",
        (12, false) => "w15",
        (15, false) => "w16",
        (16, false) => "w14",
        (11, _) => "w01",
        (12, _) => "w03",
        (13, _) => "w07",
        (14, _) => "w04",
        (15, _) => "w10",
        (16, _) => "w02",
        (17, _) => "w08",
        (18, _) => "w06",
        (19, _) => "w09",
        (20, _) => "w05",
        (21, _) => "w11",
        (22, _) => "w12",
        (36, _) => "w20",
        _ => return None,
    })
}

/// The model picker window: every model of the slot as a picture with the item that uses it.
fn model_picker_window(app: &mut ViewerApp, ctx: &egui::Context) {
    use super::items_pick::{Tile, Window, FULL};
    let Some(is_battle) = app.panels.items.model_pick else { return };
    let p = &mut app.panels.items;
    let row = p.selected;
    let Some(doc) = p.doc.as_ref() else { return };
    let get = |n: &str| field_by(doc, n).map(|f| int_val(doc, row, &f)).unwrap_or(0);
    let current = (get(if is_battle { "battle_model" } else { "field_model" }) as u16, get("model_variant") as u8);
    let kind = get("item_kind");
    let edits = doc.edit_count();
    let Some(own) = model_prefix(kind, is_battle) else {
        p.model_pick = None;
        return;
    };
    let (kinds, more) = match kind {
        11..=20 => (11..=20, Some(("Every weapon type", "Also the models of other weapons. The hand holds them the same way."))),
        21 | 22 => (21..=22, Some(("All shields", "Small and large shields"))),
        _ => (kind..=kind, None),
    };
    let mut picker = std::mem::take(&mut p.model_picker);
    let prefixes: Vec<&str> = if picker.all { kinds.filter_map(|k| model_prefix(k, is_battle)).collect() } else { vec![own] };
    let root = app.dirs.root.clone();
    picker.fill(format!("{is_battle}|{prefixes:?}|{edits}"), || {
        let mut tiles = Vec::new();
        let codes = p.model_codes.clone();
        for id in (0..codes.len()).filter(|&i| prefixes.iter().any(|x| codes[i].starts_with(x))) {
            let mut last = None;
            for k in 0..super::items_info::VARIANT_LETTERS.len() as u8 {
                let Some(file) = model_file(&codes, id as i64, k as i64).filter(|f| last.as_ref() != Some(f)) else { break };
                if pack_exists(p, &root, &file) {
                    tiles.push(Tile { value: (id as u16, k), name: model_owner(p, &file, usize::MAX), file: file.clone() });
                }
                last = Some(file);
            }
        }
        tiles
    });
    let window = Window {
        title: if is_battle { "Choose the battle model" } else { "Choose the field model" },
        subtitle: "the colour is shared by both models",
        current: Some(current),
        more,
    };
    let mut open = true;
    let picked = picker.show(app, ctx, &window, &mut open, &mut |app, ui, file| super::editor::get_model_thumb(app, ui, file).map(|t| vec![(t, FULL, 1.0)]));
    let p = &mut app.panels.items;
    p.model_picker = picker;
    if let Some((id, k)) = picked {
        for (name, value) in [(if is_battle { "battle_model" } else { "field_model" }, id as i64), ("model_variant", k as i64)] {
            if let Some(f) = p.doc.as_ref().and_then(|d| field_by(d, name)) {
                set_int(p, row, &f, value);
            }
        }
    }
    if !open {
        p.model_pick = None;
    }
}

/// "Make your own model": extrude a pixel-art PNG or import a 3D OBJ (+MTL) into a spare field + battle
/// model pair, write both into mod/romfs/3d/model and point this item at them.
fn weapon_import(ui: &mut egui::Ui, panel: &mut ItemsPanel, root: &Path, row: usize) {
    ui.add_space(10.0);
    ui.separator();
    ui.add_space(4.0);
    ui.label(egui::RichText::new("Make your own model").strong().color(theme::TEXT));
    ui.add_space(2.0);
    if let Some(m) = crate::ui::icons::segmented(
        ui,
        &[
            ("Draw it (pixel PNG)", panel.weapon_mode == 0, true, "Draw the weapon as a small picture; it is turned into a chunky 3D blade"),
            ("Import a 3D model (.obj)", panel.weapon_mode == 1, true, "Use a model made in Blender or similar, with its textures"),
        ],
    ) {
        panel.weapon_mode = m;
    }
    ui.label(theme::faint_label(if panel.weapon_mode == 0 {
        "Draw the weapon in any pixel editor (16\u{d7}16 to 32\u{d7}32 works well), transparent background. Each pixel becomes a little block."
    } else {
        "An .obj file (with its .mtl and textures next to it). Its origin, the point (0, 0, 0), ends up in the character's hand."
    }));
    ui.add_space(6.0);

    if panel.weapon_free.is_none() && !panel.weapon_job.running() && panel.weapon_kind.is_empty() {
        panel.weapon_kind = "free".into();
        panel.weapon_job.start(root, "Looking for free weapon models", "tools.weapon_model", vec!["free".into()], None);
    }
    let pairs = panel.weapon_free.as_ref().map(weapon_pairs).unwrap_or_default();
    let busy = panel.weapon_job.running();
    let ref_len = panel.ref_len.clone();

    if panel.weapon_mode == 0 {
        crate::ui::file_pick::path_field(ui, "weapon_png", &mut panel.weapon_png, "your drawing (.png)", "Choose the weapon drawing", crate::ui::file_pick::Pick::File(crate::ui::file_pick::PNG), 340.0);
        if !panel.weapon_png.trim().is_empty() {
            ui.add_space(6.0);
            let png = panel.weapon_png.clone();
            ui.horizontal_top(|ui| {
                let size = super::items_look::sprite_grip(ui, &mut panel.sprite_tex, &png, &mut panel.weapon_grip, 200.0);
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    ui.label(theme::dim_label("Where the hand holds it"));
                    ui.label(theme::faint_label(format!(
                        "Click the picture. Now: pixel {}, {} (from the bottom left).",
                        panel.weapon_grip[0].floor(),
                        panel.weapon_grip[1].floor()
                    )));
                    ui.add_space(8.0);
                    ui.label(theme::dim_label("How it is drawn"));
                    if let Some(o) = crate::ui::icons::segmented(
                        ui,
                        &[
                            ("Diagonal", panel.weapon_orient == 0, true, "Handle at the bottom left, tip at the top right (the usual way to draw a sword)"),
                            ("Upright", panel.weapon_orient == 1, true, "Handle at the bottom, tip straight up (staffs, axes)"),
                        ],
                    ) {
                        panel.weapon_orient = o;
                    }
                    ui.add_space(8.0);
                    ui.label(theme::dim_label("Size"));
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut panel.weapon_px).range(0.005..=0.5).speed(0.002).suffix(" per pixel"))
                            .on_hover_text("How long one pixel is in the game world");
                    });
                    if let Some([w, h]) = size {
                        let len = if panel.weapon_orient == 1 { h as f32 } else { (w.max(h) as f32) * std::f32::consts::SQRT_2 } * panel.weapon_px;
                        let cmp = ref_len.as_ref().map(|(n, l)| format!(" (this item's current model {n} is {l:.2})")).unwrap_or_default();
                        ui.label(theme::faint_label(format!("About {len:.2} units long in game{cmp}.")));
                    }
                });
            });
        }
    } else {
        if crate::ui::file_pick::path_field(ui, "weapon_obj", &mut panel.weapon_obj, "your model (.obj)", "Choose the weapon 3D OBJ", crate::ui::file_pick::Pick::File(crate::ui::file_pick::OBJ), 340.0) {
            panel.look_view = 2;
        }
        if !panel.weapon_obj.trim().is_empty() {
            ui.add_space(6.0);
            egui::Grid::new("weapon_obj_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label(theme::dim_label("Size"));
                ui.horizontal(|ui| {
                    if ui.add(egui::DragValue::new(&mut panel.weapon_obj_scale).range(0.001..=100.0).speed(0.01).prefix("\u{d7} ")).on_hover_text("Multiplies the model's size").changed() {
                        panel.look_view = 2;
                    }
                    let now = if panel.look_view == 2 { panel.look.length.map(|l| format!("now {l:.2} long")) } else { None };
                    let cmp = ref_len.as_ref().map(|(n, l)| format!("{n} is {l:.2}")).unwrap_or_default();
                    let text = [now.unwrap_or_default(), cmp].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" \u{b7} ");
                    ui.label(theme::faint_label(text));
                });
                ui.end_row();

                ui.label(theme::dim_label("Turn")).on_hover_text("Degrees around the X, Y and Z axes, applied before size and position");
                ui.horizontal(|ui| {
                    for (k, axis) in ["X", "Y", "Z"].iter().enumerate() {
                        if ui.add(egui::DragValue::new(&mut panel.weapon_obj_rot[k]).range(-360.0..=360.0).speed(1.0).prefix(format!("{axis} ")).suffix("\u{b0}")).changed() {
                            panel.look_view = 2;
                        }
                    }
                    if crate::ui::widgets::btn_small(ui, "reset").clicked() {
                        panel.weapon_obj_rot = [0.0; 3];
                    }
                });
                ui.end_row();

                ui.label(theme::dim_label("Move")).on_hover_text("Shifts the model so the part the hand should hold sits on the origin (the grid centre in the preview)");
                ui.horizontal(|ui| {
                    for (k, axis) in ["X", "Y", "Z"].iter().enumerate() {
                        if ui.add(egui::DragValue::new(&mut panel.weapon_obj_offset[k]).speed(0.01).prefix(format!("{axis} "))).changed() {
                            panel.look_view = 2;
                        }
                    }
                    if crate::ui::widgets::btn_small(ui, "reset").clicked() {
                        panel.weapon_obj_offset = [0.0; 3];
                    }
                });
                ui.end_row();

                ui.label(theme::dim_label("Surface"));
                ui.horizontal(|ui| {
                    ui.checkbox(&mut panel.weapon_obj_nearest, "Pixel-sharp texture").on_hover_text("No smoothing between texture pixels: for pixel-art textures");
                    ui.checkbox(&mut panel.weapon_obj_double_sided, "Show both sides").on_hover_text("Draw the back of every face too: for thin blades made of single planes");
                });
                ui.end_row();
            });
            ui.label(theme::faint_label("Switch the preview above to \"Your import\" to see these changes live."));
        }
    }

    // ---- which spare model files it goes into
    ui.add_space(8.0);
    if pairs.is_empty() {
        ui.label(theme::faint_label(if busy { "Looking for spare model files\u{2026}" } else { "No spare weapon model files left." }));
    } else {
        panel.weapon_pick = panel.weapon_pick.min(pairs.len() - 1);
        let (f, b) = &pairs[panel.weapon_pick];
        let name = |v: &serde_json::Value| v["model"].as_str().unwrap_or("?").to_string();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(theme::faint_label(format!(
                "Goes into the spare files {} (field) and {} (battle): models no item uses, so nothing else in the game changes. {} spare pairs left.",
                name(f),
                name(b),
                pairs.len()
            )))
            .on_hover_text(
                "The 3DS game only loads model files it already knows (a mod can replace files, not add new ones), \
                 so a new weapon model is written over one of the weapon models no item points at.",
            );
        });
        egui::CollapsingHeader::new(theme::faint_label("Use other spare files")).id_salt("weapon_pair_pick").default_open(false).show(ui, |ui| {
            let lbl = |p: &(serde_json::Value, serde_json::Value)| {
                let mark = if p.0["in_mod"].as_bool() == Some(true) || p.1["in_mod"].as_bool() == Some(true) { "  (already used by your mod)" } else { "" };
                format!("{} + {}{mark}", p.0["model"].as_str().unwrap_or("?"), p.1["model"].as_str().unwrap_or("?"))
            };
            egui::ComboBox::from_id_salt("weapon_pair").selected_text(lbl(&pairs[panel.weapon_pick])).width(280.0).show_ui(ui, |ui| {
                for (i, p) in pairs.iter().enumerate() {
                    ui.selectable_value(&mut panel.weapon_pick, i, lbl(p));
                }
            });
        });
    }

    // ---- build
    let has_src = if panel.weapon_mode == 0 { !panel.weapon_png.trim().is_empty() } else { !panel.weapon_obj.trim().is_empty() };
    let why_not = if busy {
        Some("working\u{2026}")
    } else if !has_src {
        Some(if panel.weapon_mode == 0 { "choose your drawing first" } else { "choose your .obj first" })
    } else if pairs.is_empty() {
        Some("no spare model files left")
    } else {
        None
    };
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let clicked = ui
            .add_enabled(why_not.is_none(), theme::filled_button("Build and use this model", theme::ACCENT))
            .on_hover_text("Builds the field and battle model files into mod/romfs/3d/model and points this item at them")
            .clicked();
        if let Some(reason) = why_not {
            ui.label(theme::faint_label(reason));
        }
        if !clicked {
            return;
        }
        let (f, b) = &pairs[panel.weapon_pick];
        let spec = |v: &serde_json::Value| format!("{}:{}", v["row"].as_u64().unwrap_or(0), v["variant"].as_u64().unwrap_or(0));
        panel.weapon_kind = "build".into();
        panel.weapon_target = Some(row);
        panel.weapon_msg = "Building the weapon model\u{2026}".into();
        let args = if panel.weapon_mode == 0 {
            vec![
                "sprite".into(),
                panel.weapon_png.trim().to_string(),
                "--field".into(),
                spec(f),
                "--battle".into(),
                spec(b),
                "--grip".into(),
                format!("{},{}", panel.weapon_grip[0], panel.weapon_grip[1]),
                "--px".into(),
                format!("{}", panel.weapon_px),
                "--orient".into(),
                if panel.weapon_orient == 1 { "vertical".into() } else { "diagonal".into() },
            ]
        } else {
            let mut a = vec![
                "obj".into(),
                panel.weapon_obj.trim().to_string(),
                "--field".into(),
                spec(f),
                "--battle".into(),
                spec(b),
                "--scale".into(),
                format!("{}", panel.weapon_obj_scale),
                "--offset".into(),
                format!("{},{},{}", panel.weapon_obj_offset[0], panel.weapon_obj_offset[1], panel.weapon_obj_offset[2]),
                "--rot".into(),
                format!("{},{},{}", panel.weapon_obj_rot[0], panel.weapon_obj_rot[1], panel.weapon_obj_rot[2]),
            ];
            if panel.weapon_obj_nearest {
                a.push("--nearest".into());
            }
            if panel.weapon_obj_double_sided {
                a.push("--double-sided".into());
            }
            a
        };
        panel.weapon_job.start(root, "Building the weapon model", "tools.weapon_model", args, None);
    });
    if !panel.weapon_msg.is_empty() {
        ui.label(egui::RichText::new(&panel.weapon_msg).small().color(if panel.weapon_msg.starts_with("Failed") { theme::ERR } else { theme::TEXT_DIM }));
    }
}

fn poll_weapon_job(panel: &mut ItemsPanel, ctx: &egui::Context) {
    if panel.weapon_job.running() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    let Some(res) = panel.weapon_job.poll() else { return };
    let kind = std::mem::take(&mut panel.weapon_kind);
    let last = res.stdout.lines().rev().find(|l| l.trim_start().starts_with('{')).unwrap_or("").to_string();
    let json = serde_json::from_str::<serde_json::Value>(&last).ok();
    if !res.ok {
        panel.weapon_msg = format!("Failed: {}", res.summary());
        if kind == "free" {
            panel.weapon_free = Some(serde_json::json!({}));
        }
        return;
    }
    if kind == "free" {
        panel.weapon_free = json;
        return;
    }
    let Some(v) = json else { return };
    if let Some(row) = panel.weapon_target.take() {
        for k in ["field_model", "battle_model", "model_variant"] {
            if let (Some(f), Some(n)) = (panel.doc.as_ref().and_then(|d| field_by(d, k)), v[k].as_i64()) {
                set_int(panel, row, &f, n);
            }
        }
    }
    panel.weapon_msg = "Weapon models written to mod/romfs/3d/model; this item now points at them (Save to mod writes the item row).".into();
    panel.weapon_free = None; // re-list (the pair is now "already replaced")
}

fn poll_icon_job(panel: &mut ItemsPanel, ctx: &egui::Context) {
    if panel.icon_job.running() {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    let Some(res) = panel.icon_job.poll() else { return };
    let target = panel.icon_target.take();
    if !res.ok {
        panel.icon_msg = format!("Failed: {}", res.summary());
        return;
    }
    panel.icon_msg = format!("{} (Save to mod writes the item row)", res.summary());
    if let Some((row, stem)) = target {
        panel.icon_cache.remove(&stem);
        ctx.forget_image(&format!("item_ed_icon/{stem}"));
        if let Some(f) = panel.doc.as_ref().and_then(|d| field_by(d, "icon"))
            && panel.doc.as_ref().map(|d| d.text_value(row, &f)).unwrap_or_default() != stem {
                set_icon(panel, row, &f, &stem);
            }
    }
}

const PREVIEW_GAP: f32 = 18.0;

/// The item as the player meets it: big icon, name, price and the bag description.
fn item_preview(
    ui: &mut egui::Ui,
    tex: Option<&egui::TextureHandle>,
    name: &str,
    crumb: &str,
    prices: Option<(i64, i64)>,
    desc: &str,
    summary: &str,
) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(96.0, 96.0), egui::Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, 10.0, theme::BG_INPUT);
        p.rect_stroke(rect, 10.0, egui::Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
        if let Some(t) = tex {
            let inner = rect.shrink(14.0);
            p.image(t.id(), inner, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
        }
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.add_space(10.0);
            let name = if name.is_empty() { "Unnamed item" } else { name };
            ui.label(egui::RichText::new(name).size(18.0).strong().color(theme::TEXT));
            ui.label(egui::RichText::new(crumb).size(12.0).color(theme::ACCENT));
            match prices {
                Some((buy, sell)) if buy > 0 => {
                    ui.label(theme::dim_label(format!("Costs {buy} G \u{b7} sells for {sell} G")));
                }
                Some((_, sell)) if sell > 0 => {
                    ui.label(theme::dim_label(format!("Not sold in shops \u{b7} sells for {sell} G")));
                }
                _ => {}
            }
        });
    });
    let desc = desc.trim();
    if !desc.is_empty() {
        ui.add_space(12.0);
        // the bag's help box: navy with a light rim, as in the game menus
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(0x16, 0x1d, 0x36))
            .stroke(egui::Stroke::new(2.0, egui::Color32::from_rgb(0xe6, 0xea, 0xf2)))
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(egui::RichText::new(desc).size(14.0).color(egui::Color32::WHITE));
            });
    }
    if !summary.is_empty() {
        ui.add_space(8.0);
        ui.label(theme::dim_label(summary));
    }
}

fn draw_icon(ui: &mut egui::Ui, tex: Option<&egui::TextureHandle>, size: f32) {
    let dim = egui::vec2(size, size);
    if let Some(t) = tex {
        ui.add(egui::Image::new((t.id(), dim)).fit_to_exact_size(dim));
    } else {
        let (rect, _) = ui.allocate_exact_size(dim, egui::Sense::hover());
        ui.painter().rect_filled(rect, 4.0, theme::BG_INPUT);
        ui.painter().rect_stroke(rect, 4.0, egui::Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
    }
}

pub(super) fn field_by(doc: &TableDoc, name: &str) -> Option<Field> {
    doc.fields().iter().find(|f| f.name == name).cloned()
}

pub(super) fn int_val(doc: &TableDoc, row: usize, field: &Field) -> i64 {
    match doc.value(row, field) {
        Value::Int(v) => v,
        _ => 0,
    }
}

fn row_is_dirty(doc: &TableDoc, row: usize) -> bool {
    doc.fields().iter().any(|f| doc.is_dirty(row, f))
}

fn set_int(panel: &mut ItemsPanel, row: usize, field: &Field, value: i64) {
    if let Some(doc) = panel.doc.as_mut() {
        if let Err(e) = doc.set(row, field, &Value::Int(value)) {
            panel.status = e;
            panel.status_bad = true;
        } else {
            panel.status.clear();
            panel.status_bad = false;
        }
    }
}

fn revert_field_btn(ui: &mut egui::Ui, panel: &mut ItemsPanel, row: usize, field: &Field) -> bool {
    let dirty = panel.doc.as_ref().is_some_and(|d| d.is_dirty(row, field));
    if !dirty {
        return false;
    }
    let orig = panel.doc.as_ref().map(|d| d.pristine_display(row, field)).unwrap_or_default();
    let tip = format!("Revert {} to original ({})", field.name, orig.replace('\n', " "));
    if icons::icon_button_sized(ui, Icon::Undo, egui::vec2(20.0, 20.0), false, true, Some(theme::ACCENT), &tip).clicked() {
        if let Some(doc) = panel.doc.as_mut() {
            doc.revert_field(row, field);
        }
        panel.filter_dirty = true;
        return true;
    }
    false
}

fn card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    crate::ui::widgets::form_card(ui, title, body);
}

#[cfg(test)]
mod model_tests {
    use super::*;

    /// What the pickers offer is what the game's own items use.
    #[test]
    fn only_things_held_in_the_hand_have_models() {
        let dirs = crate::utils::Dirs::detect();
        let bytes = dirs.root.join("game_data/packs/syscmn/item.bxon");
        let Some(doc) = TableDoc::open(&dirs, ITEM_REL).filter(|_| bytes.is_file()) else { return };
        let codes = super::super::items_info::load_model_codes(&dirs.root);
        let get = |r: usize, n: &str| int_val(&doc, r, &field_by(&doc, n).unwrap());
        let mut odd = 0;
        for r in 0..2875 {
            for (field, battle) in [("battle_model", true), ("field_model", false)] {
                let id = get(r, field);
                if id == 65535 {
                    continue;
                }
                assert!(kind_has_model(&doc, r), "item row {r}");
                // two greatswords use sword models
                odd += !codes[id as usize].starts_with(model_prefix(get(r, "item_kind"), battle).unwrap()) as usize;
            }
        }
        assert!(odd <= 2, "{odd}");
        let owners = model_owners(&doc, &codes);
        assert!(owners.len() > 200 && owners.keys().all(|f| f.starts_with('w')), "{}", owners.len());
    }
}
