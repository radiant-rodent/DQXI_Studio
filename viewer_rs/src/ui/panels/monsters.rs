//! Dedicated Monster Editor & Creator pairing `gamecmn/enemy_base.json`
//! (identity, family, level, model, scale) and `gamecmn/enemy_battle.json`
//! (decoded elemental & status resistances, battle multipliers, motions/AI/sounds)
//! with a thumbnail-card browser and a live, animated 3D model preview.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use eframe::egui;

use crate::app::{paint_mesh_viewport_posed, ViewerApp};
use crate::data::tables::{decode_string, Field, FieldType, TableDoc, Value};
use crate::math::Vec3;
use crate::render::camera::Camera;
use crate::render::gpu::RenderOptions;
use crate::render::mesh::{Bounds, Mesh, STRIDE};
use crate::theme;
use crate::ui::icons::{self, Icon};
use crate::ui::panels::model_anim::AnimPlayer;
use crate::ui::panels::monster_ai::{self, Entry, SkillInfo};
use crate::ui::panels::monster_import::{self, FamilyChoice, MonsterImportDialog};

const LIST_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::left("monsters_master_list", "Monsters", crate::ui::icons::Icon::Tree);
const PREVIEW_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::right("monsters_3d_preview", "Preview", crate::ui::icons::Icon::Eye);

const BASE_REL: &str = "gamecmn/enemy_base.json";
const BATTLE_REL: &str = "gamecmn/enemy_battle.json";
const BATTLE_ACTION_REL: &str = "battlecmn/enemy_battleAction.json";
const ITEM_NONE: u16 = 65535;

/// Decompiled item drop rate tier denominators (`enemy_battle.bxon` `+0xCE` / `+0xCF`).
const DROP_RATE_LABELS: [&str; 8] = [
    "1/1 (100%)",
    "1/8 (12.5%)",
    "1/16 (6.25%)",
    "1/32 (3.13%)",
    "1/64 (1.56%)",
    "1/128 (0.78%)",
    "1/256 (0.39%)",
    "Never (0%)",
];

/// Monster family categories at `enemy_base.bxon` offset +10 (`monster_family`).
const FAMILIES: &[(Option<u8>, &str)] = &[
    (None, "All Families"),
    (Some(0), "Slime"),
    (Some(1), "Beast"),
    (Some(2), "Dragon"),
    (Some(3), "Demon"),
    (Some(4), "Material"),
    (Some(5), "Undead"),
    (Some(6), "Elemental"),
    (Some(7), "Nature"),
    (Some(8), "Bird"),
    (Some(9), "Machine / Bug"),
    (Some(10), "Humanoid"),
    (Some(11), "Boss / Special"),
];

fn family_name(code: u8) -> &'static str {
    match code {
        0 => "Slime",
        1 => "Beast",
        2 => "Dragon",
        3 => "Demon",
        4 => "Material",
        5 => "Undead",
        6 => "Elemental",
        7 => "Nature",
        8 => "Bird",
        9 => "Machine / Bug",
        10 => "Humanoid",
        11 | 255 => "Boss / Special",
        _ => "Other",
    }
}

/// Decoded elemental resistance slots in `enemy_battle.bxon` (offsets 1..=7).
const ELEMENT_SLOTS: &[(usize, &str, &str)] = &[
    (1, "Fire", "Frizz / Sizz / fire breath"),
    (2, "Ice", "Crack / ice breath"),
    (3, "Wind", "Woosh / wind skills"),
    (4, "Lightning", "Zap / lightning skills"),
    (5, "Earth", "Crag / earth skills"),
    (6, "Dark", "Zam / dark skills"),
    (7, "Light", "Bang / light skills"),
];

/// Decoded status ailment & debuff resistance slots in `enemy_battle.bxon` (offsets 8..=24).
const STATUS_SLOTS: &[(usize, &str)] = &[
    (8, "Instant Death"),
    (9, "Poison"),
    (10, "Sleep"),
    (11, "Confusion"),
    (12, "Paralysis"),
    (13, "Dazzle"),
    (14, "Fizzle"),
    (15, "Beguile"),
    (16, "Curse"),
    (17, "Drain"),
    (18, "Knockdown"),
    (19, "Sap (DEF\u{2193})"),
    (20, "Blunt (ATK\u{2193})"),
    (21, "Debuff"),
    (22, "Lose Turn"),
    (23, "Stun"),
    (24, "MP Drain"),
];

const OTHER_RESIST_SLOTS: &[usize] = &[0, 25, 26, 27, 28, 29, 30, 31];

#[derive(Clone, Copy, PartialEq, Eq)]
enum DocKind {
    Base,
    Battle,
    Action,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditTarget {
    Single(DocKind),
    Multi { base: bool, battle: bool, action: bool },
}

#[derive(Clone, Debug)]
pub struct MonsterEntry {
    pub row: usize,
    pub name: String,
    pub model: String,
    pub family: &'static str,
    pub level: i64,
}

#[derive(Clone)]
struct DropItem {
    row: u16,
    label: String,
    icon: String,
    cat: String,
    upg: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FieldBxonState {
    Present,
    Missing,
    NoPack,
}

const CATEGORY_ROW_BYTES: usize = 164;
const CATEGORY_SIZE_FIELDS: &[(usize, &str, &str)] = &[
    (0x38, "Size 1", "+0x38"),
    (0x44, "Size 2", "+0x44"),
    (0x58, "Size 3", "+0x58"),
    (0x5C, "Size 4", "+0x5C"),
    (0x60, "Size 5", "+0x60"),
    (0x68, "Size 6", "+0x68"),
    (0x6C, "Size 7", "+0x6C"),
    (0x70, "Size 8", "+0x70"),
    (0x74, "Footprint", "+0x74 (~0.4x model width on small monsters, 3.0 on dragons)"),
    (0x78, "Size 10", "+0x78"),
];

#[derive(Clone)]
struct FamilySizeEntry {
    row: usize,
    label: String,
    search_text: String,
    tooltip: String,
}

#[derive(Default)]
struct NewMonsterDialog {
    open: bool,
    template_row: usize,
    name: String,
    level: u16,
    scale: f32,
    hp: u16,
    exp: u32,
    gold: u16,
    error: Option<String>,
    /// true: a NEW row with its own id (tools/table_extend.py), false: take over an unused placeholder row
    as_new_row: bool,
}

#[derive(Default)]
struct DeleteMonsterDialog {
    open: bool,
    row: usize,
    name: String,
    error: Option<String>,
}

const AI_PHASE_COUNT: usize = 45;
const AI_PHASE_STRIDE: usize = 11;
const AI_COND_OFFSET: usize = 0x205;
const UNUSED_PHASE: [u8; AI_PHASE_STRIDE] = [0, 0, 0, 0, 0, 0, 0, 1, 1, 100, 0];

#[derive(Clone, Copy, PartialEq, Eq)]
enum PartFilter {
    None,
    CalasmosCannon,
    CalasmosClaw,
}

impl PartFilter {
    fn matches(self, node: &str) -> bool {
        match self {
            PartFilter::None => true,
            PartFilter::CalasmosCannon => {
                node.eq_ignore_ascii_case("m134_Arm_R_Normal_MS")
                    || node.eq_ignore_ascii_case("m134_Arm_R_Normal_MS_Outline")
            }
            PartFilter::CalasmosClaw => {
                node.eq_ignore_ascii_case("m134_Arm_L_normal_MS")
                    || node.eq_ignore_ascii_case("m134_Arm_L_normal_MS_Outline")
                    || node.to_ascii_lowercase().starts_with("m134_handparts_l_")
            }
        }
    }
}

struct PreviewSpec {
    target_code: String,
    part: PartFilter,
    dummy_error: Option<&'static str>,
    note: Option<&'static str>,
}

fn preview_spec(code: &str) -> PreviewSpec {
    if code.eq_ignore_ascii_case("m149a") {
        PreviewSpec {
            target_code: "m134b".into(),
            part: PartFilter::CalasmosCannon,
            dummy_error: None,
            note: Some("Retail m149a_h is an invisible 1-tri hitbox \u{b7} showing cannon from m134b_h"),
        }
    } else if code.eq_ignore_ascii_case("m150a") {
        PreviewSpec {
            target_code: "m134b".into(),
            part: PartFilter::CalasmosClaw,
            dummy_error: None,
            note: Some("Retail m150a_h is an invisible 1-tri hitbox \u{b7} showing claw from m134b_h"),
        }
    } else {
        PreviewSpec {
            target_code: code.to_string(),
            part: PartFilter::None,
            dummy_error: None,
            note: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum PreviewMode {
    #[default]
    Mode3D,
    Mode2D,
    Both,
}

fn filter_mesh_part(mesh: &mut Mesh, part: PartFilter) {
    if part == PartFilter::None {
        return;
    }
    mesh.groups.retain(|g| part.matches(&g.node));
    for g in &mut mesh.groups {
        g.hidden = false;
    }
    if mesh.groups.is_empty() {
        return;
    }
    let mut min = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut max = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut any = false;
    for g in &mesh.groups {
        let end = g.index_start.saturating_add(g.index_count).min(mesh.indices.len());
        if g.index_start >= end {
            continue;
        }
        for &idx in &mesh.indices[g.index_start..end] {
            let base = (idx as usize).saturating_mul(STRIDE);
            if base + 2 >= mesh.vertices.len() {
                continue;
            }
            let x = mesh.vertices[base];
            let y = mesh.vertices[base + 1];
            let z = mesh.vertices[base + 2];
            if x.is_finite() && y.is_finite() && z.is_finite() {
                min.x = min.x.min(x);
                min.y = min.y.min(y);
                min.z = min.z.min(z);
                max.x = max.x.max(x);
                max.y = max.y.max(y);
                max.z = max.z.max(z);
                any = true;
            }
        }
    }
    if any {
        mesh.bounds = Bounds { min, max };
    }
}

/// Live animated 3D preview state for the currently selected monster.
struct Preview3D {
    model_code: String,
    display_code: String,
    note: Option<String>,
    mesh: Option<Arc<Mesh>>,
    mesh_id: u64,
    loading: bool,
    error: Option<String>,
    rx: Option<Receiver<(String, Result<Mesh, String>)>>,
    camera: Camera,
    anim: AnimPlayer,
    show_grid: bool,
    wireframe: bool,
    user_moved_camera: bool,
    framed_key: (u64, Option<usize>),
    framed_aspect: f32,
}

impl Default for Preview3D {
    fn default() -> Self {
        Self {
            model_code: String::new(),
            display_code: String::new(),
            note: None,
            mesh: None,
            mesh_id: 1,
            loading: false,
            error: None,
            rx: None,
            camera: Camera::default(),
            anim: AnimPlayer::default(),
            show_grid: false,
            wireframe: false,
            user_moved_camera: false,
            framed_key: (0, None),
            framed_aspect: 0.0,
        }
    }
}

pub struct MonstersPanel {
    base: Option<TableDoc>,
    battle: Option<TableDoc>,
    battle_action: Option<TableDoc>,
    tried_load: bool,
    query: String,
    /// `None` = all families, `Some(code)` = filter by `monster_family`, `show_placeholders` overrides.
    family_filter: Option<u8>,
    show_placeholders: bool,
    only_custom: bool,
    only_modified: bool,
    retail_placeholders: std::collections::HashSet<usize>,
    rows: Vec<usize>,
    filter_dirty: bool,
    selected: usize,
    scroll_to_selected: bool,
    draft_for: Option<usize>,
    name_draft: String,
    had_ctrl_prefix: bool,
    drop_common_search: String,
    drop_rare_search: String,
    undo_log: Vec<EditTarget>,
    redo_log: Vec<EditTarget>,
    thumb_cache: HashMap<String, Option<egui::TextureHandle>>,
    sprite_2d_cache: HashMap<String, Option<egui::TextureHandle>>,
    anim_2d: super::anim2d::Anim2dPlayer,
    item_icon_cache: HashMap<String, Option<egui::TextureHandle>>,
    drop_items: Vec<DropItem>,
    drop_item_by_row: HashMap<u16, usize>,
    skill_names: Vec<String>,
    skill_infos: Vec<SkillInfo>,
    skill_pick_items: Vec<(i64, String, String)>,
    action_pools: Vec<Vec<u16>>,
    /// battlecmn/enemy_action_array.bxon as edited (skill ids of pool entries; same-size writes)
    pool_bytes: Vec<u8>,
    pool_original: Vec<u8>,
    ai_weights: Vec<[u32; 6]>,
    category_model_bases: Vec<String>,
    category_bytes: Vec<u8>,
    category_original: Vec<u8>,
    family_picker_entries: Option<Vec<FamilySizeEntry>>,
    family_size_filter: String,
    field_bxon_cache: HashMap<String, FieldBxonState>,
    field_anim_job: Option<Receiver<Result<(String, String), String>>>,
    ai_phase: usize,
    ai_phase_row: Option<usize>,
    preview_mode: PreviewMode,
    preview: Preview3D,
    new_dialog: NewMonsterDialog,
    delete_dialog: DeleteMonsterDialog,
    import_dialog: MonsterImportDialog,
    import_family_choices: Option<Vec<FamilyChoice>>,
    preview_overrides: HashMap<String, PathBuf>,
    save_job: Option<Receiver<Result<String, String>>>,
    status: String,
    status_bad: bool,
}

impl Default for MonstersPanel {
    fn default() -> Self {
        Self {
            base: None,
            battle: None,
            battle_action: None,
            tried_load: false,
            query: String::new(),
            family_filter: None,
            show_placeholders: false,
            only_custom: false,
            only_modified: false,
            retail_placeholders: std::collections::HashSet::new(),
            rows: Vec::new(),
            filter_dirty: true,
            selected: 3, // Slime
            scroll_to_selected: false,
            draft_for: None,
            name_draft: String::new(),
            had_ctrl_prefix: false,
            drop_common_search: String::new(),
            drop_rare_search: String::new(),
            undo_log: Vec::new(),
            redo_log: Vec::new(),
            thumb_cache: HashMap::new(),
            sprite_2d_cache: HashMap::new(),
            anim_2d: Default::default(),
            item_icon_cache: HashMap::new(),
            drop_items: Vec::new(),
            drop_item_by_row: HashMap::new(),
            skill_names: Vec::new(),
            skill_infos: Vec::new(),
            skill_pick_items: Vec::new(),
            action_pools: Vec::new(),
            pool_bytes: Vec::new(),
            pool_original: Vec::new(),
            ai_weights: Vec::new(),
            category_model_bases: Vec::new(),
            category_bytes: Vec::new(),
            category_original: Vec::new(),
            family_picker_entries: None,
            family_size_filter: String::new(),
            field_bxon_cache: HashMap::new(),
            field_anim_job: None,
            ai_phase: 0,
            ai_phase_row: None,
            preview_mode: PreviewMode::Mode3D,
            preview: Preview3D::default(),
            new_dialog: NewMonsterDialog::default(),
            delete_dialog: DeleteMonsterDialog::default(),
            import_dialog: MonsterImportDialog::default(),
            import_family_choices: None,
            preview_overrides: HashMap::new(),
            save_job: None,
            status: String::new(),
            status_bad: false,
        }
    }
}

impl MonstersPanel {
    /// readable skill name for other panels
    pub fn skill_label(&self, id: u16) -> String {
        self.skill_name(id)
    }

    pub fn selected_row(&self) -> usize {
        self.selected
    }

    /// skill of entry 0 of a monster's action pool (0 when unknown)
    pub fn first_pool_skill(&self, row: usize) -> u16 {
        self.action_pools.get(row).and_then(|p| p.first().copied()).unwrap_or(0)
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Start-up selection: a row number selects that monster, anything else becomes the search text.
    pub fn request(&mut self, query: &str) {
        match query.trim().parse::<usize>() {
            Ok(row) => self.selected = row,
            Err(_) => {
                self.query = query.to_string();
                self.filter_dirty = true;
            }
        }
    }

    pub fn modified_cells(&self) -> usize {
        count_dirty(&self.base) + count_dirty(&self.battle) + count_action_dirty(&self.battle_action) + self.pool_changes() + self.category_changes()
    }

    /// pool entries whose skill differs from the retail file
    fn pool_changes(&self) -> usize {
        self.pool_bytes.chunks(2).zip(self.pool_original.chunks(2)).filter(|(a, b)| a != b).count()
    }

    /// enemy_category size floats that differ from the retail file
    fn category_changes(&self) -> usize {
        let rows = category_row_count(&self.category_bytes).min(category_row_count(&self.category_original));
        let mut dirty = 0;
        for row in 0..rows {
            for &(off, _, _) in CATEGORY_SIZE_FIELDS {
                if category_float_bytes(&self.category_bytes, row, off) != category_float_bytes(&self.category_original, row, off) {
                    dirty += 1;
                }
            }
        }
        dirty
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_log.is_empty()
            || self.base.as_ref().is_some_and(|d| d.can_undo())
            || self.battle.as_ref().is_some_and(|d| d.can_undo())
            || self.battle_action.as_ref().is_some_and(|d| d.can_undo())
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_log.is_empty()
            || self.base.as_ref().is_some_and(|d| d.can_redo())
            || self.battle.as_ref().is_some_and(|d| d.can_redo())
            || self.battle_action.as_ref().is_some_and(|d| d.can_redo())
    }

    fn doc(&self, kind: DocKind) -> Option<&TableDoc> {
        match kind {
            DocKind::Base => self.base.as_ref(),
            DocKind::Battle => self.battle.as_ref(),
            DocKind::Action => self.battle_action.as_ref(),
        }
    }

    fn doc_mut(&mut self, kind: DocKind) -> Option<&mut TableDoc> {
        match kind {
            DocKind::Base => self.base.as_mut(),
            DocKind::Battle => self.battle.as_mut(),
            DocKind::Action => self.battle_action.as_mut(),
        }
    }

    fn any_row_dirty(&self, row: usize) -> bool {
        [DocKind::Base, DocKind::Battle, DocKind::Action]
            .into_iter()
            .any(|k| self.doc(k).is_some_and(|d| row < d.row_count() && row_is_dirty(d, row)))
    }

    pub fn ensure_loaded(&mut self, dirs: &crate::utils::Dirs) {
        if self.tried_load {
            return;
        }
        self.tried_load = true;
        self.base = TableDoc::open(dirs, BASE_REL);
        self.battle = TableDoc::open(dirs, BATTLE_REL);
        self.battle_action = TableDoc::open(dirs, BATTLE_ACTION_REL);
        self.retail_placeholders = dqxi_formats::table_extend::retail_monster_placeholders(&dirs.root).into_iter().collect();
        let (drop_items, drop_item_by_row) = load_drop_items(&dirs.root);
        self.drop_items = drop_items;
        self.drop_item_by_row = drop_item_by_row;
        self.skill_names = load_skill_names(&dirs.root);
        self.skill_infos = monster_ai::load_skill_infos(&dirs.root);
        self.skill_pick_items = {
            let count = self.skill_infos.len().max(self.skill_names.len());
            let mut named_items = Vec::with_capacity(count);
            let mut other_items = Vec::new();
            for idx in 0..count {
                let lbl = self.skill_name(idx as u16);
                let tip = self.skill_tip(idx as u16);
                let item = (idx as i64, format!("{lbl}  #{idx}"), tip);
                let is_named = idx == 0 || self.skill_infos.get(idx).is_some_and(|i| i.named && i.switch_to.is_none());
                if is_named {
                    named_items.push(item);
                } else {
                    other_items.push(item);
                }
            }
            named_items.extend(other_items);
            named_items
        };
        self.action_pools = load_action_pools(&dirs.root);
        self.pool_original = std::fs::read(crate::data::new_ids::table_path(&dirs.root, "battlecmn/enemy_action_array")).unwrap_or_default();
        self.pool_bytes = self.pool_original.clone();
        self.ai_weights = load_ai_weights(&dirs.root);
        self.category_model_bases = load_category_model_bases(&dirs.root);
        self.category_original = std::fs::read(crate::data::new_ids::table_path(&dirs.root, "gamecmn/enemy_category")).unwrap_or_default();
        self.category_bytes = self.category_original.clone();
        self.filter_dirty = true;
        if let Some(doc) = &self.base
            && self.selected >= doc.row_count() {
                self.selected = 0;
            }
    }

    pub fn monster_display_name(&self, row: usize) -> Option<String> {
        let base = self.base.as_ref().filter(|d| row < d.row_count())?;
        let f = field_by(base, "name")?;
        let name = clean_name(&base.text_value(row, &f));
        if name.trim().is_empty() { None } else { Some(name) }
    }

    pub fn monster_meta(&self, row: usize) -> (&'static str, i64) {
        let Some(base) = self.base.as_ref().filter(|d| row < d.row_count()) else {
            return ("", 0);
        };
        let fam = field_by(base, "monster_family").map(|f| int_val(base, row, &f) as u8).unwrap_or(255);
        let lvl = field_by(base, "level").map(|f| int_val(base, row, &f)).unwrap_or(0);
        (family_name(fam), lvl)
    }

    pub fn monster_model_code(&self, row: usize) -> String {
        let Some(base) = self.base.as_ref().filter(|d| row < d.row_count()) else {
            return String::new();
        };
        field_by(base, "model").map(|f| base.text_value(row, &f)).unwrap_or_default()
    }

    pub fn picker_entries(&self) -> Vec<MonsterEntry> {
        let Some(doc) = &self.base else { return Vec::new() };
        let Some(f_name) = field_by(doc, "name") else { return Vec::new() };
        let f_mod = field_by(doc, "model");
        let f_fam = field_by(doc, "monster_family");
        let f_lvl = field_by(doc, "level");
        let root_target = doc.string_target(0, &f_name);
        let mut out = Vec::new();
        for row in 0..doc.row_count() {
            if row > 0 && root_target.is_some() && doc.string_target(row, &f_name) == root_target {
                continue;
            }
            let name = clean_name(&doc.text_value(row, &f_name));
            if name.trim().is_empty() {
                continue;
            }
            let model = f_mod.as_ref().map(|f| doc.text_value(row, f)).unwrap_or_default();
            let fam = f_fam.as_ref().map(|f| int_val(doc, row, f) as u8).unwrap_or(255);
            let level = f_lvl.as_ref().map(|f| int_val(doc, row, f)).unwrap_or(0);
            out.push(MonsterEntry { row, name, model, family: family_name(fam), level });
        }
        out
    }

    pub fn monster_thumb(&mut self, ctx: &egui::Context, root: &Path, row: usize) -> Option<egui::TextureHandle> {
        let mut model = self.monster_model_code(row);
        if model.is_empty() {
            model = super::editor::monster_list().get(row).map(|e| e.model.clone()).unwrap_or_default();
        }
        self.thumb_tex(ctx, root, &model)
    }

    pub fn quick_hover_text(&self, row: usize) -> String {
        let name = self.monster_display_name(row).unwrap_or_else(|| super::editor::monster_name(row as u32));
        let (fam, lvl) = self
            .base
            .as_ref()
            .filter(|b| row < b.row_count())
            .map(|b| {
                let f = field_by(b, "monster_family").map(|x| int_val(b, row, &x) as u8).unwrap_or(255);
                let l = field_by(b, "level").map(|x| int_val(b, row, &x)).unwrap_or(0);
                (family_name(f), l)
            })
            .unwrap_or(("Other", 0));
        let mut lines = vec![format!("{name}  #{row}  ({fam} \u{b7} Lv.{lvl})")];
        if let Some(battle) = self.battle.as_ref().filter(|b| row < b.row_count()) {
            let bval = |k| field_by(battle, k).map(|f| int_val(battle, row, &f)).unwrap_or(0);
            lines.push(format!(
                "HP {} \u{b7} MP {} \u{b7} ATK {} \u{b7} DEF {} \u{b7} AGI {}",
                bval("hp"), bval("mp"), bval("attack"), bval("defence"), bval("agility")
            ));
            lines.push(format!("EXP {} \u{b7} Gold {}", bval("exp"), bval("gold")));
        }
        lines.push("Click for monster info".to_string());
        lines.join("\n")
    }

    /// Shows a read-only Monster Info modal window for `row`. Returns `true` if "Edit in Monsters ↗" was clicked.
    pub fn show_info_modal(&mut self, ctx: &egui::Context, root: &Path, row: usize, open: &mut bool) -> bool {
        let info = self.snapshot_info(row);
        let tex = self.monster_thumb(ctx, root, row);
        let drop_texs = [
            info.drops[0].as_ref().and_then(|d| self.item_icon_tex(ctx, root, &d.icon)),
            info.drops[1].as_ref().and_then(|d| self.item_icon_tex(ctx, root, &d.icon)),
        ];
        let mut jump_to_editor = false;
        let screen = ctx.content_rect();
        let default_w = 470.0_f32.min((screen.width() - 32.0).max(320.0));
        crate::ui::window::AppWindow::modal("enc_monster_info_modal", info.name.clone())
            .width(default_w)
            .dismiss_outside(true)
            .show(ctx, open, |ui| {
                ui.horizontal(|ui| {
                    draw_thumb(ui, tex.as_ref(), 72.0);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.label(theme::heading(&info.name));
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new(info.family).color(theme::ACCENT).size(12.0));
                            ui.label(theme::faint_label("\u{b7}"));
                            ui.label(theme::dim_label(format!("Lv.{}", info.level)));
                            ui.label(theme::faint_label("\u{b7}"));
                            ui.label(theme::mono(format!("Enemy #{row}")));
                            if !info.model.is_empty() {
                                ui.label(theme::faint_label(format!("\u{b7}  {}", info.model)));
                            }
                            if info.is_placeholder {
                                ui.label(egui::RichText::new("PLACEHOLDER").color(theme::WARN).size(11.0).strong());
                            }
                        });
                        if crate::ui::icons::icon_text_button(
                            ui,
                            crate::ui::icons::Icon::External,
                            "Edit in Monsters",
                            true,
                            Some(theme::ACCENT),
                            true,
                            false,
                        )
                        .on_hover_text("Open this monster in the Monsters editor")
                        .clicked()
                        {
                            jump_to_editor = true;
                        }
                    });
                });
                ui.add_space(4.0);

                egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    if let Some((hp, mp, atk, def, agi, exp, gold)) = info.stats {
                        info_section(ui, "Stats & Rewards", |ui| {
                            egui::Grid::new("enc_info_stats").num_columns(4).spacing([16.0, 4.0]).show(ui, |ui| {
                                info_kv(ui, "HP", &hp.to_string());
                                info_kv(ui, "MP", &mp.to_string());
                                ui.end_row();
                                info_kv(ui, "ATK", &atk.to_string());
                                info_kv(ui, "DEF", &def.to_string());
                                ui.end_row();
                                info_kv(ui, "AGI", &agi.to_string());
                                info_kv(ui, "EXP", &exp.to_string());
                                ui.end_row();
                                info_kv(ui, "Gold", &gold.to_string());
                                if let Some((tid, ref tname, pct)) = info.rarefied {
                                    info_kv(ui, "Rarefied", &format!("{tname} #{tid} ({pct:.2}%)"));
                                } else {
                                    ui.label("");
                                    ui.label("");
                                }
                                ui.end_row();
                            });
                        });
                    }

                    if info.has_battle {
                        info_section(ui, "Item Drops", |ui| {
                            for (idx, kind_lbl) in [(0usize, "Common"), (1usize, "Rare")] {
                                ui.horizontal(|ui| {
                                    ui.label(theme::faint_label(format!("{kind_lbl}:")));
                                    if let Some(d) = &info.drops[idx] {
                                        draw_thumb(ui, drop_texs[idx].as_ref(), 20.0);
                                        ui.label(format!("{} #{}", d.label, d.row));
                                        ui.label(theme::faint_label(format!("\u{b7}  {}", d.rate)));
                                    } else {
                                        ui.label(theme::faint_label("None"));
                                    }
                                });
                            }
                        });

                        info_section(ui, "Elemental & Status Resistances", |ui| {
                            ui.label(theme::faint_label("ELEMENTS"));
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                                for &(lbl, tip, pct) in &info.elements {
                                    info_resist_pill(ui, lbl, pct, tip);
                                }
                            });
                            ui.add_space(4.0);
                            ui.label(theme::faint_label("STATUS AILMENTS"));
                            let non_normal: Vec<_> = info.statuses.iter().copied().filter(|&(_, _, pct)| pct != 100).collect();
                            if non_normal.is_empty() {
                                ui.label(theme::faint_label("All 100% (normal)"));
                            } else {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                                    for (lbl, slot, pct) in non_normal {
                                        info_resist_pill(ui, lbl, pct, &format!("{lbl} (slot #{slot:02})"));
                                    }
                                });
                            }
                            egui::CollapsingHeader::new(theme::faint_label(format!("All status resistances ({})", info.statuses.len())))
                                .id_salt("enc_info_all_statuses")
                                .default_open(false)
                                .show(ui, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                                        for &(lbl, slot, pct) in &info.statuses {
                                            info_resist_pill(ui, lbl, pct, &format!("{lbl} (slot #{slot:02})"));
                                        }
                                    });
                                });
                        });
                    }

                    if !info.skills.is_empty() {
                        info_section(ui, "Skills", |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(5.0, 4.0);
                                for (_, sname, stip) in &info.skills {
                                    egui::Frame::new()
                                        .fill(theme::BG_PANEL)
                                        .stroke(egui::Stroke::new(1.0, theme::BORDER))
                                        .corner_radius(4.0)
                                        .inner_margin(egui::Margin::symmetric(6, 2))
                                        .show(ui, |ui| {
                                            ui.label(egui::RichText::new(sname).size(11.5)).on_hover_text(stip);
                                        });
                                }
                            });
                        });
                    }
                });
            });

        jump_to_editor
    }

    fn snapshot_info(&self, row: usize) -> MonsterInfoSnapshot {
        let name = self.monster_display_name(row).unwrap_or_else(|| super::editor::monster_name(row as u32));
        let mut model = self.monster_model_code(row);
        if model.is_empty() {
            model = super::editor::monster_list().get(row).map(|e| e.model.clone()).unwrap_or_default();
        }
        let (family, level, rarefied) = if let Some(base) = self.base.as_ref().filter(|b| row < b.row_count()) {
            let fam = field_by(base, "monster_family").map(|f| int_val(base, row, &f) as u8).unwrap_or(255);
            let lvl = field_by(base, "level").map(|f| int_val(base, row, &f)).unwrap_or(0);
            let pct = field_by(base, "scale").map(|f| float_val(base, row, &f)).unwrap_or(0.4);
            let target = base
                .row_bytes(row)
                .filter(|bytes| bytes.len() >= 0x18)
                .map(|bytes| u16::from_le_bytes([bytes[0x16], bytes[0x17]]))
                .filter(|&tid| tid != ITEM_NONE)
                .map(|tid| {
                    let tname = self.monster_display_name(tid as usize).unwrap_or_else(|| super::editor::monster_name(tid as u32));
                    (tid, tname, pct)
                });
            (family_name(fam), lvl, target)
        } else {
            ("Other", 0, None)
        };
        let is_placeholder = self.is_placeholder(row);

        let mut stats = None;
        let mut drops: [Option<InfoDrop>; 2] = [None, None];
        let mut elements = Vec::new();
        let mut statuses = Vec::new();
        let has_battle = self.battle.as_ref().is_some_and(|b| row < b.row_count());
        if let Some(battle) = self.battle.as_ref().filter(|_| has_battle) {
            let bval = |k| field_by(battle, k).map(|f| int_val(battle, row, &f)).unwrap_or(0);
            stats = Some((bval("hp"), bval("mp"), bval("attack"), bval("defence"), bval("agility"), bval("exp"), bval("gold")));
            for (slot_idx, (ikey, rkey)) in [("drop_common", "drop_common_rate"), ("drop_rare", "drop_rare_rate")].into_iter().enumerate() {
                let item_id = field_by(battle, ikey).map(|f| int_val(battle, row, &f).clamp(0, 65535) as u16).unwrap_or(ITEM_NONE);
                if item_id != ITEM_NONE {
                    let rate_idx = field_by(battle, rkey).map(|f| int_val(battle, row, &f).clamp(0, 7) as usize).unwrap_or(7);
                    let (label, icon) = match self.drop_item(item_id) {
                        Some(it) => (it.label.clone(), it.icon.clone()),
                        None => (format!("Item #{item_id}"), String::new()),
                    };
                    drops[slot_idx] = Some(InfoDrop {
                        row: item_id,
                        label,
                        icon,
                        rate: DROP_RATE_LABELS[rate_idx],
                    });
                }
            }
            let res_fields: Vec<Field> = battle.fields().iter().filter(|f| f.name.starts_with("resist_")).cloned().collect();
            for &(slot, lbl, tip) in ELEMENT_SLOTS {
                if let Some(f) = res_fields.get(slot) {
                    elements.push((lbl, tip, int_val(battle, row, f)));
                }
            }
            for &(slot, lbl) in STATUS_SLOTS {
                if let Some(f) = res_fields.get(slot) {
                    statuses.push((lbl, slot, int_val(battle, row, f)));
                }
            }
        }

        let mut skills = Vec::new();
        if let Some(pool) = self.action_pools.get(row) {
            let mut seen = Vec::new();
            for &sp in pool {
                if !seen.contains(&sp) {
                    seen.push(sp);
                    skills.push((sp, self.skill_name(sp), self.skill_tip(sp)));
                }
            }
        }

        MonsterInfoSnapshot { name, model, family, level, is_placeholder, rarefied, has_battle, stats, drops, elements, statuses, skills }
    }

    fn model_3d_code(&self, row: usize) -> String {
        let Some(base) = &self.base else {
            return String::new();
        };
        let cat_id = field_by(base, "family_id").map(|f| int_val(base, row, &f) as usize);
        let variant = field_by(base, "variant").map(|f| (int_val(base, row, &f) & 0xFF) as u8).unwrap_or(0);
        if let Some(base_name) = cat_id.and_then(|id| self.category_model_bases.get(id)).filter(|s| !s.is_empty())
            && variant < 26 {
                return format!("{base_name}{}", (b'a' + variant) as char);
            }
        field_by(base, "model").map(|f| base.text_value(row, &f)).unwrap_or_default()
    }

    fn resolve_2d_sprite_path(root: &Path, code: &str) -> Option<PathBuf> {
        if code.is_empty() {
            return None;
        }
        let p1 = root.join("game_assets/textures/2d_battle_enemies").join(format!("{code}.png"));
        if p1.is_file() {
            return Some(p1);
        }
        let p2 = root.join("game_assets/textures/2d_battle_enemy_anims").join(format!("{code}.png"));
        if p2.is_file() {
            return Some(p2);
        }
        None
    }

    fn thumb_tex(&mut self, ctx: &egui::Context, root: &Path, model_code: &str) -> Option<egui::TextureHandle> {
        if model_code.is_empty() {
            return None;
        }
        let path = Self::resolve_2d_sprite_path(root, model_code)
            .unwrap_or_else(|| root.join("game_assets/textures/2d_battle_enemies").join(format!("{model_code}.png")));
        cached_tex(&mut self.thumb_cache, ctx, &path, model_code, "mob_thumb", Some(96))
    }

    fn sprite_2d_tex(&mut self, ctx: &egui::Context, root: &Path, sprite_code: &str, fallback_3d: &str) -> Option<(egui::TextureHandle, String)> {
        let (code, path) = if let Some(p) = Self::resolve_2d_sprite_path(root, sprite_code) {
            (sprite_code.to_string(), p)
        } else if !fallback_3d.is_empty() {
            if let Some(p) = Self::resolve_2d_sprite_path(root, fallback_3d) {
                (fallback_3d.to_string(), p)
            } else {
                return None;
            }
        } else {
            return None;
        };
        cached_tex(&mut self.sprite_2d_cache, ctx, &path, &code, "mob_2d_full", None).map(|t| (t, code))
    }

    fn item_icon_tex(&mut self, ctx: &egui::Context, root: &Path, icon_stem: &str) -> Option<egui::TextureHandle> {
        if icon_stem.is_empty() {
            return None;
        }
        let path = root.join("game_assets/textures/ui/item").join(format!("{icon_stem}.png"));
        cached_tex(&mut self.item_icon_cache, ctx, &path, icon_stem, "mob_drop_icon", None)
    }

    fn drop_item(&self, item_row: u16) -> Option<&DropItem> {
        self.drop_item_by_row.get(&item_row).and_then(|&idx| self.drop_items.get(idx))
    }

    fn skill_name(&self, sp_idx: u16) -> String {
        if let Some(info) = self.skill_infos.get(sp_idx as usize) {
            return info.label.clone();
        }
        self.skill_names
            .get(sp_idx as usize)
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| if sp_idx == 0 { "Attack".into() } else { format!("Skill #{sp_idx}") })
    }

    fn skill_tip(&self, sp_idx: u16) -> String {
        self.skill_infos.get(sp_idx as usize).map(|i| i.tooltip(sp_idx)).unwrap_or_else(|| format!("Enemy skill #{sp_idx}"))
    }

    fn ai_pattern_label(&self, table_idx: u8) -> String {
        match table_idx {
            0 => "Random",
            1 => "Random, earlier slots more often",
            2 => "Mostly slot 1",
            3 => "Mostly slots 1-3",
            4 => "Random, slot 1 a bit more often",
            5 => "Mostly slot 6, then slots 1-2",
            6 => "Only slots 1-3",
            7 => "In order, slot 1 to 6",
            8 => "In pairs: 1-2, then 3-4, then 5-6",
            9 => "Slot 1 every other time",
            _ => "Always slot 1",
        }
        .to_string()
    }

    fn ai_slot_pct(&self, table_idx: u8, slot: usize) -> u32 {
        let Some(weights) = self.ai_weights.get(table_idx as usize) else {
            return 0;
        };
        let sum: u32 = weights.iter().sum();
        if sum == 0 {
            return 0;
        }
        let w = weights.get(slot).copied().unwrap_or(0);
        ((w as f64 * 100.0) / sum as f64).round() as u32
    }

    /// Unused placeholder slots in `enemy_base.json`: rows `r > 0` whose name
    /// string still points directly to row 0's `King slime` string offset.
    fn placeholder_rows(&self) -> Vec<usize> {
        let Some(doc) = &self.base else { return Vec::new() };
        let Some(f_name) = field_by(doc, "name") else { return Vec::new() };
        let Some(root_target) = doc.string_target(0, &f_name) else { return Vec::new() };
        (1..doc.row_count())
            .filter(|&r| doc.string_target(r, &f_name) == Some(root_target))
            .collect()
    }

    fn is_placeholder(&self, row: usize) -> bool {
        if row == 0 {
            return false;
        }
        let Some(doc) = &self.base else { return false };
        let Some(f_name) = field_by(doc, "name") else { return false };
        let Some(root_target) = doc.string_target(0, &f_name) else { return false };
        doc.string_target(row, &f_name) == Some(root_target)
    }

    /// True if `row` is a user-created custom monster (either appended past the 1,043 retail rows
    /// or placed into one of the game's retail placeholder slots) and not currently cleared/empty.
    fn is_custom_monster(&self, row: usize) -> bool {
        if self.is_placeholder(row) {
            return false;
        }
        row >= dqxi_formats::table_extend::RETAIL_MONSTER_COUNT || self.retail_placeholders.contains(&row)
    }

    fn custom_monster_count(&self) -> usize {
        let Some(doc) = &self.base else { return 0 };
        (0..doc.row_count()).filter(|&r| self.is_custom_monster(r)).count()
    }

    fn open_delete_dialog(&mut self, row: usize) {
        let name = self
            .monster_display_name(row)
            .unwrap_or_else(|| format!("Monster #{row}"));
        self.delete_dialog = DeleteMonsterDialog {
            open: true,
            row,
            name,
            error: None,
        };
    }

    fn sync_draft(&mut self) {
        if self.draft_for == Some(self.selected) {
            return;
        }
        let Some(doc) = &self.base else { return };
        self.draft_for = Some(self.selected);
        let raw = field_by(doc, "name")
            .map(|f| doc.text_value(self.selected, &f))
            .unwrap_or_default();
        self.had_ctrl_prefix = raw.starts_with('\u{e008}');
        self.name_draft = raw.trim_start_matches('\u{e008}').replace('\n', " ");
    }

    fn rebuild_rows(&mut self) {
        self.filter_dirty = false;
        self.rows.clear();
        let Some(doc) = &self.base else { return };
        let q = self.query.trim().to_lowercase();
        let f_name = field_by(doc, "name");
        let f_mod = field_by(doc, "model");
        let f_fam = field_by(doc, "monster_family");
        let root_target = f_name.as_ref().and_then(|f| doc.string_target(0, f));

        for row in 0..doc.row_count() {
            let is_ph = row > 0 && root_target.is_some() && f_name.as_ref().and_then(|f| doc.string_target(row, f)) == root_target;
            let dirty = self.any_row_dirty(row);
            if self.only_modified && !dirty {
                continue;
            }
            if self.only_custom {
                let is_custom = !is_ph && (row >= dqxi_formats::table_extend::RETAIL_MONSTER_COUNT || self.retail_placeholders.contains(&row));
                if !is_custom {
                    continue;
                }
            } else if self.show_placeholders {
                if !is_ph {
                    continue;
                }
            } else if is_ph && !self.only_modified {
                continue;
            }
            if let Some(want_fam) = self.family_filter {
                let fam = f_fam.as_ref().map(|f| int_val(doc, row, f) as u8).unwrap_or(255);
                let matches = if want_fam == 11 { fam == 11 || fam == 255 } else { fam == want_fam };
                if !matches {
                    continue;
                }
            }
            if !q.is_empty() {
                let name = clean_name(&f_name.as_ref().map(|f| doc.text_value(row, f)).unwrap_or_default());
                let model = f_mod.as_ref().map(|f| doc.text_value(row, f)).unwrap_or_default();
                let hit = name.to_lowercase().contains(&q)
                    || model.to_lowercase().contains(&q)
                    || row.to_string() == q;
                if !hit {
                    continue;
                }
            }
            self.rows.push(row);
        }
    }

    fn record(&mut self, target: EditTarget) {
        self.undo_log.push(target);
        self.redo_log.clear();
    }

    fn apply_history(&mut self, target: EditTarget, redo: bool) {
        let step = |doc: &mut TableDoc| if redo { doc.redo() } else { doc.undo() };
        let flags = match target {
            EditTarget::Single(DocKind::Base) => [true, false, false],
            EditTarget::Single(DocKind::Battle) => [false, true, false],
            EditTarget::Single(DocKind::Action) => [false, false, true],
            EditTarget::Multi { base, battle, action } => [base, battle, action],
        };
        for (kind, active) in [(DocKind::Base, flags[0]), (DocKind::Battle, flags[1]), (DocKind::Action, flags[2])] {
            if active
                && let Some(d) = self.doc_mut(kind) {
                    step(d);
                }
        }
    }

    fn undo(&mut self) {
        if let Some(target) = self.undo_log.pop() {
            self.apply_history(target, false);
            self.redo_log.push(target);
        } else {
            for kind in [DocKind::Base, DocKind::Battle, DocKind::Action] {
                if let Some(d) = self.doc_mut(kind).filter(|d| d.can_undo()) {
                    d.undo();
                    break;
                }
            }
        }
        self.draft_for = None;
        self.filter_dirty = true;
    }

    fn redo(&mut self) {
        if let Some(target) = self.redo_log.pop() {
            self.apply_history(target, true);
            self.undo_log.push(target);
        } else {
            for kind in [DocKind::Base, DocKind::Battle, DocKind::Action] {
                if let Some(d) = self.doc_mut(kind).filter(|d| d.can_redo()) {
                    d.redo();
                    break;
                }
            }
        }
        self.draft_for = None;
        self.filter_dirty = true;
    }

    fn open_new_dialog(&mut self, template_row: usize) {
        let Some(doc) = &self.base else { return };
        let name = clean_name(&field_by(doc, "name").map(|f| doc.text_value(template_row, &f)).unwrap_or_default());
        let level = field_by(doc, "level").map(|f| int_val(doc, template_row, &f).clamp(0, 99) as u16).unwrap_or(1);
        let scale = field_by(doc, "scale").map(|f| float_val(doc, template_row, &f)).unwrap_or(0.4);
        let battle_val = |key: &str, default: i64| -> i64 {
            self.battle
                .as_ref()
                .filter(|b| template_row < b.row_count())
                .and_then(|b| field_by(b, key).map(|f| int_val(b, template_row, &f)))
                .unwrap_or(default)
        };
        let hp = battle_val("hp", 50).clamp(1, 65535) as u16;
        let exp = battle_val("exp", 10).clamp(0, 9_999_999) as u32;
        let gold = battle_val("gold", 10).clamp(0, 65535) as u16;
        self.new_dialog = NewMonsterDialog {
            open: true,
            template_row,
            name: if name.is_empty() { "New Monster".into() } else { format!("{name} EX") },
            level,
            scale,
            hp,
            exp,
            gold,
            error: None,
            as_new_row: true,
        };
    }

    fn poll_save(&mut self) {
        let done = self.save_job.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(result) = done {
            self.save_job = None;
            match result {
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
        let anim_done = self.field_anim_job.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(result) = anim_done {
            self.field_anim_job = None;
            match result {
                Ok((family, msg)) => {
                    self.field_bxon_cache.remove(&family);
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

    fn field_bxon_state(&mut self, root: &Path, family: &str) -> FieldBxonState {
        if let Some(&state) = self.field_bxon_cache.get(family) {
            return state;
        }
        let state = family_field_bxon_state(root, family);
        self.field_bxon_cache.insert(family.to_string(), state);
        state
    }

    fn start_add_field_anim_map(&mut self, root: &Path, family: &str) {
        if self.field_anim_job.is_some() || family.is_empty() {
            return;
        }
        let (tx, rx) = channel();
        self.field_anim_job = Some(rx);
        self.status = format!("Adding field animation map for {family}\u{2026}");
        self.status_bad = false;
        let root = root.to_path_buf();
        let fam = family.to_string();
        std::thread::spawn(move || {
            // tools/field_anim_map.py add, in-process (dqxi_formats::field_anim)
            let o = dqxi_formats::tools::run(&root, "tools.field_anim_map", &["add".into(), fam.clone()], None);
            match o.code {
                0 => {
                    let donor = serde_json::from_str::<serde_json::Value>(&o.stdout)
                        .ok()
                        .and_then(|v| v["donor"].as_str().map(str::to_string))
                        .unwrap_or_else(|| "donor".into());
                    let _ = tx.send(Ok((
                        fam.clone(),
                        format!("Added field animation map (from {donor}) to mod/romfs/3d/motion/{fam}_fld.pack"),
                    )));
                }
                _ => {
                    let err = o.stderr.trim().to_string();
                    let _ = tx.send(Err(if err.is_empty() {
                        format!("Failed adding field.bxon for {fam}")
                    } else {
                        err
                    }));
                }
            }
        });
    }

    fn ensure_family_picker_entries(&mut self, root: &Path) {
        if self.family_picker_entries.is_some() {
            return;
        }
        let cnt = category_row_count(&self.category_bytes);
        let mut rep_names: HashMap<usize, String> = HashMap::new();
        if let Some(doc) = &self.base
            && let (Some(f_name), Some(f_fam)) = (field_by(doc, "name"), field_by(doc, "family_id")) {
                let root_target = doc.string_target(0, &f_name);
                for r in 0..doc.row_count() {
                    if r > 0 && root_target.is_some() && doc.string_target(r, &f_name) == root_target {
                        continue;
                    }
                    let name = clean_name(&doc.text_value(r, &f_name));
                    if name.trim().is_empty() {
                        continue;
                    }
                    let fid = int_val(doc, r, &f_fam);
                    if fid >= 0 {
                        rep_names.entry(fid as usize).or_insert(name);
                    }
                }
            }
        let mut entries = Vec::new();
        for row in 0..cnt {
            let family = self.category_model_bases.get(row).cloned().unwrap_or_default();
            if family.is_empty() {
                continue;
            }
            let disp = rep_names.get(&row).cloned().unwrap_or_else(|| family.clone());
            let dims = gltf_model_size(root, &family);
            let label = match dims {
                Some((w, h)) => format!("{disp} ({w:.1} \u{00d7} {h:.1})"),
                None => disp.clone(),
            };
            let footprint = category_float(&self.category_bytes, row, 0x74).unwrap_or(0.0);
            let tooltip = format!("{label}\nModel family: {family} (row #{row}), footprint +0x74 = {footprint:.2}");
            let search_text = format!("{disp} {family} #{row}").to_lowercase();
            entries.push(FamilySizeEntry {
                row,
                label,
                search_text,
                tooltip,
            });
        }
        entries.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()).then(a.row.cmp(&b.row)));
        self.family_picker_entries = Some(entries);
    }

    fn ensure_import_family_choices(&mut self) {
        if self.import_family_choices.is_some() {
            return;
        }
        let mut users: HashMap<usize, Vec<String>> = HashMap::new();
        let mut users_by_model: HashMap<String, Vec<(usize, String)>> = HashMap::new();
        if let Some(doc) = &self.base
            && let (Some(f_name), Some(f_fam)) = (field_by(doc, "name"), field_by(doc, "family_id")) {
                let root_target = doc.string_target(0, &f_name);
                for r in 0..doc.row_count() {
                    if r > 0 && root_target.is_some() && doc.string_target(r, &f_name) == root_target {
                        continue;
                    }
                    let name = clean_name(&doc.text_value(r, &f_name));
                    if name.trim().is_empty() {
                        continue;
                    }
                    let fid = int_val(doc, r, &f_fam);
                    if fid >= 0 {
                        let fidx = fid as usize;
                        users.entry(fidx).or_default().push(name.clone());
                        if let Some(mbase) = self.category_model_bases.get(fidx)
                            && !mbase.is_empty()
                        {
                            users_by_model.entry(mbase.clone()).or_default().push((fidx, name));
                        }
                    }
                }
            }
        let mut choices = Vec::new();
        for (row, family) in self.category_model_bases.iter().enumerate() {
            if !family.starts_with('m') {
                continue;
            }
            let list = users.get(&row);
            let free = list.is_none_or(|v| v.is_empty());
            let mut shared_model_users: Vec<String> = users_by_model
                .get(family)
                .map(|v| {
                    let mut names: Vec<String> = v
                        .iter()
                        .filter(|(fidx, _)| *fidx != row)
                        .map(|(_, n)| n.clone())
                        .collect();
                    names.sort();
                    names.dedup();
                    names
                })
                .unwrap_or_default();
            let rep = list.and_then(|v| v.first()).cloned().unwrap_or_default();
            let label = if free && shared_model_users.is_empty() {
                format!("Free family \u{00b7} {family} (truly unused)")
            } else if free {
                let preview: String = shared_model_users.iter().take(2).cloned().collect::<Vec<_>>().join(", ");
                let more = if shared_model_users.len() > 2 { format!(" +{}", shared_model_users.len() - 2) } else { String::new() };
                format!("Unused row \u{00b7} {family} (files shared: {preview}{more})")
            } else {
                shared_model_users.clear();
                format!("{rep} ({family}, {} monster{})", list.map(|v| v.len()).unwrap_or(0), if list.is_some_and(|v| v.len() == 1) { "" } else { "s" })
            };
            let search_text = format!(
                "{rep} {family} #{row} {} {}",
                if free { "free unused" } else { "shared" },
                shared_model_users.join(" ")
            )
            .to_lowercase();
            choices.push(FamilyChoice {
                row,
                family: family.clone(),
                label,
                search_text,
                free,
                shared_model_users,
            });
        }
        // Sort truly free families first, then unused rows sharing model files, then used rows.
        choices.sort_by(|a, b| {
            let tier = |c: &FamilyChoice| match (c.free, c.shared_model_users.is_empty()) {
                (true, true) => 0u8,
                (true, false) => 1u8,
                (false, _) => 2u8,
            };
            tier(a).cmp(&tier(b)).then(a.row.cmp(&b.row))
        });
        self.import_family_choices = Some(choices);
    }

    fn open_import_dialog(&mut self, root: &Path) {
        self.ensure_import_family_choices();
        let row = self.selected;
        let cur_fam = self
            .base
            .as_ref()
            .and_then(|b| field_by(b, "family_id").map(|f| int_val(b, row, &f).max(0) as usize))
            .unwrap_or(205);
        let cur_var = self
            .base
            .as_ref()
            .and_then(|b| field_by(b, "variant").map(|f| (int_val(b, row, &f) & 0x7) as u8))
            .unwrap_or(0);
        let cur_is_free = self
            .import_family_choices
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .any(|c| c.row == cur_fam && c.free);
        let pick_row = if cur_is_free {
            cur_fam
        } else {
            self.import_family_choices
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .find(|c| c.free)
                .map(|c| c.row)
                .unwrap_or(cur_fam)
        };
        let pick_var = if pick_row == cur_fam { cur_var } else { 0 };
        let fam_code = self.category_model_bases.get(pick_row).cloned().unwrap_or_default();
        self.import_dialog.open_for(root, pick_row, pick_var, &fam_code);
    }

    fn apply_import_result(&mut self, apply: monster_import::ImportApply) {
        let row = self.selected;
        let mut base_changed = false;
        let mut battle_changed = false;

        if let Some(base) = self.base.as_mut()
            && row < base.row_count() {
                if let Some(ff) = field_by(base, "family_id")
                    && int_val(base, row, &ff) != apply.family_row as i64
                        && base.set(row, &ff, &Value::Int(apply.family_row as i64)).is_ok() {
                            base_changed = true;
                        }
                if let Some(fv) = field_by(base, "variant")
                    && int_val(base, row, &fv) != apply.variant as i64
                        && base.set(row, &fv, &Value::Int(apply.variant as i64)).is_ok() {
                            base_changed = true;
                        }
            }
        if let Some(battle) = self.battle.as_mut()
            && row < battle.row_count() {
                let pairs = [
                    ("head_bone", apply.attach_bones.head_bone.as_str()),
                    ("root_bone", apply.attach_bones.root_bone.as_str()),
                    ("body_bone", apply.attach_bones.body_bone.as_str()),
                    ("focus_bone", apply.attach_bones.focus_bone.as_str()),
                    ("hit_bone", apply.attach_bones.hit_bone.as_str()),
                ];
                for (key, val) in pairs {
                    if !val.is_empty()
                        && let Some(f) = field_by(battle, key)
                            && battle.set(row, &f, &Value::Text(val.to_string())).is_ok() {
                                battle_changed = true;
                            }
                }
            }
        if base_changed || battle_changed {
            self.record(EditTarget::Multi {
                base: base_changed,
                battle: battle_changed,
                action: false,
            });
            self.filter_dirty = true;
        }
        if let Some(stem) = self.category_model_bases.get(apply.family_row) {
            self.field_bxon_cache.remove(stem);
        }
        self.preview_overrides.insert(apply.family_code.clone(), apply.preview_obj);
        self.preview.model_code.clear();
        let warn_suffix = if apply.warnings.is_empty() {
            String::new()
        } else {
            format!(" ({})", apply.warnings.join("; "))
        };
        self.status = format!(
            "Imported {} ({} pack(s) staged to mod/romfs); click Save to mod for table changes{warn_suffix}",
            apply.family_code,
            apply.staged.len()
        );
        self.status_bad = false;
    }

    fn start_save(&mut self, root: &Path) {
        let mut jobs: Vec<(String, std::path::PathBuf)> = Vec::new();
        for (rel, doc_opt) in [
            (BASE_REL, &self.base),
            (BATTLE_REL, &self.battle),
            (BATTLE_ACTION_REL, &self.battle_action),
        ] {
            let Some(doc) = doc_opt else { continue };
            if !doc.has_changes() {
                continue;
            }
            if let Some(error) = doc.validation_error() {
                self.status = format!("Cannot save {rel}: {error}");
                self.status_bad = true;
                return;
            }
            let out = root.join("build").join("table_edits").join(rel).with_extension("bxon");
            if let Some(parent) = out.parent()
                && std::fs::create_dir_all(parent).is_err() {
                    self.status = format!("Cannot create {}", parent.display());
                    self.status_bad = true;
                    return;
                }
            if let Err(err) = std::fs::write(&out, &doc.bytes) {
                self.status = format!("Cannot write {}: {err}", out.display());
                self.status_bad = true;
                return;
            }
            jobs.push((rel.to_string(), out));
        }
        if self.pool_changes() > 0 {
            let out = root.join("build").join("table_edits").join("battlecmn").join("enemy_action_array.bxon");
            let _ = std::fs::create_dir_all(out.parent().unwrap_or(root));
            if let Err(err) = std::fs::write(&out, &self.pool_bytes) {
                self.status = format!("Cannot write {}: {err}", out.display());
                self.status_bad = true;
                return;
            }
            jobs.push(("battlecmn/enemy_action_array.json".to_string(), out));
        }
        if self.category_changes() > 0 {
            let out = root.join("build").join("table_edits").join("gamecmn").join("enemy_category.bxon");
            let _ = std::fs::create_dir_all(out.parent().unwrap_or(root));
            if let Err(err) = std::fs::write(&out, &self.category_bytes) {
                self.status = format!("Cannot write {}: {err}", out.display());
                self.status_bad = true;
                return;
            }
            jobs.push(("gamecmn/enemy_category.json".to_string(), out));
        }
        if jobs.is_empty() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.save_job = Some(rx);
        self.status = "Rebuilding mod packs (gamecmn / battlecmn)\u{2026}".into();
        self.status_bad = false;
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            // the pack rebuild runs in-process (dqxi_formats::modfs, the Rust port of `table_edit.py save-mod`)
            let mut saved = Vec::new();
            for (rel, out) in jobs {
                let result = std::fs::read(&out)
                    .map_err(|e| format!("cannot read {}: {e}", out.display()))
                    .and_then(|data| dqxi_formats::modfs::save_mod(&root, &rel, &data, None));
                match result {
                    Ok(_) => saved.push(rel),
                    Err(e) => {
                        let _ = tx.send(Err(format!("Pack rebuild failed ({rel}): {e}")));
                        return;
                    }
                }
            }
            let _ = tx.send(Ok(format!("Saved {} to mod/romfs", saved.join(" + "))));
        });
    }
}

pub fn undo_active(app: &mut ViewerApp) {
    app.panels.monsters.undo();
}

pub fn redo_active(app: &mut ViewerApp) {
    app.panels.monsters.redo();
}

pub fn save_active(app: &mut ViewerApp) {
    if app.panels.monsters.save_job.is_none() && app.panels.monsters.modified_cells() > 0 {
        let root = app.dirs.root.clone();
        app.panels.monsters.start_save(&root);
    }
}

/// Sync and poll the live 3D monster model + animation player.
fn sync_preview_3d(app: &mut ViewerApp, ctx: &egui::Context, model_code: &str, sprite_2d_code: &str) {
    // Poll finished background mesh load
    let loaded = app.panels.monsters.preview.rx.as_ref().and_then(|rx| rx.try_recv().ok());
    if let Some((code, result)) = loaded {
        let p = &mut app.panels.monsters.preview;
        if code == p.model_code {
            p.loading = false;
            p.rx = None;
            match result {
                Ok(mesh) => {
                    if mesh.vertices.len() <= 6 {
                        p.mesh = None;
                        p.error = Some(format!(
                            "\"{code}\" is an invisible 1-tri dummy mesh (no 3D geometry — check 2D preview)"
                        ));
                    } else {
                        p.camera = Camera::default();
                        p.user_moved_camera = false;
                        p.framed_key = (0, None);
                        p.framed_aspect = 0.0;
                        p.mesh = Some(Arc::new(mesh));
                        p.mesh_id = crate::render::gpu::next_mesh_id();
                        p.error = None;
                    }
                }
                Err(e) => {
                    p.mesh = None;
                    p.error = Some(e);
                }
            }
        }
    }

    // Trigger load when monster model code changes (once ModelIndex has finished indexing, or immediately for an imported override)
    let override_obj = app.panels.monsters.preview_overrides.get(model_code).cloned();
    let models_ready = override_obj.is_some() || app.data.as_deref().is_some_and(|d| d.models.ready && !d.models.items.is_empty());
    if models_ready && app.panels.monsters.preview.model_code != model_code {
        let root = app.dirs.root.clone();
        let spec = preview_spec(model_code);
        let target = spec.target_code.as_str();
        let lookup_in = |items: &[crate::data::models::Model], code: &str| {
            let hi = format!("{code}_h");
            let lo = format!("{code}_l");
            let prefix = format!("{code}_");
            items
                .iter()
                .find(|m| m.name.eq_ignore_ascii_case(&hi))
                .or_else(|| items.iter().find(|m| m.name.eq_ignore_ascii_case(&lo)))
                .or_else(|| items.iter().find(|m| m.name.eq_ignore_ascii_case(code)))
                .or_else(|| items.iter().find(|m| m.name.to_ascii_lowercase().starts_with(&prefix.to_ascii_lowercase())))
                .map(|m| {
                    let bch = super::model_anim::mod_bch_from_pack(&root, &format!("3d/model/{}.pack", m.name))
                        .or_else(|| super::models::source_bch(&root, &m.rel_dir, &m.name));
                    (m.obj.clone(), m.name.clone(), bch)
                })
        };
        let mut fallback_note: Option<String> = None;
        let mut display_code = spec.target_code.clone();
        let found = if let Some(obj_path) = override_obj {
            let hi = format!("{model_code}_h");
            let lo = format!("{model_code}_l");
            let bch = super::model_anim::mod_bch_from_pack(&root, &format!("3d/model/{hi}.pack"))
                .or_else(|| super::model_anim::mod_bch_from_pack(&root, &format!("3d/model/{lo}.pack")));
            let anim_name = if bch.as_ref().is_some_and(|p| p.to_string_lossy().contains(&hi)) { hi } else { model_code.to_string() };
            Some((obj_path, anim_name, bch))
        } else if spec.dummy_error.is_some() || target.is_empty() {
            None
        } else {
            app.data.as_deref().and_then(|d| {
                let items = &d.models.items;
                if let Some(hit) = lookup_in(items, target) {
                    return Some(hit);
                }
                // Fallback 1: enemy_base.model code (e.g. Abyssal octopot m142d -> m116d)
                if !sprite_2d_code.is_empty() && !sprite_2d_code.eq_ignore_ascii_case(target)
                    && let Some(hit) = lookup_in(items, sprite_2d_code) {
                        display_code = sprite_2d_code.to_string();
                        fallback_note = Some(format!(
                            "3D variant \"{target}\" not in ROM \u{b7} showing \"{sprite_2d_code}\""
                        ));
                        return Some(hit);
                    }
                // Fallback 2: base variant 'a' of the same family (e.g. Lord of Shadows m136b -> m136a, Tickington 2D bosses)
                if let Some(last) = target.chars().last()
                    && ('b'..='z').contains(&last.to_ascii_lowercase()) && target.len() >= 2 {
                        let base_a = format!("{}a", &target[..target.len() - 1]);
                        if let Some(hit) = lookup_in(items, &base_a) {
                            display_code = base_a.clone();
                            fallback_note = Some(format!(
                                "3D variant \"{target}\" not in ROM \u{b7} showing base \"{base_a}\" (use 2D mode for exact sprite)"
                            ));
                            return Some(hit);
                        }
                    }
                None
            })
        };
        let p = &mut app.panels.monsters.preview;
        p.model_code = model_code.to_string();
        p.display_code = display_code;
        p.note = spec.note.map(str::to_string).or(fallback_note);
        p.mesh = None;
        p.error = None;
        let now = ctx.input(|i| i.time);
        if let Some(msg) = spec.dummy_error {
            p.loading = false;
            p.rx = None;
            p.error = Some(msg.to_string());
            p.anim.model_changed(&root, "", None, now);
        } else if let Some((obj_path, name, bch)) = found {
            let (tx, rx) = channel();
            p.rx = Some(rx);
            p.loading = true;
            let code_owned = model_code.to_string();
            let part = spec.part;
            app.pool.submit(move || {
                let mut res = crate::render::mesh::load_obj(&obj_path);
                if let Ok(mesh) = &mut res {
                    filter_mesh_part(mesh, part);
                }
                let _ = tx.send((code_owned, res));
            });
            p.anim.model_changed(&root, &name, bch, now);
        } else {
            p.loading = false;
            p.rx = None;
            p.error = Some(if model_code.is_empty() {
                "No 3D model assigned".into()
            } else {
                format!("3D model \"{model_code}\" not found")
            });
            p.anim.model_changed(&root, "", None, now);
        }
    } else if !models_ready {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    // Tick animation player
    let root = app.dirs.root.clone();
    let p = &mut app.panels.monsters.preview;
    if p.loading {
        ctx.request_repaint_after(std::time::Duration::from_millis(60));
    }
    if p.anim.tick(ctx, p.mesh.as_ref(), p.mesh_id, &app.pool, &root) {
        p.mesh_id = crate::render::gpu::next_mesh_id();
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
    let ctx = ui.ctx().clone();
    app.panels.monsters.ensure_loaded(&dirs);
    app.panels.monsters.poll_save();
    app.panels.monsters.import_dialog.poll(&ctx);
    if let Some(apply) = app.panels.monsters.import_dialog.pending_apply.take() {
        app.panels.monsters.apply_import_result(apply);
    }
    if app.panels.monsters.save_job.is_some() || app.panels.monsters.field_anim_job.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(120));
    }
    if app.panels.monsters.base.is_none() {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("Could not open gamecmn/enemy_base.json."));
        });
        return;
    }
    if app.panels.monsters.filter_dirty {
        app.panels.monsters.rebuild_rows();
    }
    app.panels.monsters.sync_draft();

    // Keep the live 3D model preview synced to the selected monster when visible
    if PREVIEW_DOCK.shown() {
        let sel = app.panels.monsters.selected;
        let selected_model_code = app.panels.monsters.model_3d_code(sel);
        let selected_2d_code = app.panels.monsters.monster_model_code(sel);
        sync_preview_3d(app, &ctx, &selected_model_code, &selected_2d_code);
    }

    let mut open_raw: Option<&'static str> = None;
    let mut jump_model: Option<String> = None;

    // -- Top action bar ------------------------------------------------------
    let bar = egui::Frame::new()
        .fill(theme::BG_RAISED)
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let panel = &mut app.panels.monsters;
                let free_slots = panel.placeholder_rows().len();
                let custom_count = panel.custom_monster_count();
                if custom_count > 0 {
                    let active = panel.only_custom;
                    let fill = if active { theme::OK.gamma_multiply(0.22) } else { theme::BG_PANEL };
                    let stroke = egui::Stroke::new(1.0, if active { theme::OK } else { theme::BORDER });
                    let col = if active { theme::OK } else { theme::TEXT_DIM };
                    let lbl = format!("{custom_count} custom");
                    if ui
                        .add(
                            egui::Button::new(egui::RichText::new(lbl).size(11.5).color(col))
                                .fill(fill)
                                .stroke(stroke)
                                .corner_radius(10.0),
                        )
                        .on_hover_text(format!(
                            "Click to filter to your {custom_count} custom monster(s); {free_slots} unused placeholder slot(s) remain"
                        ))
                        .clicked()
                    {
                        panel.only_custom = !panel.only_custom;
                        if panel.only_custom {
                            panel.show_placeholders = false;
                            panel.family_filter = None;
                        }
                        panel.filter_dirty = true;
                    }
                }
                if crate::ui::widgets::btn(ui, "Import model\u{2026}")
                    .on_hover_text("Import a rigged glTF/GLB monster model and animations onto a free monster family")
                    .clicked()
                {
                    panel.open_import_dialog(&dirs.root);
                }

                if !panel.status.is_empty() {
                    icons::vsep(ui);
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
                        .on_hover_text("Write patched enemy_base / enemy_battle / enemy_battleAction BXONs and rebuild mod/romfs/*.pack  (Ctrl+S)")
                        .clicked()
                    {
                        panel.start_save(&dirs.root);
                    }
                    icons::icon_menu_button(ui, "monsters_more_menu", Icon::More, None, "More monster table actions", |ui| {
                        if ui.add_enabled(dirty, egui::Button::new("Revert all changes").frame(false)).clicked() {
                            for kind in [DocKind::Base, DocKind::Battle, DocKind::Action] {
                                if let Some(d) = panel.doc_mut(kind) {
                                    d.revert();
                                }
                            }
                            panel.category_bytes = panel.category_original.clone();
                            panel.pool_bytes = panel.pool_original.clone();
                            panel.action_pools = load_action_pools(&dirs.root);
                            panel.undo_log.clear();
                            panel.redo_log.clear();
                            panel.draft_for = None;
                            panel.filter_dirty = true;
                            panel.status = "Reverted all monster edits".into();
                            panel.status_bad = false;
                            ui.close();
                        }
                        ui.separator();
                        if ui.add(egui::Button::new("Open enemy_base in Tables\u{2026}").frame(false)).clicked() {
                            open_raw = Some("enemy_base");
                            ui.close();
                        }
                        if ui.add(egui::Button::new("Open enemy_battle in Tables\u{2026}").frame(false)).clicked() {
                            open_raw = Some("enemy_battle");
                            ui.close();
                        }
                        if ui.add(egui::Button::new("Open enemy_battleAction in Tables\u{2026}").frame(false)).clicked() {
                            open_raw = Some("enemy_battleAction");
                            ui.close();
                        }
                    });
                    icons::vsep(ui);
                    if icons::icon_button(ui, Icon::Redo, false, panel.can_redo(), "Redo  (Ctrl+Y)").clicked() {
                        panel.redo();
                    }
                    if icons::icon_button(ui, Icon::Undo, false, panel.can_undo(), "Undo  (Ctrl+Z)").clicked() {
                        panel.undo();
                    }
                    icons::vsep(ui);
                    let prev_lbl = if PREVIEW_DOCK.shown() { "3D Preview" } else { "Show 3D Preview" };
                    if ui
                        .selectable_label(PREVIEW_DOCK.shown(), prev_lbl)
                        .on_hover_text("Toggle the 3D model & animation preview panel on the right")
                        .clicked()
                    {
                        PREVIEW_DOCK.set_shown(!PREVIEW_DOCK.shown());
                    }
                });
            });
        });
    let br = bar.response.rect;
    ui.painter().line_segment([egui::pos2(br.left(), br.bottom()), egui::pos2(br.right(), br.bottom())], egui::Stroke::new(1.0, theme::BORDER));

    // -- Left thumbnail-card browser with Family dropdown --------------------
    let panel = egui::Panel::left("monsters_master_list")
        .resizable(true)
        .default_size(320.0)
        .min_size(230.0)
        .max_size(480.0)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(10)));
    LIST_DOCK.show(ui, panel, |ui| {
            LIST_DOCK.header(ui, |ui| {
                let panel = &mut app.panels.monsters;
                if ui
                    .add(theme::new_button("Monster"))
                    .on_hover_text("Create a new monster, starting as a copy of the selected one (stats, drops, resistances, AI, model)")
                    .clicked()
                {
                    let tpl = panel.selected;
                    panel.open_new_dialog(tpl);
                }
            });
            let panel = &mut app.panels.monsters;
            if super::asset_chrome::search_bar(ui, &mut panel.query, "Search name, model, #id…") {
                panel.filter_dirty = true;
            }
            ui.add_space(4.0);

            // Clean single-row Family dropdown + Edited toggle
            let mod_count = panel.modified_cells();
            ui.horizontal(|ui| {
                let cur_fam_label = if panel.only_custom {
                    "Custom monsters".to_string()
                } else if panel.show_placeholders {
                    "Free slots".to_string()
                } else {
                    FAMILIES
                        .iter()
                        .find(|(k, _)| *k == panel.family_filter)
                        .map(|(_, l)| (*l).to_string())
                        .unwrap_or_else(|| "All Families".into())
                };
                let edited_w = if mod_count > 0 || panel.only_modified { 72.0 } else { 0.0 };
                egui::ComboBox::from_id_salt("mob_family_combo")
                    .selected_text(cur_fam_label)
                    .width((ui.available_width() - edited_w).max(120.0))
                    .show_ui(ui, |ui| {
                        for &(code, label) in FAMILIES {
                            let active = !panel.only_custom && !panel.show_placeholders && panel.family_filter == code;
                            if ui.selectable_label(active, label).clicked() {
                                panel.only_custom = false;
                                panel.show_placeholders = false;
                                panel.family_filter = code;
                                panel.filter_dirty = true;
                            }
                        }
                        ui.separator();
                        let custom_n = panel.custom_monster_count();
                        if ui
                            .selectable_label(panel.only_custom, format!("Custom monsters ({custom_n})"))
                            .clicked()
                        {
                            panel.only_custom = true;
                            panel.show_placeholders = false;
                            panel.family_filter = None;
                            panel.filter_dirty = true;
                        }
                        if ui.selectable_label(panel.show_placeholders, "Free placeholder slots").clicked() {
                            panel.only_custom = false;
                            panel.show_placeholders = true;
                            panel.family_filter = None;
                            panel.filter_dirty = true;
                        }
                    });
                if mod_count > 0 || panel.only_modified {
                    let lbl = egui::RichText::new("\u{25cf} Edited").size(11.5).color(theme::ACCENT);
                    if ui.selectable_label(panel.only_modified, lbl).clicked() {
                        panel.only_modified = !panel.only_modified;
                        panel.filter_dirty = true;
                    }
                }
            });

            ui.add_space(2.0);
            ui.label(theme::faint_label(format!("{} monsters", panel.rows.len())));
            ui.separator();

            if panel.rows.is_empty() {
                ui.add_space(16.0);
                ui.label(theme::faint_label("No monsters match this filter."));
                return;
            }

            let rows_snapshot = panel.rows.clone();
            let selected_row = panel.selected;
            let card_h = 52.0;
            let list_w = ui.available_width();
            let mut newly_selected: Option<usize> = None;
            let mut scroll_row: Option<usize> = None;
            if panel.scroll_to_selected {
                panel.scroll_to_selected = false;
                scroll_row = rows_snapshot.iter().position(|&r| r == selected_row);
            }

            if let Some((row, pos)) = crate::ui::list_nav(ui.ctx(), &rows_snapshot, Some(&selected_row)) {
                newly_selected = Some(row);
                scroll_row = Some(pos);
            }

            crate::ui::show_rows_scrolled(
                ui,
                "monsters_card_scroll",
                card_h,
                4.0,
                rows_snapshot.len(),
                scroll_row,
                |ui, range| {
                    for idx in range {
                        let row = rows_snapshot[idx];
                        let dirty = panel.any_row_dirty(row);
                        let Some(doc) = panel.base.as_ref() else { break };
                        let name = clean_name(&field_by(doc, "name").map(|f| doc.text_value(row, &f)).unwrap_or_else(|| format!("Monster #{row}")));
                        let lvl = field_by(doc, "level").map(|f| int_val(doc, row, &f)).unwrap_or(0);
                        let model = field_by(doc, "model").map(|f| doc.text_value(row, &f)).unwrap_or_default();
                        let fam = field_by(doc, "monster_family").map(|f| int_val(doc, row, &f) as u8).unwrap_or(255);
                        let tex = panel.thumb_tex(&ctx, &dirs.root, &model);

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
                                ui.set_width((list_w - 18.0).max(160.0));
                                ui.set_height(card_h - 10.0);
                                ui.horizontal_centered(|ui| {
                                    draw_thumb(ui, tex.as_ref(), 34.0);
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
                                                    egui::RichText::new(&name)
                                                        .color(if is_sel { theme::TEXT } else { theme::TEXT_DIM })
                                                        .size(12.5)
                                                        .strong(),
                                                )
                                                .truncate(),
                                            );
                                        });
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            if panel.is_custom_monster(row) {
                                                ui.label(egui::RichText::new("CUSTOM").color(theme::OK).size(9.5).strong());
                                                ui.label(egui::RichText::new("\u{b7}").color(theme::TEXT_FAINT).size(10.5));
                                            }
                                            ui.label(
                                                egui::RichText::new(format!("{} \u{b7} Lv.{lvl}", family_name(fam)))
                                                    .color(theme::TEXT_FAINT)
                                                    .size(10.5),
                                            );
                                        });
                                    });
                                });
                            });
                        let resp = ui.interact(frame_resp.response.rect, ui.scope_id().with(("mob_card", row)), egui::Sense::click());
                        // several monsters share a name (story fights, reruns): the number tells them apart
                        let resp = resp.on_hover_text(if model.is_empty() { format!("Enemy #{row}") } else { format!("Enemy #{row} \u{b7} model {model}") });
                        if resp.hovered() && !is_sel {
                            ui.painter().rect_stroke(frame_resp.response.rect, 5.0, egui::Stroke::new(1.0, theme::BORDER_LIGHT), egui::StrokeKind::Inside);
                        }
                        if resp.clicked() {
                            newly_selected = Some(row);
                        }
                    }
                },
            );
            if let Some(r) = newly_selected {
                panel.selected = r;
            }
        });

    // -- Right live animated 3D model preview panel --------------------------
    let max_preview_w = (ui.ctx().content_rect().width() * 0.55).clamp(420.0, 900.0);
    let panel = egui::Panel::right("monsters_3d_preview")
        .resizable(true)
        .default_size(320.0)
        .min_size(240.0)
        .max_size(max_preview_w)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(10)));
    PREVIEW_DOCK.show(ui, panel, |ui| {
            let sel_row = app.panels.monsters.selected;
            let sprite_2d_code = app.panels.monsters.monster_model_code(sel_row);
            let model_3d_for_2d = app.panels.monsters.model_3d_code(sel_row);
            let model_code = app.panels.monsters.preview.model_code.clone();
            let jump_code = if !app.panels.monsters.preview.display_code.is_empty() {
                app.panels.monsters.preview.display_code.clone()
            } else {
                model_code.clone()
            };
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Preview").color(theme::TEXT).size(13.5).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    PREVIEW_DOCK.hide_button(ui);
                    if app.panels.monsters.preview_mode != PreviewMode::Mode2D {
                        if !jump_code.is_empty()
                            && crate::ui::icons::icon_text_button(
                                ui,
                                crate::ui::icons::Icon::External,
                                "Models",
                                true,
                                None,
                                true,
                                true,
                            )
                            .on_hover_text("Open in full Models viewer")
                            .clicked()
                        {
                            jump_model = Some(format!("{jump_code}_h"));
                        }
                        if crate::ui::widgets::btn_small(ui, "Reset").on_hover_text("Reset camera").clicked() {
                            let p = &mut app.panels.monsters.preview;
                            p.camera = Camera::default();
                            p.user_moved_camera = false;
                            p.framed_aspect = 0.0;
                        }
                    }
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let mode = app.panels.monsters.preview_mode;
                for (m, lbl) in [(PreviewMode::Mode3D, "3D"), (PreviewMode::Mode2D, "2D"), (PreviewMode::Both, "Both")] {
                    let active = mode == m;
                    let fill = if active { theme::ACCENT.gamma_multiply(0.22) } else { theme::BG_RAISED };
                    let stroke = egui::Stroke::new(1.0, if active { theme::ACCENT } else { theme::BORDER });
                    let col = if active { theme::ACCENT } else { theme::TEXT_DIM };
                    if ui
                        .add(
                            egui::Button::new(egui::RichText::new(lbl).size(11.0).color(col))
                                .fill(fill)
                                .stroke(stroke)
                                .corner_radius(10.0),
                        )
                        .clicked()
                    {
                        app.panels.monsters.preview_mode = m;
                    }
                }
            });
            ui.add_space(6.0);

            let mode = app.panels.monsters.preview_mode;
            let show_3d = mode == PreviewMode::Mode3D || mode == PreviewMode::Both;
            let show_2d = mode == PreviewMode::Mode2D || mode == PreviewMode::Both;

            let note = app.panels.monsters.preview.note.clone();
            let bottom_reserve = if show_3d {
                46.0 + if note.is_some() { 30.0 } else { 0.0 }
            } else {
                24.0
            };
            let vp_w = (ui.available_width() - 2.0).max(160.0);
            let total_h = (ui.available_height() - bottom_reserve).max(180.0);
            let vp_h = if mode == PreviewMode::Both {
                (total_h * 0.56).max(140.0)
            } else {
                total_h
            };

            if show_3d {
                let aspect = vp_w / vp_h.max(1.0);
                {
                    let p = &mut app.panels.monsters.preview;
                    if let Some(m) = p.mesh.clone() {
                        let key = (p.mesh_id, p.anim.bounds_key().1);
                        let aspect_changed = (aspect - p.framed_aspect).abs() > 0.02;
                        if !p.user_moved_camera && (p.framed_key != key || aspect_changed) {
                            let bounds = p.anim.active_bounds(&m.bounds);
                            p.camera.frame_for_aspect(&bounds, aspect);
                            p.framed_key = key;
                            p.framed_aspect = aspect;
                        }
                    }
                }
                let mut camera = app.panels.monsters.preview.camera;
                let mut moved = false;
                let mut reset_cam = false;
                let opts = RenderOptions {
                    wireframe: app.panels.monsters.preview.wireframe,
                    show_grid: app.panels.monsters.preview.show_grid,
                    show_axes: false,
                    ..Default::default()
                };
                let mesh = app.panels.monsters.preview.mesh.as_ref().map(|m| (app.panels.monsters.preview.mesh_id, m.clone()));
                let posed = app.panels.monsters.preview.anim.posed();
                let loading = app.panels.monsters.preview.loading;
                let err_msg = app.panels.monsters.preview.error.clone();

                egui::Frame::new()
                    .fill(theme::BG)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(6.0)
                    .show(ui, |ui| {
                        ui.allocate_ui(egui::vec2(vp_w, vp_h), |ui| {
                            if mesh.is_some() {
                                let resp = paint_mesh_viewport_posed(ui, app.renderer.clone(), &camera, opts, mesh, posed)
                                    .on_hover_text("Drag to orbit \u{b7} Scroll to zoom \u{b7} Double-click to reset");
                                if resp.dragged_by(egui::PointerButton::Primary) {
                                    let d = resp.drag_delta();
                                    if d != egui::Vec2::ZERO {
                                        camera.orbit(d.x, d.y);
                                        moved = true;
                                    }
                                }
                                if resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Middle) {
                                    let d = resp.drag_delta();
                                    if d != egui::Vec2::ZERO {
                                        camera.pan(d.x, d.y, resp.rect.height());
                                        moved = true;
                                    }
                                }
                                if resp.hovered() {
                                    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                                    if scroll != 0.0 {
                                        camera.zoom(scroll);
                                        moved = true;
                                    }
                                }
                                if resp.double_clicked() {
                                    reset_cam = true;
                                }
                                let p = &mut app.panels.monsters.preview;
                                if reset_cam {
                                    p.camera = Camera::default();
                                    p.user_moved_camera = false;
                                    p.framed_aspect = 0.0;
                                    if let Some(m) = p.mesh.clone() {
                                        let bounds = p.anim.active_bounds(&m.bounds);
                                        p.camera.frame_for_aspect(&bounds, aspect);
                                        p.framed_key = (p.mesh_id, p.anim.bounds_key().1);
                                        p.framed_aspect = aspect;
                                    }
                                } else {
                                    p.camera = camera;
                                    if moved {
                                        p.user_moved_camera = true;
                                    }
                                }
                            } else {
                                ui.centered_and_justified(|ui| {
                                    if loading {
                                        ui.label(theme::dim_label(format!("Loading {model_code}\u{2026}")));
                                    } else if let Some(err) = err_msg {
                                        ui.label(theme::faint_label(err));
                                    } else {
                                        ui.label(theme::faint_label("No 3D preview"));
                                    }
                                });
                            }
                        });
                    });

                ui.add_space(6.0);
                app.panels.monsters.preview.anim.ui_compact(ui);
                if let Some(note) = note {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(egui::RichText::new(note).color(theme::TEXT_DIM).size(11.0)).wrap());
                }
            }

            if show_2d {
                if show_3d {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("2D Battle Sprite & Animation").color(theme::TEXT).size(12.0).strong());
                        if !sprite_2d_code.is_empty() {
                            ui.label(theme::faint_label(format!("({sprite_2d_code})")));
                        }
                    });
                    ui.add_space(4.0);
                }
                let h2d = if mode == PreviewMode::Both {
                    (ui.available_height() - 22.0).max(160.0)
                } else {
                    (ui.available_height() - 26.0).max(220.0)
                };
                let has_static_2d = [!sprite_2d_code.is_empty(), !model_3d_for_2d.is_empty()]
                    .into_iter()
                    .zip([sprite_2d_code.as_str(), model_3d_for_2d.as_str()])
                    .any(|(ok, code)| ok && dirs.root.join("game_assets/textures/2d_battle_enemies").join(format!("{code}.png")).is_file());
                let tex_2d = app
                    .panels
                    .monsters
                    .sprite_2d_tex(&ctx, &dirs.root, &sprite_2d_code, &model_3d_for_2d);
                if app.panels.monsters.anim_2d.needs_sync(&sprite_2d_code, &model_3d_for_2d, has_static_2d) {
                    let skill_infos = app.panels.monsters.skill_infos.clone();
                    let skill_names = app.panels.monsters.skill_names.clone();
                    let skill_lbl = move |id: u16| -> String {
                        if let Some(info) = skill_infos.get(id as usize) {
                            return info.label.clone();
                        }
                        skill_names
                            .get(id as usize)
                            .filter(|s| !s.is_empty())
                            .cloned()
                            .unwrap_or_default()
                    };
                    app.panels.monsters.anim_2d.sync(
                        &dirs.root,
                        &ctx,
                        &sprite_2d_code,
                        &model_3d_for_2d,
                        has_static_2d,
                        &skill_lbl,
                    );
                }
                let fallback_msg = if sprite_2d_code.is_empty() {
                    "No 2D battle sprite assigned".to_string()
                } else {
                    format!("2D sprite \"{sprite_2d_code}.png\" not found")
                };
                let caption = app.panels.monsters.anim_2d.show(
                    ui,
                    vp_w,
                    h2d,
                    tex_2d.as_ref(),
                    &fallback_msg,
                );
                if !caption.is_empty() {
                    ui.add_space(4.0);
                    ui.label(theme::faint_label(caption));
                }
            }
        });

    // -- Center detail inspector ---------------------------------------------
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::same(14)))
        .show(ui, |ui| {
            let panel = &mut app.panels.monsters;
            let row = panel.selected;
            let content_w = (ui.available_width() - 14.0).clamp(360.0, 1560.0);
            egui::ScrollArea::both().id_salt("monsters_detail_scroll").auto_shrink([false, false]).show(ui, |ui| {
                ui.set_min_width(content_w);
                ui.set_max_width(content_w);
                let Some(base) = panel.base.as_ref() else { return };
                let f_name = field_by(base, "name");
                let f_fam_id = field_by(base, "family_id");
                let f_mob_fam = field_by(base, "monster_family");
                let f_lvl = field_by(base, "level");
                let f_mod = field_by(base, "model");
                let f_var = field_by(base, "variant");
                let f_scale = field_by(base, "scale");

                let cur_name = clean_name(&f_name.as_ref().map(|f| base.text_value(row, f)).unwrap_or_default());
                let cur_model = f_mod.as_ref().map(|f| base.text_value(row, f)).unwrap_or_default();
                let cur_fam = f_mob_fam.as_ref().map(|f| int_val(base, row, f) as u8).unwrap_or(255);
                let free_slots = panel.placeholder_rows().len();
                let is_ph = panel.is_placeholder(row);
                let is_custom = panel.is_custom_monster(row);
                let header_tex = panel.thumb_tex(&ctx, &dirs.root, &cur_model);

                // Header (clean — no cluttered sibling family list!)
                ui.horizontal(|ui| {
                    draw_thumb(ui, header_tex.as_ref(), 44.0);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let tip = if cur_model.is_empty() { format!("Enemy #{row}") } else { format!("Enemy #{row}\nModel: {cur_model}") };
                        ui.label(theme::heading(if cur_name.is_empty() { "Unnamed monster".to_string() } else { cur_name.clone() })).on_hover_text(&tip);
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(family_name(cur_fam)).color(theme::ACCENT).size(12.0)).on_hover_text(tip);
                            if is_custom {
                                let kind_lbl = if row >= dqxi_formats::table_extend::RETAIL_MONSTER_COUNT {
                                    format!("CUSTOM #{row}")
                                } else {
                                    format!("CUSTOM SLOT #{row}")
                                };
                                egui::Frame::new()
                                    .fill(theme::OK.gamma_multiply(0.16))
                                    .stroke(egui::Stroke::new(1.0, theme::OK.gamma_multiply(0.45)))
                                    .corner_radius(4.0)
                                    .inner_margin(egui::Margin::symmetric(5, 1))
                                    .show(ui, |ui| {
                                        ui.label(egui::RichText::new(kind_lbl).color(theme::OK).size(10.5).strong());
                                    });
                            } else if is_ph {
                                ui.label(egui::RichText::new("PLACEHOLDER").color(theme::WARN).size(11.0).strong());
                            }
                        });
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if is_custom {
                            let del_btn = egui::Button::new(egui::RichText::new("Delete").color(theme::ERR).size(12.0))
                                .fill(theme::ERR.gamma_multiply(0.12))
                                .stroke(egui::Stroke::new(1.0, theme::ERR.gamma_multiply(0.45)));
                            if ui
                                .add(del_btn)
                                .on_hover_text("Delete this custom monster from the mod")
                                .clicked()
                            {
                                panel.open_delete_dialog(row);
                            }
                        }
                        let can_clone = panel.modified_cells() == 0;
                        let clone_tip = if can_clone {
                            format!(
                                "Create a new monster (appended as a brand-new row or in one of {free_slots} unused placeholder slots) starting from this one"
                            )
                        } else {
                            "Save or revert unsaved monster edits before creating a new monster".to_string()
                        };
                        if ui
                            .add_enabled(can_clone, egui::Button::new("Clone as new monster"))
                            .on_hover_text(clone_tip)
                            .clicked()
                        {
                            panel.open_new_dialog(row);
                        }
                        let row_dirty = panel.any_row_dirty(row);
                        if row_dirty && crate::ui::widgets::btn_danger(ui, "Revert monster").on_hover_text("Revert every field on this monster back to retail").clicked() {
                            let rev_base = panel.base.as_mut().is_some_and(|d| d.revert_row(row));
                            let rev_battle = panel.battle.as_mut().is_some_and(|b| row < b.row_count() && b.revert_row(row));
                            let rev_action = panel.battle_action.as_mut().is_some_and(|a| row < a.row_count() && a.revert_row(row));
                            if rev_base || rev_battle || rev_action {
                                panel.record(EditTarget::Multi {
                                    base: rev_base,
                                    battle: rev_battle,
                                    action: rev_action,
                                });
                            }
                            panel.draft_for = None;
                            panel.filter_dirty = true;
                        }
                    });
                });
                ui.add_space(10.0);

                // Wide windows: who the monster is and what it drops (left) beside how it fights (right)
                let mut cols = crate::ui::widgets::FormColumns::new(ui, 1180.0, 760.0);

                // -- Card 1: Identity (enemy_base) ---------------------------
                card(cols.next_left(), "Identity", |ui| {
                    let doc_clean = f_name
                        .as_ref()
                        .and_then(|f| panel.base.as_ref().map(|d| clean_name(&d.text_value(row, f))))
                        .unwrap_or_default();
                    let name_changed = panel.name_draft != doc_clean;

                    egui::Grid::new("monster_base_grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                        ui.label(theme::dim_label("Name"));
                        ui.horizontal(|ui| {
                            let resp = ui.add(egui::TextEdit::singleline(&mut panel.name_draft).desired_width(280.0));
                            let commit = (resp.lost_focus() && name_changed)
                                || (resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && name_changed);
                            if (name_changed && crate::ui::widgets::btn_small(ui, "Apply").clicked()) || commit {
                                let encoded = if panel.had_ctrl_prefix {
                                    format!("\u{e008}{}", panel.name_draft)
                                } else {
                                    panel.name_draft.clone()
                                };
                                if let (Some(doc), Some(f)) = (panel.base.as_mut(), f_name.as_ref()) {
                                    match doc.set(row, f, &Value::Text(encoded)) {
                                        Ok(_) => {
                                            panel.record(EditTarget::Single(DocKind::Base));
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
                            if let Some(f) = f_name.as_ref()
                                && revert_btn(ui, panel, DocKind::Base, row, f, 20.0) {
                                    panel.draft_for = None;
                                }
                        });
                        ui.end_row();

                        if let Some(ff) = f_mob_fam.as_ref() {
                            let fam_v = panel.base.as_ref().map(|d| int_val(d, row, ff) as u8).unwrap_or(0);
                            ui.label(theme::dim_label("Family"));
                            ui.horizontal(|ui| {
                                let mut picked: Option<u8> = None;
                                egui::ComboBox::from_id_salt("mob_edit_fam")
                                    .selected_text(family_name(fam_v))
                                    .width(160.0)
                                    .show_ui(ui, |ui| {
                                        for &(code_opt, label) in FAMILIES {
                                            if let Some(code) = code_opt
                                                && ui.selectable_label(fam_v == code, label).clicked() {
                                                    picked = Some(code);
                                                }
                                        }
                                    });
                                if let Some(v) = picked {
                                    set_int(panel, DocKind::Base, row, ff, v as i64);
                                    panel.filter_dirty = true;
                                }
                                revert_btn(ui, panel, DocKind::Base, row, ff, 20.0);
                            });
                            ui.end_row();
                        }

                        if let Some(fl) = f_lvl.as_ref() {
                            let mut lvl = panel.base.as_ref().map(|d| int_val(d, row, fl)).unwrap_or(0);
                            ui.label(theme::dim_label("Level"));
                            ui.horizontal(|ui| {
                                if ui.add(egui::Slider::new(&mut lvl, 0..=99)).changed() {
                                    set_int(panel, DocKind::Base, row, fl, lvl);
                                }
                                revert_btn(ui, panel, DocKind::Base, row, fl, 20.0);
                            });
                            ui.end_row();
                        }

                        if let Some(fs) = f_scale.as_ref() {
                            let mut sc = panel.base.as_ref().map(|d| float_val(d, row, fs)).unwrap_or(0.4);
                            // the rare variant this monster can turn into (row +0x16; 0xFFFF = none), see FUN_002EC0BC
                            let variant = panel
                                .base
                                .as_ref()
                                .and_then(|b| b.row_bytes(row))
                                .filter(|bytes| bytes.len() >= 0x18)
                                .map(|bytes| u16::from_le_bytes([bytes[0x16], bytes[0x17]]))
                                .filter(|&tid| tid != ITEM_NONE)
                                .map(|tid| panel.monster_display_name(tid as usize).unwrap_or_else(|| super::editor::monster_name(tid as u32)));
                            ui.label(theme::dim_label("Rare variant"))
                                .on_hover_text("When you meet this monster, the game rolls this chance; on a hit the battle uses its rare (Rarefied) variant instead. An equipped accessory can raise the odds. The game code calls this \u{201c}reincarnation\u{201d} (FUN_002EC0BC). Stored in the base table's 'scale' column, which is not a model scale.");
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    let one_in = if sc > 0.0 { format!("1 in {:.0}", 100.0 / sc) } else { "never".to_string() };
                                    let words = match &variant {
                                        Some(v) if sc > 0.0 => format!("{one_in} battles become {v}"),
                                        Some(v) => format!("Never becomes {v}"),
                                        None => "No rare variant, so this chance does nothing".to_string(),
                                    };
                                    ui.label(egui::RichText::new(words).color(if variant.is_some() { theme::TEXT } else { theme::TEXT_FAINT }).size(12.0));
                                    revert_btn(ui, panel, DocKind::Base, row, fs, 20.0);
                                });
                                ui.add_enabled_ui(variant.is_some(), |ui| {
                                    ui.horizontal(|ui| {
                                        if ui.add(egui::DragValue::new(&mut sc).range(0.0..=100.0).speed(0.05).max_decimals(2).suffix(" %")).changed() {
                                            set_float(panel, DocKind::Base, row, fs, sc);
                                        }
                                        for (lbl, preset, tip) in [
                                            ("1 in 250", 0.4f32, "The game's default"),
                                            ("1 in 64", 1.5625, "1.56 %"),
                                            ("1 in 32", 3.125, "3.13 %"),
                                            ("1 in 16", 6.25, "6.25 %"),
                                            ("1 in 8", 12.5, "12.5 %"),
                                        ] {
                                            if crate::ui::widgets::btn_small(ui, &lbl).on_hover_text(tip).clicked() {
                                                set_float(panel, DocKind::Base, row, fs, preset);
                                            }
                                        }
                                    });
                                });
                            });
                            ui.end_row();
                        }
                    });
                });

                // -- Card 2: Combat Stats & Rewards (enemy_battle) -----------
                let has_battle_row = panel.battle.as_ref().is_some_and(|b| row < b.row_count());
                if has_battle_row {
                    card(cols.next_left(), "Combat Stats & Rewards", |ui| {
                        egui::Grid::new("monster_stats_grid").num_columns(4).spacing([18.0, 8.0]).show(ui, |ui| {
                            stat_cell(ui, panel, row, "HP", "hp", 65535, "Max HP in battle");
                            stat_cell(ui, panel, row, "MP", "mp", 65535, "Max MP in battle");
                            ui.end_row();

                            stat_cell(ui, panel, row, "Attack", "attack", 9999, "Base physical attack power");
                            stat_cell(ui, panel, row, "Defence", "defence", 9999, "Base physical defence");
                            ui.end_row();

                            stat_cell(ui, panel, row, "Agility", "agility", 9999, "Turn-order speed stat");
                            stat_cell(ui, panel, row, "EXP", "exp", 9_999_999, "Experience points awarded on defeat");
                            ui.end_row();

                            stat_cell(ui, panel, row, "Gold", "gold", 65535, "Gold coins dropped on defeat");
                            ui.label("");
                            ui.label("");
                            ui.end_row();
                        });
                    });

                    // -- Card 3: Item Drops (enemy_battle) -------------------
                    card(cols.next_left(), "Item Drops", |ui| {
                        egui::Grid::new("monster_drops_grid").num_columns(3).spacing([12.0, 8.0]).show(ui, |ui| {
                            drop_row_ui(ui, &ctx, &dirs.root, panel, row, false);
                            ui.end_row();
                            drop_row_ui(ui, &ctx, &dirs.root, panel, row, true);
                            ui.end_row();
                        });
                        let no_drops = panel.battle.as_ref().is_some_and(|b| {
                            ["drop_common", "drop_rare"].iter().all(|k| field_by(b, k).is_none_or(|f| int_val(b, row, &f) == ITEM_NONE as i64))
                        });
                        if no_drops {
                            ui.add_space(4.0);
                            small_text(
                                ui,
                                "Drops nothing in the original game. That's normal for bosses (only 3 of 85 have drops). Pick an item above to add one.",
                                theme::TEXT_FAINT,
                            );
                        }
                    });

                }

                // -- Card 4: Skillset & AI Behavior (enemy_battleAction) -----
                let has_action_row = panel.battle_action.as_ref().is_some_and(|a| row < a.row_count());
                if has_action_row {
                    if panel.ai_phase_row != Some(row) {
                        panel.ai_phase = 0;
                        panel.ai_phase_row = Some(row);
                    }
                    card(cols.next_right(), "Skillset & AI Behavior", |ui| ai_card(ui, panel, row));
                }

                // -- Card 5: Decoded Elemental & Status Resistances ----------
                if has_battle_row {
                    let resist_fields: Vec<Field> = panel
                        .battle
                        .as_ref()
                        .map(|b| b.fields().iter().filter(|f| f.name.starts_with("resist_")).cloned().collect())
                        .unwrap_or_default();

                    card(cols.next_left(), "Elemental & Status Resistances", |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new("0% Immune").color(theme::INFO).size(11.0));
                            ui.label(theme::faint_label("\u{b7}"));
                            ui.label(egui::RichText::new("<100% Resist").color(theme::OK).size(11.0));
                            ui.label(theme::faint_label("\u{b7}"));
                            ui.label(theme::faint_label("100% Normal"));
                            ui.label(theme::faint_label("\u{b7}"));
                            ui.label(egui::RichText::new(">100% Weak").color(theme::ERR).size(11.0));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                for (lbl, val) in [("All 0%", 0i64), ("All 50%", 50), ("All 100%", 100)] {
                                    if crate::ui::widgets::btn_small(ui, &lbl).clicked() {
                                        for f in &resist_fields {
                                            set_int(panel, DocKind::Battle, row, f, val);
                                        }
                                    }
                                }
                            });
                        });

                        ui.add_space(8.0);
                        ui.label(theme::faint_label("ELEMENTS"));
                        ui.add_space(3.0);
                        egui::Grid::new("mob_elem_grid").num_columns(4).spacing([8.0, 6.0]).show(ui, |ui| {
                            for (idx, &(slot, label, tip)) in ELEMENT_SLOTS.iter().enumerate() {
                                if let Some(f) = resist_fields.get(slot) {
                                    resist_chip(ui, panel, row, f, label, tip);
                                }
                                if (idx + 1) % 4 == 0 {
                                    ui.end_row();
                                }
                            }
                            ui.end_row();
                        });

                        ui.add_space(8.0);
                        ui.label(theme::faint_label("STATUS AILMENTS & DEBUFFS"));
                        ui.add_space(3.0);
                        egui::Grid::new("mob_status_grid").num_columns(4).spacing([8.0, 6.0]).show(ui, |ui| {
                            for (idx, &(slot, label)) in STATUS_SLOTS.iter().enumerate() {
                                if let Some(f) = resist_fields.get(slot) {
                                    let tip = format!("{label} (slot #{slot:02}) — 0% = immune, 100% = normal, >100% = vulnerable");
                                    resist_chip(ui, panel, row, f, label, &tip);
                                }
                                if (idx + 1) % 4 == 0 {
                                    ui.end_row();
                                }
                            }
                            ui.end_row();
                        });

                        ui.add_space(6.0);
                        egui::CollapsingHeader::new(theme::faint_label("Other / advanced resistance slots (0, 25\u{2013}31)"))
                            .default_open(false)
                            .show(ui, |ui| {
                                egui::Grid::new("mob_other_res_grid").num_columns(4).spacing([8.0, 6.0]).show(ui, |ui| {
                                    for (idx, &slot) in OTHER_RESIST_SLOTS.iter().enumerate() {
                                        if let Some(f) = resist_fields.get(slot) {
                                            let lbl = format!("Slot #{slot:02}");
                                            resist_chip(ui, panel, row, f, &lbl, &f.name);
                                        }
                                        if (idx + 1) % 4 == 0 {
                                            ui.end_row();
                                        }
                                    }
                                });
                            });
                    });

                }
                cols.finish(ui);
                ui.add_space(10.0);

                // -- Card 6: Advanced & 3D Bone Anchors (collapsed) ---------
                egui::Frame::new()
                    .fill(theme::BG_PANEL)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        egui::CollapsingHeader::new(
                            egui::RichText::new("Advanced & 3D Bone Anchors")
                                .color(theme::TEXT_DIM)
                                .size(13.0)
                                .strong(),
                        )
                        .default_open(false)
                        .show(ui, |ui| {
                            ui.add_space(4.0);
                            let anchor_offsets: Vec<(&str, &str, Option<Field>)> = if has_battle_row {
                                panel
                                    .battle
                                    .as_ref()
                                    .map(|b| {
                                        vec![
                                            ("Anchor offset 1", "Visual / camera height offset at +0x2C", field_by(b, "battle_multiplier_1")),
                                            ("Anchor offset 2", "Visual / camera distance offset at +0x60", field_by(b, "battle_multiplier_2")),
                                            ("Anchor offset 3", "Visual / camera radius offset at +0x70", field_by(b, "battle_multiplier_3")),
                                        ]
                                    })
                                    .unwrap_or_default()
                            } else {
                                Vec::new()
                            };
                            let bone_names: Vec<(&str, String)> = if has_battle_row {
                                panel
                                    .battle
                                    .as_ref()
                                    .map(|b| {
                                        [
                                            ("Head / Hat bone", "head_bone"),
                                            ("Root bone", "root_bone"),
                                            ("Body bone", "body_bone"),
                                            ("Focus target bone", "focus_bone"),
                                            ("Hit bone", "hit_bone"),
                                        ]
                                        .into_iter()
                                        .map(|(lbl, key)| (lbl, field_by(b, key).map(|f| b.text_value(row, &f)).unwrap_or_default()))
                                        .collect()
                                    })
                                    .unwrap_or_default()
                            } else {
                                Vec::new()
                            };

                            egui::Grid::new("monster_adv_grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                                if let Some(fv) = f_var.as_ref() {
                                    let var = panel.base.as_ref().map(|d| int_val(d, row, fv)).unwrap_or(0);
                                    ui.label(theme::dim_label("Colour variant"))
                                        .on_hover_text("Palette variant index (0..7 = a..h) corresponding to the model suffix");
                                    ui.horizontal(|ui| {
                                        if let Some(i) = icons::segmented(
                                            ui,
                                            &[
                                                ("a", var == 0, true, "Variant a"),
                                                ("b", var == 1, true, "Variant b"),
                                                ("c", var == 2, true, "Variant c"),
                                                ("d", var == 3, true, "Variant d"),
                                                ("e", var == 4, true, "Variant e"),
                                                ("f", var == 5, true, "Variant f"),
                                                ("g", var == 6, true, "Variant g"),
                                                ("h", var == 7, true, "Variant h"),
                                            ],
                                        ) {
                                            set_int(panel, DocKind::Base, row, fv, i as i64);
                                        }
                                        revert_btn(ui, panel, DocKind::Base, row, fv, 18.0);
                                    });
                                    ui.end_row();
                                }

                                if let Some(ff) = f_fam_id.as_ref() {
                                    let mut fam = panel.base.as_ref().map(|d| int_val(d, row, ff)).unwrap_or(0);
                                    // family_id is the row of gamecmn/enemy_category; its +0x96 picks the model family (res_model3d):
                                    // 205 = m160, 206 = m163, 207 = m162 ... The variant above adds the a / b / c letter.
                                    ui.label(theme::dim_label("Model family"))
                                        .on_hover_text("Row of gamecmn/enemy_category: picks the model family (3d/model/<family><variant>_h / _l) and the battle and field motion packs (3d/motion/<family>_btl / _fld). The Variant above adds the letter (a, b, c ...). Monsters sharing a family share its animations and battle script");
                                    ui.horizontal(|ui| {
                                        if ui.add(egui::DragValue::new(&mut fam).range(0..=65535)).changed() {
                                            set_int(panel, DocKind::Base, row, ff, fam);
                                        }
                                        revert_btn(ui, panel, DocKind::Base, row, ff, 18.0);
                                        let family = panel.category_model_bases.get(fam.max(0) as usize).cloned().unwrap_or_default();
                                        let users = panel
                                            .base
                                            .as_ref()
                                            .map(|b| (0..b.row_count()).filter(|&r| r != row && int_val(b, r, ff) == fam).count())
                                            .unwrap_or(0);
                                        let file_users = if family.is_empty() {
                                            0
                                        } else {
                                            panel
                                                .base
                                                .as_ref()
                                                .map(|b| {
                                                    (0..b.row_count())
                                                        .filter(|&r| {
                                                            r != row && {
                                                                let fid = int_val(b, r, ff);
                                                                fid != fam
                                                                    && fid >= 0
                                                                    && panel
                                                                        .category_model_bases
                                                                        .get(fid as usize)
                                                                        .is_some_and(|m| m == &family)
                                                            }
                                                        })
                                                        .count()
                                                })
                                                .unwrap_or(0)
                                        };
                                        if family.is_empty() {
                                            ui.label(theme::faint_label("no model family"));
                                        } else if users == 0 && file_users == 0 {
                                            ui.label(egui::RichText::new(format!("\u{2192} {family} (truly unused)")).color(theme::OK).size(12.0));
                                        } else if users == 0 {
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "\u{2192} {family} (row free, files shared with {file_users} other monster{})",
                                                    if file_users == 1 { "" } else { "s" }
                                                ))
                                                .color(theme::WARN)
                                                .size(12.0),
                                            )
                                            .on_hover_text(
                                                "Another enemy_category row points at the same 3D model files. Replacing this family's model/motions will affect those monsters too.",
                                            );
                                        } else {
                                            ui.label(theme::faint_label(format!(
                                                "\u{2192} {family} (shared with {users} other monster{})",
                                                if users == 1 { "" } else { "s" }
                                            )));
                                        }
                                        if crate::ui::widgets::btn_small(ui, "Import model & animations\u{2026}")
                                            .on_hover_text("Import a rigged glTF/GLB model and animations onto a free family")
                                            .clicked()
                                        {
                                            panel.open_import_dialog(&dirs.root);
                                        }
                                    });
                                    ui.end_row();

                                    let fam_row = fam.max(0) as usize;
                                    let family_str = panel.category_model_bases.get(fam_row).cloned().unwrap_or_default();
                                    if !family_str.is_empty() && panel.field_bxon_state(&dirs.root, &family_str) == FieldBxonState::Missing {
                                        ui.label(egui::RichText::new("Field walk anim").color(theme::WARN));
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                egui::RichText::new("No field animation map (field.bxon): field symbols won't animate.")
                                                    .color(theme::WARN),
                                            );
                                            let busy = panel.field_anim_job.is_some();
                                            if ui
                                                .add_enabled(!busy, egui::Button::new("Add field animation map"))
                                                .on_hover_text(
                                                    "Copy a matching field.bxon (e.g. from m161) into mod/romfs/3d/motion/<family>_fld.pack after checking every clip exists in motion_fld.bch",
                                                )
                                                .clicked()
                                            {
                                                panel.start_add_field_anim_map(&dirs.root, &family_str);
                                            }
                                        });
                                        ui.end_row();
                                    }

                                    if category_row_offset(&panel.category_bytes, fam_row).is_some() {
                                        ui.label(theme::dim_label("Family size")).on_hover_text(
                                            "10 size/footprint floats in gamecmn/enemy_category.bxon (+0x38..+0x78) shared by monsters of this family. When taking over a large family, copy sizes from a monster of matching size.",
                                        );
                                        ui.vertical(|ui| {
                                            let mut picked_donor: Option<(usize, String)> = None;
                                            ui.horizontal(|ui| {
                                                egui::ComboBox::from_id_salt(("copy_family_size", fam_row))
                                                    .selected_text("Copy size from family\u{2026}")
                                                    .width(210.0)
                                                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                                                    .show_ui(ui, |ui| {
                                                        panel.ensure_family_picker_entries(&dirs.root);
                                                        ui.horizontal(|ui| {
                                                            ui.add(
                                                                egui::TextEdit::singleline(&mut panel.family_size_filter)
                                                                    .hint_text("Search monster or family\u{2026}")
                                                                    .desired_width(180.0),
                                                            );
                                                            if !panel.family_size_filter.is_empty() && crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Clear filter").clicked() {
                                                                panel.family_size_filter.clear();
                                                            }
                                                        });
                                                        ui.separator();
                                                        let q = panel.family_size_filter.trim().to_lowercase();
                                                        egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
                                                            for entry in panel.family_picker_entries.as_deref().unwrap_or(&[]) {
                                                                if !q.is_empty() && !entry.search_text.contains(&q) {
                                                                    continue;
                                                                }
                                                                if ui
                                                                    .selectable_label(entry.row == fam_row, &entry.label)
                                                                    .on_hover_text(&entry.tooltip)
                                                                    .clicked()
                                                                {
                                                                    ui.close();
                                                                    picked_donor = Some((entry.row, entry.label.clone()));
                                                                }
                                                            }
                                                        });
                                                    });
                                                if let Some((donor_row, donor_lbl)) = picked_donor
                                                    && copy_category_sizes(&mut panel.category_bytes, fam_row, donor_row) {
                                                        panel.status = format!("Copied family size values from {donor_lbl} (save to mod to apply)");
                                                        panel.status_bad = false;
                                                    }
                                                if category_row_dirty(&panel.category_bytes, &panel.category_original, fam_row)
                                                    && crate::ui::widgets::btn_small(ui, "Revert")
                                                        .on_hover_text("Restore this family's retail size values")
                                                        .clicked()
                                                {
                                                    revert_category_row_sizes(&mut panel.category_bytes, &panel.category_original, fam_row);
                                                }
                                                if let Some(fp) = category_float(&panel.category_bytes, fam_row, 0x74) {
                                                    ui.label(theme::faint_label(format!("footprint {fp:.2}")))
                                                        .on_hover_text("enemy_category.bxon +0x74 (~0.4x model width on small monsters, 3.0 on dragons)");
                                                }
                                            });
                                            egui::CollapsingHeader::new(theme::dim_label("Size values (10 floats)"))
                                                .id_salt(("family_size_vals", fam_row))
                                                .default_open(false)
                                                .show(ui, |ui| {
                                                    egui::Grid::new(("family_size_grid", fam_row))
                                                        .num_columns(2)
                                                        .spacing([12.0, 4.0])
                                                        .show(ui, |ui| {
                                                            for &(off, lbl, tip) in CATEGORY_SIZE_FIELDS {
                                                                ui.label(theme::dim_label(lbl))
                                                                    .on_hover_text(format!("enemy_category.bxon {tip}"));
                                                                let mut v = category_float(&panel.category_bytes, fam_row, off).unwrap_or(0.0);
                                                                if ui
                                                                    .add(
                                                                        egui::DragValue::new(&mut v)
                                                                            .range(-1000.0..=1000.0)
                                                                            .speed(0.05)
                                                                            .max_decimals(2),
                                                                    )
                                                                    .on_hover_text(format!("Offset {tip}"))
                                                                    .changed()
                                                                    && v.is_finite()
                                                                {
                                                                    set_category_float(&mut panel.category_bytes, fam_row, off, v);
                                                                }
                                                                ui.end_row();
                                                            }
                                                        });
                                                });
                                        });
                                        ui.end_row();
                                    }
                                }

                                for (lbl, tip, f_opt) in &anchor_offsets {
                                    let Some(f) = f_opt else { continue };
                                    let mut val = panel.battle.as_ref().map(|b| float_val(b, row, f)).unwrap_or(0.0);
                                    ui.label(theme::dim_label(*lbl)).on_hover_text(*tip);
                                    ui.horizontal(|ui| {
                                        if ui.add(egui::DragValue::new(&mut val).range(-1000.0..=1000.0).speed(0.05).max_decimals(2)).changed() {
                                            set_float(panel, DocKind::Battle, row, f, val);
                                        }
                                        revert_btn(ui, panel, DocKind::Battle, row, f, 18.0);
                                    });
                                    ui.end_row();
                                }

                                // attach bones (enemy_battle +36/+52/+68/+84/+100 are bone NAMES of the battle model): a new rig needs
                                // names that exist in it. The list offers the names monsters of the same model family use.
                                let keys = ["head_bone", "root_bone", "body_bone", "focus_bone", "hit_bone"];
                                for (k, (lbl, val)) in bone_names.into_iter().enumerate() {
                                    if val.is_empty() {
                                        continue;
                                    }
                                    let Some(f) = panel.battle.as_ref().and_then(|b| field_by(b, keys[k])) else { continue };
                                    let options = family_bone_names(panel, row, &f);
                                    ui.label(theme::dim_label(lbl)).on_hover_text(
                                        "A bone of the battle model that effects, the target marker or the camera attach to. With a new model it must name a bone that exists in it, e.g. head / body / FocusPoint.",
                                    );
                                    let mut pick: Option<String> = None;
                                    ui.horizontal(|ui| {
                                        egui::ComboBox::from_id_salt(("bone_pick", k)).selected_text(theme::mono(&val)).width(150.0).show_ui(ui, |ui| {
                                            for o in &options {
                                                if ui.selectable_label(*o == val, o.as_str()).clicked() {
                                                    pick = Some(o.clone());
                                                }
                                            }
                                        });
                                        let id = ui.make_persistent_id(("bone_text", k, row));
                                        let mut text: String = ui.data_mut(|d| d.get_temp(id).unwrap_or_default());
                                        let resp = ui.add(egui::TextEdit::singleline(&mut text).hint_text("other bone").desired_width(90.0));
                                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !text.trim().is_empty() {
                                            pick = Some(text.trim().to_string());
                                            text.clear();
                                        }
                                        ui.data_mut(|d| d.insert_temp(id, text));
                                    });
                                    if let Some(name) = pick.filter(|n| *n != val) {
                                        set_text(panel, DocKind::Battle, row, &f, &name);
                                    }
                                    ui.end_row();
                                }
                                // battle aura (+0xDE / +0xE0 / +0x103): the post-game rows' purple aura, emulator-proven as a set
                                if let Some((f1, f2, f3)) = panel.battle.as_ref().and_then(|b| Some((field_by(b, "aura_1")?, field_by(b, "aura_2")?, field_by(b, "aura_3")?))) {
                                    let vals = panel.battle.as_ref().map(|b| (int_val(b, row, &f1), int_val(b, row, &f2), int_val(b, row, &f3))).unwrap_or((0, 100, 0));
                                    let mut on = vals.0 != 0 || vals.2 != 0;
                                    ui.label(theme::dim_label("Battle aura")).on_hover_text(
                                        "The purple aura of the post-game strong monsters: 30 / 130 / 25 at +0xDE / +0xE0 / +0x103 (off: 0 / 100 / 0).",
                                    );
                                    ui.horizontal(|ui| {
                                        if ui.checkbox(&mut on, "purple aura").changed() {
                                            let (a, b, c) = if on { (30, 130, 25) } else { (0, 100, 0) };
                                            set_int(panel, DocKind::Battle, row, &f1, a);
                                            set_int(panel, DocKind::Battle, row, &f2, b);
                                            set_int(panel, DocKind::Battle, row, &f3, c);
                                        }
                                        ui.label(theme::faint_label(format!("{} / {} / {}", vals.0, vals.1, vals.2)));
                                    });
                                    ui.end_row();
                                }
                            });
                        });
                    });
            });
        });

    // -- New Monster Creator Modal -------------------------------------------
    if app.panels.monsters.new_dialog.open {
        let mut open = true;
        let mut create_now = false;
        crate::ui::window::AppWindow::modal("monsters_new", "Create new monster")
            .width(450.0)
            .show(ui.ctx(), &mut open, |ui| {
                let panel = &mut app.panels.monsters;
                let free = panel.placeholder_rows().len();
                let unsaved = panel.modified_cells() > 0;
                ui.label(theme::faint_label("Copies identity, stats, drops, resistances and AI from the template."));
                ui.add_space(6.0);
                ui.label(theme::dim_label("Where it goes"));
                ui.radio_value(&mut panel.new_dialog.as_new_row, true, "New row \u{2014} nothing existing changes")
                    .on_hover_text("Adds a row after the game's monsters, with its own id, in all five monster tables and raises the monster count in code.bin (tools/table_extend.py). It has no monster-book entry and no kill count.");
                ui.add_enabled_ui(free > 0, |ui| {
                    ui.radio_value(&mut panel.new_dialog.as_new_row, false, format!("Unused placeholder slot  ({free} left)"))
                        .on_hover_text("Takes over one of the game's empty placeholder rows. No code change.")
                        .on_disabled_hover_text("No unused placeholder slots left");
                });
                if panel.new_dialog.as_new_row {
                    ui.label(theme::faint_label("New monsters fight, drop and give experience like any other, but have no monster-book entry."));
                    if unsaved {
                        ui.label(egui::RichText::new("Save to mod first: a new row reloads the monster tables.").color(theme::WARN).size(12.0));
                    }
                }
                ui.add_space(6.0);
                let tpl_label = panel
                    .base
                    .as_ref()
                    .map(|d| format!("#{} — {}", panel.new_dialog.template_row, clean_name(&d.label(panel.new_dialog.template_row))))
                    .unwrap_or_default();
                egui::Grid::new("new_monster_grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label(theme::dim_label("Template"));
                    ui.label(egui::RichText::new(tpl_label).strong());
                    ui.end_row();

                    ui.label(theme::dim_label("Name"));
                    ui.add(egui::TextEdit::singleline(&mut panel.new_dialog.name).desired_width(280.0));
                    ui.end_row();

                    ui.label(theme::dim_label("Level"));
                    ui.add(egui::Slider::new(&mut panel.new_dialog.level, 0..=99));
                    ui.end_row();

                    ui.label(theme::dim_label("Rarefied %"));
                    ui.add(egui::DragValue::new(&mut panel.new_dialog.scale).range(0.0..=100.0).speed(0.05).max_decimals(2).suffix("%"));
                    ui.end_row();

                    ui.label(theme::dim_label("HP"));
                    ui.add(egui::DragValue::new(&mut panel.new_dialog.hp).range(1..=65535));
                    ui.end_row();

                    ui.label(theme::dim_label("EXP"));
                    ui.add(egui::DragValue::new(&mut panel.new_dialog.exp).range(0..=9_999_999));
                    ui.end_row();

                    ui.label(theme::dim_label("Gold"));
                    ui.add(egui::DragValue::new(&mut panel.new_dialog.gold).range(0..=65535));
                    ui.end_row();
                });
                if let Some(err) = &panel.new_dialog.error {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(err).color(theme::ERR).size(12.0));
                }
                ui.add_space(8.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let room = if panel.new_dialog.as_new_row { !unsaved } else { free > 0 };
                    let tip = if panel.new_dialog.as_new_row {
                        "Writes the new row into mod/romfs and mod/code/code.bin now; the level and stats you set are then edits to Save to mod"
                    } else {
                        "Fills the placeholder row; click Save to mod afterwards"
                    };
                    if ui
                        .add_enabled(!panel.new_dialog.name.trim().is_empty() && room, theme::filled_button("Create Monster", theme::ACCENT))
                        .on_hover_text(tip)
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
            app.panels.monsters.new_dialog.open = false;
        }
        if create_now {
            let panel = &mut app.panels.monsters;
            let tpl = panel.new_dialog.template_row;
            let name = panel.new_dialog.name.clone();
            let level = panel.new_dialog.level as i64;
            let scale = panel.new_dialog.scale;
            let hp = panel.new_dialog.hp as i64;
            let exp = panel.new_dialog.exp as i64;
            let gold = panel.new_dialog.gold as i64;
            if panel.new_dialog.as_new_row {
                // a NEW row: grows all five monster tables in mod/ and patches code.bin
                // (dqxi_formats::table_extend); reopen them
                match dqxi_formats::table_extend::editor_add_monster(&dirs.root, tpl, name.trim()) {
                    Ok(rep) => {
                        let dest = rep
                            .get("monster_row")
                            .and_then(dqxi_formats::json::Py::as_int)
                            .unwrap_or(0) as usize;
                        crate::data::new_ids::invalidate();
                        panel.tried_load = false;
                        panel.ensure_loaded(&dirs);
                        if let Some(base) = panel.base.as_mut() {
                            for (k, val) in [("level", Value::Int(level)), ("scale", Value::Float(scale))] {
                                if let Some(f) = field_by(base, k) {
                                    let _ = base.set(dest, &f, &val);
                                }
                            }
                        }
                        if let Some(battle) = panel.battle.as_mut().filter(|b| dest < b.row_count()) {
                            for (k, val) in [("hp", hp), ("exp", exp), ("gold", gold)] {
                                if let Some(f) = field_by(battle, k) {
                                    let _ = battle.set(dest, &f, &Value::Int(val));
                                }
                            }
                        }
                        panel.record(EditTarget::Multi { base: true, battle: true, action: false });
                        panel.query.clear();
                        panel.family_filter = None;
                        panel.show_placeholders = false;
                        panel.only_custom = false;
                        panel.only_modified = false;
                        panel.selected = dest;
                        panel.scroll_to_selected = true;
                        panel.draft_for = None;
                        panel.filter_dirty = true;
                        panel.new_dialog.open = false;
                        panel.status = format!("Added \"{name}\" as new monster #{dest} to the mod \u{2014} click Save to mod to keep its level and stats");
                        panel.status_bad = false;
                    }
                    Err(e) => panel.new_dialog.error = Some(e),
                }
            } else if let Some(dest) = panel.placeholder_rows().first().copied() {
                let mut err: Option<String> = None;
                if let Some(base) = panel.base.as_mut() {
                    if let Err(e) = base.copy_row_into(tpl, dest) {
                        err = Some(e);
                    } else {
                        if let Some(f) = field_by(base, "name") {
                            let _ = base.set(dest, &f, &Value::Text(format!("\u{e008}{name}")));
                        }
                        if let Some(f) = field_by(base, "level") {
                            let _ = base.set(dest, &f, &Value::Int(level));
                        }
                        if let Some(f) = field_by(base, "scale") {
                            let _ = base.set(dest, &f, &Value::Float(scale));
                        }
                    }
                }
                if err.is_none() {
                    let mut cloned_battle = false;
                    if let Some(battle) = panel.battle.as_mut()
                        && tpl < battle.row_count() && dest < battle.row_count()
                            && battle.copy_row_into(tpl, dest).is_ok() {
                                cloned_battle = true;
                                for (k, val) in [("hp", hp), ("exp", exp), ("gold", gold)] {
                                    if let Some(f) = field_by(battle, k) {
                                        let _ = battle.set(dest, &f, &Value::Int(val));
                                    }
                                }
                            }
                    let mut cloned_action = false;
                    let dest_pool_len = panel.action_pools.get(dest).map(|p| p.len()).unwrap_or(0);
                    if let Some(action) = panel.battle_action.as_mut()
                        && tpl < action.row_count() && dest < action.row_count() && action.copy_row_into(tpl, dest).is_ok() {
                            cloned_action = true;
                            for p in 0..monster_ai::BLOCKS {
                                for s in 0..6 {
                                    let f = phase_field(p, s, "slot", 0.0, 255.0);
                                    let v = int_val(action, dest, &f);
                                    if v != 0 && (dest_pool_len == 0 || v < 0 || v as usize >= dest_pool_len) {
                                        let _ = action.set(dest, &f, &Value::Int(0));
                                    }
                                }
                            }
                        }
                    panel.record(EditTarget::Multi {
                        base: true,
                        battle: cloned_battle,
                        action: cloned_action,
                    });
                    panel.show_placeholders = false;
                    panel.selected = dest;
                    panel.scroll_to_selected = true;
                    panel.draft_for = None;
                    panel.filter_dirty = true;
                    panel.new_dialog.open = false;
                    panel.status = format!("Created \"{name}\" (Enemy #{dest}) — click Save to mod when ready");
                    panel.status_bad = false;
                } else {
                    panel.new_dialog.error = err;
                }
            }
        }
    }

    // -- Delete Custom Monster Confirmation Modal ----------------------------
    if app.panels.monsters.delete_dialog.open {
        let mut open = true;
        let mut confirm_delete = false;
        crate::ui::window::AppWindow::modal("monsters_delete", "Delete custom monster")
            .width(460.0)
            .show(ui.ctx(), &mut open, |ui| {
                let panel = &mut app.panels.monsters;
                let row = panel.delete_dialog.row;
                let name = panel.delete_dialog.name.clone();
                let total_rows = panel.base.as_ref().map(|d| d.row_count()).unwrap_or(0);
                let unsaved = panel.modified_cells() > 0;
                let retail_n = dqxi_formats::table_extend::RETAIL_MONSTER_COUNT;

                ui.label(
                    egui::RichText::new(format!("Delete \"{name}\" (Enemy #{row})?"))
                        .size(14.0)
                        .strong()
                        .color(theme::TEXT),
                );
                ui.add_space(6.0);

                let detail = if row < retail_n {
                    format!(
                        "This monster uses retail placeholder slot #{row}. Deleting it will restore slot #{row} in all five monster tables back to its retail unused placeholder state."
                    )
                } else if row + 1 == total_rows {
                    let next_count = total_rows.saturating_sub(1);
                    if next_count == retail_n {
                        format!(
                            "Removes row #{row} from all five monster tables, restores the retail monster count ({retail_n}) in mod/code/code.bin, and removes the kill-counter guard."
                        )
                    } else {
                        format!(
                            "Removes row #{row} from all five monster tables and updates mod/code/code.bin to {next_count} monsters (any empty trailing custom slots right before it will also be trimmed)."
                        )
                    }
                } else {
                    format!(
                        "Higher custom monsters (#{} and up) still exist, so row #{row} will be cleared into an empty reusable slot without shifting their IDs. Once higher custom monsters are deleted, trailing empty slots shrink away automatically.",
                        row + 1
                    )
                };
                ui.label(egui::RichText::new(detail).color(theme::TEXT_DIM).size(12.0));

                if unsaved {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new("Save or revert unsaved monster edits first: deleting reloads the monster tables.")
                            .color(theme::WARN)
                            .size(12.0),
                    );
                }
                if let Some(err) = &panel.delete_dialog.error {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(err).color(theme::ERR).size(12.0));
                }

                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(!unsaved, theme::danger_button("Delete Monster"))
                        .on_hover_text("Immediately updates the mod's monster tables and code.bin")
                        .clicked()
                    {
                        confirm_delete = true;
                    }
                    if crate::ui::widgets::btn(ui, "Cancel").clicked() {
                        panel.delete_dialog.open = false;
                    }
                });
            });
        if !open {
            app.panels.monsters.delete_dialog.open = false;
        }
        if confirm_delete {
            let panel = &mut app.panels.monsters;
            let row = panel.delete_dialog.row;
            let name = panel.delete_dialog.name.clone();
            match dqxi_formats::table_extend::editor_delete_monster(&dirs.root, row) {
                Ok(rep) => {
                    let mode = rep
                        .get("mode")
                        .and_then(dqxi_formats::json::Py::as_str)
                        .unwrap_or("truncated")
                        .to_string();
                    let new_rows = rep
                        .get("monster_rows")
                        .and_then(dqxi_formats::json::Py::as_int)
                        .unwrap_or(0);
                    let trimmed = rep
                        .get("trimmed_extra")
                        .and_then(dqxi_formats::json::Py::as_int)
                        .unwrap_or(0);
                    crate::data::new_ids::invalidate();
                    panel.tried_load = false;
                    panel.ensure_loaded(&dirs);
                    panel.undo_log.clear();
                    panel.redo_log.clear();
                    panel.draft_for = None;
                    if panel.only_custom && panel.custom_monster_count() == 0 {
                        panel.only_custom = false;
                    }
                    panel.filter_dirty = true;
                    panel.rebuild_rows();
                    panel.selected = panel
                        .rows
                        .iter()
                        .copied()
                        .find(|&r| r >= row)
                        .or_else(|| panel.rows.last().copied())
                        .unwrap_or(3);
                    panel.scroll_to_selected = true;
                    panel.delete_dialog.open = false;
                    panel.status = match mode.as_str() {
                        "truncated" if trimmed > 0 => format!(
                            "Deleted \"{name}\" (#{row}) and {trimmed} trailing empty slot(s) \u{2014} tables now have {new_rows} monsters"
                        ),
                        "truncated" => format!(
                            "Deleted \"{name}\" (#{row}) \u{2014} tables now have {new_rows} monsters"
                        ),
                        "cleared" => format!(
                            "Deleted \"{name}\" (#{row}) \u{2014} slot cleared without shifting higher custom IDs"
                        ),
                        _ => format!("Deleted \"{name}\" \u{2014} restored placeholder slot #{row} to retail"),
                    };
                    panel.status_bad = false;
                }
                Err(e) => {
                    panel.delete_dialog.error = Some(e);
                }
            }
        }
    }

    if app.panels.monsters.import_dialog.open {
        app.panels.monsters.ensure_import_family_choices();
        let panel = &mut app.panels.monsters;
        let choices = panel.import_family_choices.as_deref().unwrap_or(&[]);
        monster_import::show_dialog(ui, &dirs.root, &mut panel.import_dialog, choices, &panel.category_model_bases);
    }

    if let Some(tbl) = open_raw {
        app.open_tables(tbl);
    }
    if let Some(code) = jump_model {
        app.open_model(&code);
    }
}

fn stat_cell(ui: &mut egui::Ui, panel: &mut MonstersPanel, row: usize, label: &str, key: &str, max: i64, tip: &str) {
    let Some(f) = panel.battle.as_ref().and_then(|b| field_by(b, key)) else {
        ui.label("");
        ui.label("");
        return;
    };
    let mut val = panel.battle.as_ref().map(|b| int_val(b, row, &f)).unwrap_or(0);
    let dirty = panel.battle.as_ref().is_some_and(|b| b.is_dirty(row, &f));
    ui.label(theme::dim_label(label)).on_hover_text(tip);
    ui.horizontal(|ui| {
        if dirty {
            ui.visuals_mut().override_text_color = Some(theme::ACCENT);
        }
        let speed = if max > 100_000 { 25.0 } else { 1.0 };
        if ui
            .add_sized([88.0, 20.0], egui::DragValue::new(&mut val).range(0..=max).speed(speed))
            .on_hover_text(tip)
            .changed()
        {
            set_int(panel, DocKind::Battle, row, &f, val);
        }
        revert_btn(ui, panel, DocKind::Battle, row, &f, 18.0);
    });
}

fn drop_row_ui(ui: &mut egui::Ui, ctx: &egui::Context, root: &Path, panel: &mut MonstersPanel, row: usize, is_rare: bool) {
    let (title, item_key, rate_key) = if is_rare {
        ("Rare Drop", "drop_rare", "drop_rare_rate")
    } else {
        ("Common Drop", "drop_common", "drop_common_rate")
    };
    let (f_item, f_rate) = panel
        .battle
        .as_ref()
        .map(|b| (field_by(b, item_key), field_by(b, rate_key)))
        .unwrap_or((None, None));
    let Some(f_item) = f_item else { return };

    let cur_id = panel.battle.as_ref().map(|b| int_val(b, row, &f_item)).unwrap_or(ITEM_NONE as i64).clamp(0, 65535) as u16;
    let item_meta = panel.drop_item(cur_id).map(|it| (it.label.clone(), it.icon.clone()));
    let (selected_text, icon_stem) = match item_meta {
        Some((lbl, icon)) => (lbl, icon),
        None if cur_id == ITEM_NONE => ("Nothing".into(), String::new()),
        None => ("Unknown item".to_string(), String::new()),
    };

    ui.label(theme::dim_label(title));

    // Item icon + searchable item picker
    ui.horizontal(|ui| {
        let tex = panel.item_icon_tex(ctx, root, &icon_stem);
        draw_thumb(ui, tex.as_ref(), 24.0);

        let mut search = if is_rare {
            panel.drop_rare_search.clone()
        } else {
            panel.drop_common_search.clone()
        };
        let mut chosen_item: Option<u16> = None;
        let open_id = ui.make_persistent_id(("mob_drop_open", is_rare, row));
        let was_open: bool = ui.data_mut(|d| d.get_temp(open_id).unwrap_or(false));
        let mut is_open = false;

        egui::ComboBox::from_id_salt(("mob_drop_pick", is_rare, row))
            .selected_text(selected_text)
            .width(240.0)
            .height(340.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                is_open = true;
                let search_resp = ui.add(
                    egui::TextEdit::singleline(&mut search)
                        .hint_text("Search item name\u{2026}")
                        .desired_width(220.0),
                );
                if !was_open {
                    search_resp.request_focus();
                }
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    ui.close();
                }
                if ui.selectable_label(cur_id == ITEM_NONE, "None (no drop)").clicked() {
                    chosen_item = Some(ITEM_NONE);
                    ui.close();
                }
                ui.separator();
                let needle = search.trim().to_lowercase();
                let hits: Vec<usize> = panel
                    .drop_items
                    .iter()
                    .enumerate()
                    .filter(|(_, it)| {
                        !it.label.trim().is_empty()
                            && (it.upg == 0 || it.row == cur_id || !needle.is_empty())
                            && (needle.is_empty()
                                || it.label.to_lowercase().contains(&needle)
                                || it.cat.to_lowercase().contains(&needle)
                                || it.row.to_string() == needle)
                    })
                    .map(|(i, _)| i)
                    .collect();
                egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show_rows(ui, 22.0, hits.len(), |ui, range| {
                    for idx in range {
                        let it = panel.drop_items[hits[idx]].clone();
                        let row_tex = panel.item_icon_tex(ctx, root, &it.icon);
                        ui.horizontal(|ui| {
                            draw_thumb(ui, row_tex.as_ref(), 18.0);
                            if ui.selectable_label(cur_id == it.row, &it.label).on_hover_text(format!("Item #{}", it.row)).clicked() {
                                chosen_item = Some(it.row);
                                ui.close();
                            }
                        });
                    }
                });
            });

        if was_open && !is_open {
            search.clear();
        }
        ui.data_mut(|d| d.insert_temp(open_id, is_open));

        if is_rare {
            panel.drop_rare_search = search;
        } else {
            panel.drop_common_search = search;
        }
        if let Some(new_id) = chosen_item {
            set_int(panel, DocKind::Battle, row, &f_item, new_id as i64);
        }
        revert_btn(ui, panel, DocKind::Battle, row, &f_item, 18.0);
    });

    // Drop rate tier (0..7)
    ui.horizontal(|ui| {
        if let Some(fr) = f_rate {
            let rate = panel.battle.as_ref().map(|b| int_val(b, row, &fr)).unwrap_or(7).clamp(0, 7) as usize;
            ui.label(theme::faint_label("Rate"))
                .on_hover_text("Drop rate tier from the battle roll table (0 = 1/1 guaranteed, 1..6 = 1/8..1/256, 7 = disabled). Common drops also scale Half-Inch steal chance.");
            let mut picked_rate: Option<i64> = None;
            egui::ComboBox::from_id_salt(("mob_drop_rate", is_rare, row))
                .selected_text(DROP_RATE_LABELS[rate])
                .width(116.0)
                .show_ui(ui, |ui| {
                    for (tier, lbl) in DROP_RATE_LABELS.iter().enumerate() {
                        if ui.selectable_label(rate == tier, *lbl).clicked() {
                            picked_rate = Some(tier as i64);
                        }
                    }
                });
            if let Some(r) = picked_rate {
                set_int(panel, DocKind::Battle, row, &fr, r);
            }
            revert_btn(ui, panel, DocKind::Battle, row, &fr, 18.0);
        }
    });
}

fn small_text(ui: &mut egui::Ui, text: impl Into<String>, color: egui::Color32) -> egui::Response {
    ui.add(egui::Label::new(egui::RichText::new(text.into()).color(color).size(11.5)).wrap())
}

fn phase_name(p: usize) -> String {
    match p {
        monster_ai::OVERRIDE_A => "Other status".into(),
        monster_ai::OVERRIDE_B => "Confused".into(),
        _ => format!("Phase {}", p + 1),
    }
}

/// Skillset & AI card: the decoded battle flow (which phase runs when) and the editor for one phase.
fn ai_card(ui: &mut egui::Ui, panel: &mut MonstersPanel, row: usize) {
    let Some(ba) = panel.battle_action.as_ref() else { return };
    let Some(row_bytes) = ba.row_bytes(row).map(|b| b.to_vec()) else { return };
    let mut phases = active_ai_phases(ba, row);
    phases.extend([monster_ai::OVERRIDE_A, monster_ai::OVERRIDE_B]);
    let dirty_phases: Vec<usize> = phases.iter().copied().filter(|&p| phase_has_dirty(ba, row, p)).collect();
    let pool = panel.action_pools.get(row).cloned().unwrap_or_default();
    let flow = monster_ai::analyze(&row_bytes, &phases, &pool, &panel.skill_infos, &panel.ai_weights);
    let rules = monster_ai::row_rules(&row_bytes);
    if !phases.contains(&panel.ai_phase) {
        panel.ai_phase = 0;
    }
    let normal = flow.iter().filter(|f| f.phase < monster_ai::PHASES).count();

    egui::CollapsingHeader::new(egui::RichText::new("How this monster picks an action").color(theme::INFO).size(12.0))
        .id_salt("mob_ai_howto")
        .default_open(false)
        .show(ui, |ui| {
            let hops = if rules.max_hops > 1 { format!("up to {} times", rules.max_hops) } else { "once".into() };
            for line in [
                "\u{2022} Before each action the boxes are checked top to bottom; the first one whose condition is true decides what the monster does.".to_string(),
                "\u{2022} Inside a box, the % shows how often each skill is picked.".into(),
                format!("\u{2022} \u{201c}Switch to P\u{2026}\u{201d} entries don't act: the monster jumps to that phase and picks from there instead ({hops} per action)."),
                "\u{2022} White conditions are certain; grey ones are only partly understood (hover for details).".into(),
            ] {
                small_text(ui, line, theme::TEXT_DIM);
                ui.add_space(2.0);
            }
            let mut extra = Vec::new();
            if rules.reset_on_switch {
                extra.push("switching phase restarts the in-order slot cycles");
            }
            if rules.reset_on_cond {
                extra.push("a condition change restarts the in-order slot cycles");
            }
            if !extra.is_empty() {
                small_text(ui, format!("This monster: {}.", extra.join("; ")), theme::TEXT_DIM);
            }
        });
    ui.add_space(4.0);

    let mut picked: Option<usize> = None;
    ui.label(theme::faint_label(if normal > 1 { "BATTLE FLOW \u{b7} checked top to bottom, the first true condition wins \u{b7} click a phase to edit it" } else { "BATTLE FLOW" }));
    ui.add_space(4.0);
    // groups: a condition leader (Default/Priority) plus the phases that share its condition
    let normal_phases: Vec<&monster_ai::FlowPhase> = flow.iter().filter(|f| f.phase < monster_ai::PHASES).collect();
    let mut groups: Vec<(usize, Vec<&monster_ai::FlowPhase>)> = Vec::new();
    let mut unused: Vec<&monster_ai::FlowPhase> = Vec::new();
    for fp in &normal_phases {
        match fp.entry {
            Entry::Default | Entry::Priority(_) => groups.push((fp.phase, vec![*fp])),
            Entry::Unreachable => unused.push(*fp),
            _ => {}
        }
    }
    let mut orphans: Vec<&monster_ai::FlowPhase> = Vec::new();
    for fp in &normal_phases {
        if !matches!(fp.entry, Entry::Group(_) | Entry::SwitchOnly) {
            continue;
        }
        match groups.iter_mut().find(|(l, _)| monster_ai::cond_pair(&row_bytes, *l) == fp.cond) {
            Some((_, members)) => members.push(*fp),
            None => orphans.push(*fp),
        }
    }
    let overrides: Vec<&monster_ai::FlowPhase> = flow.iter().filter(|f| f.phase >= monster_ai::PHASES).collect();
    {
        let ctx = FlowCtx { panel, row, row_bytes: &row_bytes, selected: panel.ai_phase, dirty: &dirty_phases };
        for (_, members) in &groups {
            if let Some(p) = flow_group(ui, &ctx, members, GroupKind::Condition) {
                picked = Some(p);
            }
            ui.add_space(4.0);
        }
        if !orphans.is_empty() {
            if let Some(p) = flow_group(ui, &ctx, &orphans, GroupKind::Condition) {
                picked = Some(p);
            }
            ui.add_space(4.0);
        }
        if !unused.is_empty() {
            egui::CollapsingHeader::new(theme::faint_label(format!("Unused phases ({})", unused.len())))
                .id_salt(("mob_ai_unused", row))
                .show(ui, |ui| {
                    small_text(ui, "No condition selects these and no switch skill leads here, so the game never runs them.", theme::TEXT_FAINT);
                    if let Some(p) = flow_group(ui, &ctx, &unused, GroupKind::Plain) {
                        picked = Some(p);
                    }
                });
        }
        let summary: Vec<String> = overrides
            .iter()
            .map(|f| format!("{}: {}", if f.phase == monster_ai::OVERRIDE_B { "confused" } else { "other status" }, uses_text(&ctx, f)))
            .collect();
        egui::CollapsingHeader::new(theme::faint_label(format!("Status effects \u{b7} {}", summary.join("  |  "))))
            .id_salt(("mob_ai_overrides", row))
            .show(ui, |ui| {
                small_text(
                    ui,
                    "Every monster has these two extra blocks. The game uses them instead of the phases above while the monster is confused, or has one other status the game tracks (not identified yet). Almost all monsters just attack or do nothing here.",
                    theme::TEXT_FAINT,
                );
                if let Some(p) = flow_group(ui, &ctx, &overrides, GroupKind::Plain) {
                    picked = Some(p);
                }
            });
    }
    if let Some(p) = picked {
        panel.ai_phase = p;
    }
    let phase = panel.ai_phase;

    // -- editor for the selected phase ------------------------------------------
    ui.add_space(6.0);
    ui.separator();
    let (ct, cp) = monster_ai::cond_pair(&row_bytes, phase);
    let when = match phase {
        monster_ai::OVERRIDE_A => "while under the other status".to_string(),
        monster_ai::OVERRIDE_B => "while confused".to_string(),
        _ => monster_ai::describe_cond(ct, cp).short,
    };
    ui.label(theme::faint_label(format!("EDIT {} \u{b7} {when}", phase_name(phase).to_uppercase())));
    ui.add_space(4.0);

    let f_min = phase_field(phase, 7, "actions_min", 1.0, 8.0);
    let f_max = phase_field(phase, 8, "actions_max", 1.0, 8.0);
    let f_chance = phase_field(phase, 9, "multi_action_chance", 0.0, 100.0);
    let f_ai = phase_field(phase, 6, "ai_prob_table", 0.0, 11.0);

    let val = |f: &Field| panel.battle_action.as_ref().map(|a| int_val(a, row, f)).unwrap_or(1);
    let (usual, other, usual_pct) = (val(&f_min), val(&f_max), val(&f_chance));
    egui::Grid::new("monster_ai_head_grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
        ui.label(theme::dim_label("Actions per turn"));
        ui.horizontal(|ui| {
            let varies = usual != other;
            let mut v = usual;
            if ui.add(egui::DragValue::new(&mut v).range(1..=8)).changed() {
                set_int(panel, DocKind::Action, row, &f_min, v);
                if !varies {
                    set_int(panel, DocKind::Action, row, &f_max, v);
                }
            }
            let mut sometimes = varies;
            if ui.checkbox(&mut sometimes, "sometimes").on_hover_text("Let the monster take a different number of actions on some turns").changed() {
                if sometimes {
                    set_int(panel, DocKind::Action, row, &f_max, (usual + 1).min(8));
                    set_int(panel, DocKind::Action, row, &f_chance, 50);
                } else {
                    set_int(panel, DocKind::Action, row, &f_max, usual);
                    set_int(panel, DocKind::Action, row, &f_chance, 100);
                }
            }
            if varies {
                let mut o = other;
                if ui.add(egui::DragValue::new(&mut o).range(1..=8)).changed() {
                    set_int(panel, DocKind::Action, row, &f_max, o);
                }
                ui.label(theme::faint_label("on"));
                let mut pct = 100 - usual_pct.clamp(0, 100);
                if ui.add(egui::DragValue::new(&mut pct).range(0..=100).suffix("%")).changed() {
                    set_int(panel, DocKind::Action, row, &f_chance, 100 - pct);
                }
                ui.label(theme::faint_label("of turns"));
            }
            revert_btn(ui, panel, DocKind::Action, row, &f_min, 18.0);
            revert_btn(ui, panel, DocKind::Action, row, &f_max, 18.0);
            revert_btn(ui, panel, DocKind::Action, row, &f_chance, 18.0);
        });
        ui.end_row();

        let ai_cur = panel.battle_action.as_ref().map(|a| int_val(a, row, &f_ai).clamp(0, 11) as u8).unwrap_or(0);
        ui.label(theme::dim_label("Picks skills"));
        ui.horizontal(|ui| {
            let mut picked: Option<u8> = None;
            egui::ComboBox::from_id_salt(("mob_ai_tbl", row, phase))
                .selected_text(panel.ai_pattern_label(ai_cur))
                .width(260.0)
                .show_ui(ui, |ui| {
                    for idx in 0..12u8 {
                        if idx == 11 && ai_cur != 11 {
                            continue; // same behaviour as 10
                        }
                        if ui.selectable_label(ai_cur == idx, panel.ai_pattern_label(idx)).clicked() {
                            picked = Some(idx);
                        }
                    }
                });
            if let Some(v) = picked {
                set_int(panel, DocKind::Action, row, &f_ai, v as i64);
            }
            revert_btn(ui, panel, DocKind::Action, row, &f_ai, 18.0);
        });
        ui.end_row();
    });

    let ai_cur = panel.battle_action.as_ref().map(|a| int_val(a, row, &f_ai).clamp(0, 11) as u8).unwrap_or(0);
    ui.add_space(8.0);
    ui.label(theme::faint_label("SKILL SLOTS"));
    ui.add_space(4.0);
    egui::Grid::new("mob_ai_slots_grid").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
        for slot_idx in 0..6 {
            action_slot_cell(ui, panel, row, phase, slot_idx, ai_cur);
            if slot_idx % 2 == 1 {
                ui.end_row();
            }
        }
    });

    if pool.len() == 1 && panel.skill_name(pool[0]).eq_ignore_ascii_case("do nothing") {
        ui.add_space(4.0);
        small_text(ui, "Targetable boss part \u{2014} it can only Do Nothing; the main boss body does the attacking.", theme::TEXT_DIM);
    }
    if !pool.is_empty() {
        // which phases use each pool entry
        let mut used_by: Vec<Vec<usize>> = vec![Vec::new(); pool.len()];
        for &p in &phases {
            for s in 0..6 {
                let idx = row_bytes.get(p * monster_ai::STRIDE + s).copied().unwrap_or(0) as usize;
                if idx < pool.len() && !used_by[idx].contains(&p) {
                    used_by[idx].push(p);
                }
            }
        }
        // one row per distinct skill; switch entries summarised in one line
        let mut skills: Vec<(u16, Vec<usize>, Vec<usize>)> = Vec::new();
        let mut switches: Vec<(usize, u8)> = Vec::new();
        for (idx, &sk) in pool.iter().enumerate() {
            if let Some(t) = panel.skill_infos.get(sk as usize).and_then(|i| i.switch_to) {
                switches.push((idx, t));
                continue;
            }
            match skills.iter_mut().find(|(k, _, _)| *k == sk) {
                Some((_, idxs, users)) => {
                    idxs.push(idx);
                    for &u in &used_by[idx] {
                        if !users.contains(&u) {
                            users.push(u);
                        }
                    }
                }
                None => skills.push((sk, vec![idx], used_by[idx].clone())),
            }
        }
        let phase_list = |ps: &[usize]| -> String {
            let mut v: Vec<usize> = ps.to_vec();
            v.sort();
            if v.is_empty() {
                return "unused".into();
            }
            v.iter()
                .map(|&p| match p {
                    monster_ai::OVERRIDE_A => "other status".to_string(),
                    monster_ai::OVERRIDE_B => "confused".to_string(),
                    p => format!("Phase {}", p + 1),
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        ui.add_space(8.0);
        let head = format!(
            "ACTION POOL \u{b7} {} skills{}",
            skills.len(),
            if switches.is_empty() { String::new() } else { format!(" + {} switch {}", switches.len(), if switches.len() == 1 { "entry" } else { "entries" }) }
        );
        egui::CollapsingHeader::new(theme::faint_label(head))
            .id_salt(("mob_ai_pool", row))
            .default_open(skills.len() <= 12)
            .show(ui, |ui| {
small_text(ui, "Everything this monster can do. The skill slots above pick from this list.", theme::TEXT_FAINT);
                ui.add_space(3.0);
                egui::Grid::new(("mob_ai_pool_grid", row)).num_columns(3).spacing([16.0, 3.0]).striped(true).show(ui, |ui| {
                    ui.label(theme::faint_label("Skill"));
                    ui.label(theme::faint_label("Copies"));
                    ui.label(theme::faint_label("Used in"));
                    ui.end_row();
                    for (sk, idxs, users) in &skills {
                        let named = panel.skill_infos.get(*sk as usize).is_some_and(|i| i.named);
                        let col = if users.is_empty() {
                            theme::TEXT_FAINT
                        } else if named {
                            theme::TEXT
                        } else {
                            theme::TEXT_DIM
                        };
                        ui.label(egui::RichText::new(panel.skill_name(*sk)).color(col).size(11.5)).on_hover_text(panel.skill_tip(*sk));
                        ui.label(theme::faint_label(if idxs.len() > 1 { format!("\u{d7}{}", idxs.len()) } else { String::new() }))
                            .on_hover_text(format!("List entries {}", idxs.iter().map(|i| format!("#{i}")).collect::<Vec<_>>().join(" ")));
                        let hl = users.contains(&phase);
                        ui.label(egui::RichText::new(phase_list(users)).color(if hl { theme::ACCENT } else { theme::TEXT_FAINT }).size(11.0));
                        ui.end_row();
                    }
                });
                if !switches.is_empty() {
                    ui.add_space(4.0);
                    let mut targets: Vec<u8> = switches.iter().map(|s| s.1).collect();
                    targets.sort();
                    targets.dedup();
                    let to: Vec<String> = targets
                        .iter()
                        .map(|t| if *t == monster_ai::RANDOM_PHASE { "a random phase".to_string() } else { format!("Phase {}", *t as usize + 1) })
                        .collect();
                    small_text(
                        ui,
                        format!(
                            "{} to {}. They don't act; they only let slots jump between phases.",
                            if switches.len() == 1 { "1 switch entry leads".to_string() } else { format!("{} switch entries lead", switches.len()) },
                            to.join(", ")
                        ),
                        theme::TEXT_DIM,
                    );
                }
            });
        pool_editor(ui, panel, row, &used_by);
    }
}

/// Byte offset of entry `i` of monster `row`'s action pool (8-byte {count, pointer} per row, 18-byte entries, skill u16 at +0).
fn pool_entry_offset(buf: &[u8], row: usize, i: usize) -> Option<usize> {
    let u32_at = |o: usize| buf.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let table = 0x24 + u32_at(0x24)?;
    let off = table + row * 8;
    let count = u32_at(off)?;
    if i >= count {
        return None;
    }
    let at = (off + 4).wrapping_add(u32_at(off + 4)?) + i * 18;
    (at + 2 <= buf.len()).then_some(at)
}

/// Edit which skill each pool entry is (same-size writes into battlecmn/enemy_action_array, saved with Save to mod).
/// AI phases point at entries by number, so a change applies to every phase listed next to the entry.
fn pool_editor(ui: &mut egui::Ui, panel: &mut MonstersPanel, row: usize, used_by: &[Vec<usize>]) {
    let pool = panel.action_pools.get(row).cloned().unwrap_or_default();
    if pool.is_empty() || panel.pool_bytes.is_empty() {
        return;
    }
    let inactive_count = (0..pool.len())
        .filter(|&i| {
            pool_entry_offset(&panel.pool_bytes, row, i)
                .and_then(|at| panel.pool_bytes.get(at + 14..at + 18))
                .is_some_and(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) == 0)
        })
        .count();
    let header_text = if inactive_count > 0 {
        format!("EDIT POOL ENTRIES  ({inactive_count} inactive)")
    } else {
        "EDIT POOL ENTRIES".to_string()
    };
    egui::CollapsingHeader::new(theme::faint_label(header_text)).id_salt(("mob_pool_edit", row)).default_open(false).show(ui, |ui| {
        small_text(
            ui,
            "Pick a skill by name or ID for each pool entry. AI phases point at entries by number, so changes apply to every phase listed. Saved with Save to mod (battlecmn.pack).",
            theme::TEXT_FAINT,
        );
        if inactive_count > 0 {
            ui.add_space(4.0);
            egui::Frame::new()
                .fill(theme::BG_RAISED)
                .stroke(egui::Stroke::new(1.0, theme::WARN))
                .corner_radius(4.0)
                .inner_margin(egui::Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "{inactive_count} pool {} inactive (bytes +14..+18 are 0 — placeholder monster rows won't use them in battle).",
                                if inactive_count == 1 { "entry is" } else { "entries are" }
                            ))
                            .color(theme::WARN)
                            .size(11.5),
                        );
                        if crate::ui::widgets::btn_small(ui, "Activate all")
                            .on_hover_text("Set bytes +14..+18 to 1 for every inactive entry in this monster's action pool")
                            .clicked()
                        {
                            for i in 0..pool.len() {
                                if let Some(at) = pool_entry_offset(&panel.pool_bytes, row, i)
                                    && at + 18 <= panel.pool_bytes.len()
                                {
                                    let w = u32::from_le_bytes([
                                        panel.pool_bytes[at + 14],
                                        panel.pool_bytes[at + 15],
                                        panel.pool_bytes[at + 16],
                                        panel.pool_bytes[at + 17],
                                    ]);
                                    if w == 0 {
                                        panel.pool_bytes[at + 14..at + 18].copy_from_slice(&1u32.to_le_bytes());
                                    }
                                }
                            }
                        }
                    });
                });
        }
        ui.add_space(4.0);
        let items = panel.skill_pick_items.clone();
        egui::Grid::new(("mob_pool_edit_grid", row)).num_columns(5).spacing([8.0, 4.0]).striped(true).show(ui, |ui| {
            ui.label(theme::faint_label("#"));
            ui.label(theme::faint_label("Skill"));
            ui.label(theme::faint_label("ID"));
            ui.label(theme::faint_label("Active"));
            ui.label(theme::faint_label("Used in"));
            ui.end_row();
            for (i, sk) in pool.iter().enumerate() {
                let Some(at) = pool_entry_offset(&panel.pool_bytes, row, i) else { continue };
                let has_weight = at + 18 <= panel.pool_bytes.len();
                let orig = panel.pool_original.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).unwrap_or(*sk);
                let cur_w = if has_weight {
                    u32::from_le_bytes([
                        panel.pool_bytes[at + 14],
                        panel.pool_bytes[at + 15],
                        panel.pool_bytes[at + 16],
                        panel.pool_bytes[at + 17],
                    ])
                } else {
                    1
                };
                let orig_w = panel
                    .pool_original
                    .get(at + 14..at + 18)
                    .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    .unwrap_or(cur_w);

                ui.label(theme::faint_label(format!("#{i}")));

                let mut v = *sk as i64;
                let cur_name = panel.skill_name(*sk);
                let cur_tip = panel.skill_tip(*sk);
                let salt = format!("mob_pool_{row}_{i}");
                let mut changed = super::editor::level_events::search_pick_for(ui, &salt, format!("{cur_name}  #{sk}"), 200.0, &items, &mut v);

                let id_resp = ui
                    .add(egui::DragValue::new(&mut v).range(0..=65534).speed(0.3).prefix("#"))
                    .on_hover_text(&cur_tip);
                if id_resp.changed() {
                    changed = true;
                }

                let mut active = cur_w != 0;
                if has_weight {
                    let cb = ui.checkbox(&mut active, "").on_hover_text(format!(
                        "Entry weight/active flag (+14..+18 = {cur_w}). Placeholder rows have 0 and never fire until set to 1."
                    ));
                    if cb.changed() {
                        let nw: u32 = if active { orig_w.max(1) } else { 0 };
                        panel.pool_bytes[at + 14..at + 18].copy_from_slice(&nw.to_le_bytes());
                    }
                } else {
                    ui.label(theme::faint_label("\u{2014}"));
                }

                if changed {
                    let nv = v.clamp(0, 65534) as u16;
                    panel.pool_bytes[at..at + 2].copy_from_slice(&nv.to_le_bytes());
                    if let Some(p) = panel.action_pools.get_mut(row).and_then(|p| p.get_mut(i)) {
                        *p = nv;
                    }
                    // Editing a skill on an inactive placeholder slot activates it so it actually triggers in battle
                    if has_weight && cur_w == 0 {
                        panel.pool_bytes[at + 14..at + 18].copy_from_slice(&1u32.to_le_bytes());
                    }
                }

                let dirty_entry = (v as u16) != orig || (has_weight && panel.pool_bytes[at + 14..at + 18] != orig_w.to_le_bytes());
                let users: Vec<String> = used_by.get(i).map(|u| u.iter().map(|p| phase_name(*p)).collect()).unwrap_or_default();
                ui.horizontal(|ui| {
                    let lbl_col = if dirty_entry { theme::ACCENT } else { theme::TEXT_FAINT };
                    ui.label(egui::RichText::new(if users.is_empty() { "unused".to_string() } else { users.join(", ") }).color(lbl_col).size(11.0));
                    if dirty_entry && crate::ui::widgets::btn_small(ui, "reset").clicked() {
                        panel.pool_bytes[at..at + 2].copy_from_slice(&orig.to_le_bytes());
                        if has_weight {
                            panel.pool_bytes[at + 14..at + 18].copy_from_slice(&orig_w.to_le_bytes());
                        }
                        if let Some(p) = panel.action_pools.get_mut(row).and_then(|p| p.get_mut(i)) {
                            *p = orig;
                        }
                    }
                });
                ui.end_row();
            }
        });
    });
}

struct FlowCtx<'a> {
    panel: &'a MonstersPanel,
    row: usize,
    row_bytes: &'a [u8],
    selected: usize,
    dirty: &'a [usize],
}

#[derive(Clone, Copy, PartialEq)]
enum GroupKind {
    /// a condition group with its header
    Condition,
    /// just the phase rows
    Plain,
}

fn skill_short(ctx: &FlowCtx, sk: u16) -> (String, egui::Color32) {
    let info = ctx.panel.skill_infos.get(sk as usize);
    match info.and_then(|i| i.switch_to) {
        Some(t) if t == monster_ai::RANDOM_PHASE => ("Switch to random phase".into(), theme::ACCENT),
        Some(t) => (format!("Switch to Phase {}", t as usize + 1), theme::ACCENT),
        None => (ctx.panel.skill_name(sk), if info.is_some_and(|i| i.named) { theme::TEXT } else { theme::TEXT_DIM }),
    }
}

/// What a phase does, as (text, color, tooltip) chips: merged shares for random modes, the slot order otherwise.
fn phase_chips(ctx: &FlowCtx, fp: &monster_ai::FlowPhase) -> Vec<(String, egui::Color32, String)> {
    let pool = ctx.panel.action_pools.get(ctx.row).cloned().unwrap_or_default();
    let b = fp.phase * monster_ai::STRIDE;
    let mode = ctx.row_bytes[b + 6];
    let tip = |sk: Option<u16>| sk.map(|s| ctx.panel.skill_tip(s)).unwrap_or_else(|| "Slot points past the end of the action pool.".into());
    if matches!(mode, 7 | 8) {
        // in order: runs of the same skill become "2-5."
        let mut out = Vec::new();
        let mut s = 0;
        while s < 6 {
            let label_at = |i: usize| pool.get(ctx.row_bytes[b + i] as usize).map(|&k| skill_short(ctx, k));
            let sk = pool.get(ctx.row_bytes[b + s] as usize).copied();
            let mut e = s;
            while e + 1 < 6 && label_at(e + 1).map(|l| l.0) == label_at(s).map(|l| l.0) {
                e += 1;
            }
            let (lbl, col) = label_at(s).unwrap_or(("(missing)".into(), theme::ERR));
            let slots = if s == e { format!("{}", s + 1) } else { format!("{}-{}", s + 1, e + 1) };
            out.push((format!("{slots}. {lbl}"), col, tip(sk)));
            s = e + 1;
        }
        return out;
    }
    // random modes: one chip per distinct name, shares added up
    let mut merged: Vec<(String, egui::Color32, String, f32)> = Vec::new();
    for u in &fp.uses {
        let (lbl, col) = u.skill.map(|k| skill_short(ctx, k)).unwrap_or(("(missing)".into(), theme::ERR));
        match merged.iter_mut().find(|m| m.0 == lbl) {
            Some(m) => m.3 += u.share,
            None => merged.push((lbl, col, tip(u.skill), u.share)),
        }
    }
    merged.sort_by(|a, b| b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal));
    merged.into_iter().map(|(l, c, t, sh)| (format!("{l} {}", pct_text(sh)), c, t)).collect()
}

fn pct_text(share: f32) -> String {
    let p = share * 100.0;
    if p > 0.0 && p < 0.5 {
        "<1%".into()
    } else {
        format!("{}%", p.round() as u32)
    }
}

/// "1 action", "2 actions", "1, sometimes 2 (30%)"
fn actions_text(usual: u8, other: u8, usual_pct: u8) -> String {
    let n = |k: u8| format!("{k} action{}", if k == 1 { "" } else { "s" });
    if usual == other || usual_pct >= 100 {
        n(usual)
    } else if usual_pct == 0 {
        n(other)
    } else {
        format!("{usual}, sometimes {other} actions ({}%)", 100 - usual_pct.min(100))
    }
}

fn uses_text(ctx: &FlowCtx, fp: &monster_ai::FlowPhase) -> String {
    phase_chips(ctx, fp).into_iter().map(|c| c.0).collect::<Vec<_>>().join(", ")
}

/// One condition group: a header with the condition, then one row per phase. Returns a clicked phase.
fn flow_group(ui: &mut egui::Ui, ctx: &FlowCtx, members: &[&monster_ai::FlowPhase], kind: GroupKind) -> Option<usize> {
    let mut clicked = None;
    let lead = members.first()?;
    let (badge, badge_tip, badge_col) = match &lead.entry {
        Entry::Default if lead.phase == 0 && lead.cond.0 == 0 => {
            ("Always".to_string(), "No condition: this is what the monster does.".to_string(), theme::OK)
        }
        Entry::Default => ("Otherwise".to_string(), "Used whenever none of the conditions above holds.".to_string(), theme::OK),
        Entry::Priority(n) => (
            format!("Check {n}"),
            "Checked before every action, top to bottom: the first group whose condition holds is used.".to_string(),
            theme::INFO,
        ),
        _ => ("Only via switch".to_string(), "No condition check leads here; only switch skills do.".to_string(), theme::ACCENT),
    };
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if kind == GroupKind::Condition {
                ui.horizontal_wrapped(|ui| {
                    egui::Frame::new()
                        .fill(badge_col.gamma_multiply(0.18))
                        .corner_radius(3.0)
                        .inner_margin(egui::Margin::symmetric(6, 1))
                        .show(ui, |ui| ui.label(egui::RichText::new(badge).color(badge_col).size(11.0).strong()))
                        .response
                        .on_hover_text(badge_tip);
                    if lead.cond.0 != 0 {
                        let c = monster_ai::describe_cond(lead.cond.0, lead.cond.1);
                        ui.label(
                            egui::RichText::new(format!("when {}", c.short))
                                .color(if c.clear { theme::TEXT } else { theme::TEXT_DIM })
                                .size(12.5),
                        )
                        .on_hover_text(c.tip);
                    }
                    if members.len() > 1 {
                        ui.label(theme::faint_label(format!("\u{b7} {} phases, switch skills move between them", members.len())));
                    }
                });
                ui.add_space(3.0);
            }
            for fp in members {
                let selected = ctx.selected == fp.phase;
                let b = fp.phase * monster_ai::STRIDE;
                let (mode, a, bb, chance) = (ctx.row_bytes[b + 6], ctx.row_bytes[b + 7], ctx.row_bytes[b + 8], ctx.row_bytes[b + 9]);
                let actions = actions_text(a, bb, chance);
                let mut hover = String::new();
                if fp.phase == monster_ai::OVERRIDE_A {
                    hover.push_str("Used while the monster has a status the game tracks as #10 (not identified yet), and when a chosen spell cannot be used.\n");
                } else if fp.phase == monster_ai::OVERRIDE_B {
                    hover.push_str("Used while the monster is confused (status #8); slots 1-2 are picked with the game's confusion odds.\n");
                }
                if !fp.incoming.is_empty() {
                    hover.push_str("Reached by switch from:\n");
                    for e in &fp.incoming {
                        let how = if e.random {
                            "random switch"
                        } else if e.sticky {
                            "stays here afterwards"
                        } else {
                            "for that one action, then back"
                        };
                        hover.push_str(&format!("  {} ({}% of its picks, {how})\n", phase_name(e.from), (e.share * 100.0).round()));
                    }
                }
                hover.push_str(&format!("Slot choice: {}\nClick to edit.", monster_ai::mode_words(mode)));
                ui.horizontal_top(|ui| {
                    let name = match fp.phase {
                        monster_ai::OVERRIDE_A => "Other status".to_string(),
                        monster_ai::OVERRIDE_B => "Confused".to_string(),
                        p => format!("Phase {}{}", p + 1, if ctx.dirty.contains(&p) { " \u{25cf}" } else { "" }),
                    };
                    let w = if fp.phase >= monster_ai::PHASES { 86.0 } else { 70.0 };
                    if ui
                        .add_sized([w, 18.0], egui::Button::selectable(selected, egui::RichText::new(name).strong().size(12.0)))
                        .on_hover_text(hover)
                        .clicked()
                    {
                        clicked = Some(fp.phase);
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for (i, (text, col, tip)) in phase_chips(ctx, fp).into_iter().enumerate() {
                            if i > 0 {
                                ui.label(theme::faint_label("\u{b7}"));
                            }
                            ui.label(egui::RichText::new(text).color(col).size(11.5)).on_hover_text(tip);
                        }
                        ui.label(theme::faint_label(format!("   {actions} per turn{}", if matches!(mode, 7 | 8) { ", in order" } else { "" })));
                    });
                });
            }
        });
    clicked
}

fn action_slot_cell(ui: &mut egui::Ui, panel: &mut MonstersPanel, row: usize, phase: usize, slot_idx: usize, ai_table: u8) {
    let field_name = format!("slot_{}", slot_idx + 1);
    let f = phase_field(phase, slot_idx, &field_name, 0.0, 255.0);
    let Some(action) = panel.battle_action.as_ref() else {
        return;
    };
    let mut cur = int_val(action, row, &f);
    let slot_lbl = match ai_table {
        0..=6 => format!("Slot {} ({}%)", slot_idx + 1, panel.ai_slot_pct(ai_table, slot_idx)),
        7 | 8 => format!("Slot {}", slot_idx + 1),
        9 => {
            if slot_idx == 0 {
                "Slot 1 (every other time)".into()
            } else {
                format!("Slot {}", slot_idx + 1)
            }
        }
        _ => {
            if slot_idx == 0 {
                "Slot 1 (always)".into()
            } else {
                format!("Slot {} (unused)", slot_idx + 1)
            }
        }
    };
    let dirty = action.is_dirty(row, &f);

    let border = if dirty { theme::ACCENT } else { theme::BORDER };
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(egui::Stroke::new(1.0, border))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_min_width(290.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(slot_lbl).color(theme::TEXT_DIM).size(11.5));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    if dirty {
                        revert_btn(ui, panel, DocKind::Action, row, &f, 18.0);
                    }
                    let pool = panel.action_pools.get(row).cloned().unwrap_or_default();
                    if pool.is_empty() {
                        if ui.add(egui::DragValue::new(&mut cur).range(0..=255)).changed() {
                            set_int(panel, DocKind::Action, row, &f, cur);
                        }
                    } else {
                        // the same skill can sit in the list twice: number the copies, never show list positions
                        let pool_label = |idx: usize| -> String {
                            let name = panel.skill_name(pool[idx]);
                            let copies = pool.iter().filter(|&&s| s == pool[idx]).count();
                            let nth = pool[..=idx].iter().filter(|&&s| s == pool[idx]).count();
                            if copies > 1 && nth > 1 {
                                format!("{name} (copy {nth})")
                            } else {
                                name
                            }
                        };
                        let (selected_lbl, selected_tip) = if cur >= 0 && (cur as usize) < pool.len() {
                            let sp = pool[cur as usize];
                            (pool_label(cur as usize), format!("{}\nList entry #{cur}", panel.skill_tip(sp)))
                        } else {
                            ("Nothing (broken slot)".to_string(), format!("This slot points at entry #{cur}, past the end of the skill list."))
                        };
                        let mut picked: Option<usize> = None;
                        egui::ComboBox::from_id_salt(("mob_ai_slot", row, phase, slot_idx))
                            .selected_text(selected_lbl)
                            .width(175.0)
                            .show_ui(ui, |ui| {
                                for (idx, &sp) in pool.iter().enumerate() {
                                    let lbl = pool_label(idx);
                                    if ui.selectable_label(cur == idx as i64, lbl).on_hover_text(format!("{}\nList entry #{idx}", panel.skill_tip(sp))).clicked() {
                                        picked = Some(idx);
                                    }
                                }
                            })
                            .response
                            .on_hover_text(selected_tip);
                        if let Some(v) = picked {
                            set_int(panel, DocKind::Action, row, &f, v as i64);
                        }
                    }
                });
            });
        });
}

fn resist_color(v: i64) -> egui::Color32 {
    if v == 0 {
        theme::INFO
    } else if v < 100 {
        theme::OK
    } else if v > 100 {
        theme::ERR
    } else {
        theme::TEXT_DIM
    }
}

fn resist_chip(ui: &mut egui::Ui, panel: &mut MonstersPanel, row: usize, field: &Field, label: &str, tip: &str) {
    let mut v = panel.battle.as_ref().map(|b| int_val(b, row, field)).unwrap_or(100);
    let dirty = panel.battle.as_ref().is_some_and(|b| b.is_dirty(row, field));
    let accent = resist_color(v);
    let border = if dirty { theme::ACCENT } else { theme::BORDER };
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(egui::Stroke::new(1.0, border))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.set_min_width(142.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(label).color(theme::TEXT_DIM).size(11.5)).on_hover_text(tip);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if dirty {
                        revert_btn(ui, panel, DocKind::Battle, row, field, 18.0);
                    }
                    ui.visuals_mut().override_text_color = Some(accent);
                    if ui
                        .add(egui::DragValue::new(&mut v).range(0..=255).speed(5).suffix("%"))
                        .on_hover_text(tip)
                        .changed()
                    {
                        set_int(panel, DocKind::Battle, row, field, v);
                    }
                });
            });
        });
}

fn revert_btn(ui: &mut egui::Ui, panel: &mut MonstersPanel, kind: DocKind, row: usize, field: &Field, size: f32) -> bool {
    let dirty = panel.doc(kind).is_some_and(|d| d.is_dirty(row, field));
    if !dirty {
        return false;
    }
    let orig = panel.doc(kind).map(|d| d.pristine_display(row, field)).unwrap_or_default();
    let orig_disp = if kind == DocKind::Base { clean_name(&orig) } else { orig };
    let tip = format!("Revert {} to original ({orig_disp})", field.name);
    if icons::icon_button_sized(ui, Icon::Undo, egui::vec2(size, size), false, true, Some(theme::ACCENT), &tip).clicked() {
        let reverted = panel.doc_mut(kind).is_some_and(|d| d.revert_field(row, field));
        if reverted {
            panel.record(EditTarget::Single(kind));
        }
        panel.filter_dirty = true;
        return true;
    }
    false
}

fn cached_tex(
    cache: &mut HashMap<String, Option<egui::TextureHandle>>,
    ctx: &egui::Context,
    path: &Path,
    key: &str,
    prefix: &str,
    max_dim: Option<usize>,
) -> Option<egui::TextureHandle> {
    if let Some(cached) = cache.get(key) {
        return cached.clone();
    }
    let handle = crate::utils::decode_image(path, max_dim)
        .ok()
        .map(|img| ctx.load_texture(format!("{prefix}/{key}"), img, egui::TextureOptions::NEAREST));
    cache.insert(key.to_string(), handle.clone());
    handle
}

fn load_drop_items(root: &Path) -> (Vec<DropItem>, HashMap<u16, usize>) {
    let mut list = Vec::new();
    let mut by_row = HashMap::new();
    let Ok(text) = std::fs::read_to_string(root.join("game_assets/maps/item_catalog.json")) else {
        return (list, by_row);
    };
    let Ok(serde_json::Value::Array(arr)) = serde_json::from_str::<serde_json::Value>(&text) else {
        return (list, by_row);
    };
    for entry in arr {
        let Some(row_u64) = entry.get("id").and_then(|v| v.as_u64()) else { continue };
        let Ok(row) = u16::try_from(row_u64) else { continue };
        let name = entry.get("name").and_then(|v| v.as_str()).unwrap_or_default().trim();
        let icon = entry.get("icon").and_then(|v| v.as_str()).unwrap_or_default().to_string();
        let cat = entry.get("cat").and_then(|v| v.as_str()).unwrap_or_default().to_string();
        let upg = entry.get("upg").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
        let label = if upg > 0 && !name.is_empty() {
            format!("{name} +{upg}")
        } else {
            name.to_string()
        };
        let idx = list.len();
        list.push(DropItem { row, label, icon, cat, upg });
        by_row.insert(row, idx);
    }
    (list, by_row)
}

fn load_battle_act_texts(root: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(root.join("game_assets/tables/packs/gamecmn/battle_act_text.json")) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    val.get("root")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|e| {
                    e.get("+0x00")
                        .and_then(|o| o.get("$string"))
                        .and_then(|s| s.as_str())
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

fn decode_bxon_string_at(buf: &[u8], ptr_pos: usize) -> String {
    if ptr_pos + 4 > buf.len() {
        return String::new();
    }
    let rel = u32::from_le_bytes([buf[ptr_pos], buf[ptr_pos + 1], buf[ptr_pos + 2], buf[ptr_pos + 3]]) as usize;
    if rel == 0 {
        return String::new();
    }
    let Some(target) = ptr_pos.checked_add(rel) else {
        return String::new();
    };
    if target >= buf.len() {
        return String::new();
    }
    let end = buf[target..]
        .windows(4)
        .position(|w| w == b"&&&&")
        .map(|p| target + p)
        .unwrap_or(buf.len());
    decode_string(&buf[target..end])
}

fn load_skill_names(root: &Path) -> Vec<String> {
    let act_texts = load_battle_act_texts(root);
    let Ok(buf) = std::fs::read(root.join("game_data/packs/battlecmn/enemySpecialAttack.bxon")) else {
        return Vec::new();
    };
    if buf.len() < 0x2C || &buf[..4] != b"BXON" {
        return Vec::new();
    }
    let count = u32::from_le_bytes([buf[0x20], buf[0x21], buf[0x22], buf[0x23]]) as usize;
    let rel = u32::from_le_bytes([buf[0x24], buf[0x25], buf[0x26], buf[0x27]]) as usize;
    let rows_start = 0x24usize.saturating_add(rel);
    const ROW_SIZE: usize = 412;

    let mut out = Vec::with_capacity(count);
    for r in 0..count {
        if r == 0 {
            out.push("Attack".into());
            continue;
        }
        let base = rows_start + r * ROW_SIZE;
        if base + ROW_SIZE > buf.len() {
            break;
        }
        let name = decode_bxon_string_at(&buf, base + 0x84);
        if !name.is_empty() {
            out.push(name);
            continue;
        }
        let sp_byte = buf[base + 0x147];
        if sp_byte < 90
            && let Some(spell) = act_texts.get(332 + sp_byte as usize).filter(|s| !s.is_empty()).cloned() {
                out.push(spell);
                continue;
            }
        let phase_target = buf[base + 0x15E];
        if phase_target != 0xFF {
            out.push(format!("Switch to Phase {}", phase_target as usize + 1));
            continue;
        }
        out.push(format!("Skill #{r}"));
    }
    out
}

fn load_action_pools(root: &Path) -> Vec<Vec<u16>> {
    let Ok(buf) = std::fs::read(crate::data::new_ids::table_path(root, "battlecmn/enemy_action_array")) else {
        return Vec::new();
    };
    if buf.len() < 0x2C || &buf[..4] != b"BXON" {
        return Vec::new();
    }
    let count = u32::from_le_bytes([buf[0x20], buf[0x21], buf[0x22], buf[0x23]]) as usize;
    let rel_root = u32::from_le_bytes([buf[0x24], buf[0x25], buf[0x26], buf[0x27]]) as usize;
    let table_start = 0x24usize.saturating_add(rel_root);
    let mut pools = Vec::with_capacity(count);
    for r in 0..count {
        let off = table_start + r * 8;
        if off + 8 > buf.len() {
            pools.push(Vec::new());
            continue;
        }
        let cnt = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]) as usize;
        let rel = u32::from_le_bytes([buf[off + 4], buf[off + 5], buf[off + 6], buf[off + 7]]) as usize;
        let start = (off + 4).saturating_add(rel);
        let mut pool = Vec::with_capacity(cnt.min(64));
        for i in 0..cnt {
            let entry = start + i * 18;
            if entry + 2 > buf.len() {
                break;
            }
            pool.push(u16::from_le_bytes([buf[entry], buf[entry + 1]]));
        }
        pools.push(pool);
    }
    pools
}

fn load_ai_weights(root: &Path) -> Vec<[u32; 6]> {
    let Ok(buf) = std::fs::read(root.join("game_data/packs/gamecmn/enemy_AI.bxon")) else {
        return Vec::new();
    };
    if buf.len() < 0x2C || &buf[..4] != b"BXON" {
        return Vec::new();
    }
    let count = u32::from_le_bytes([buf[0x20], buf[0x21], buf[0x22], buf[0x23]]) as usize;
    let rel_root = u32::from_le_bytes([buf[0x24], buf[0x25], buf[0x26], buf[0x27]]) as usize;
    let start = 0x24usize.saturating_add(rel_root);
    let mut rows = Vec::with_capacity(count);
    for r in 0..count {
        let off = start + r * 24;
        if off + 24 > buf.len() {
            break;
        }
        let mut w = [0u32; 6];
        for i in 0..6 {
            let p = off + i * 4;
            w[i] = u32::from_le_bytes([buf[p], buf[p + 1], buf[p + 2], buf[p + 3]]);
        }
        rows.push(w);
    }
    rows
}

fn load_category_model_bases(root: &Path) -> Vec<String> {
    let Ok(r3) = std::fs::read(root.join("game_data/packs/gamecmn/res_model3d.bxon")) else {
        return Vec::new();
    };
    let Ok(ec) = std::fs::read(crate::data::new_ids::table_path(root, "gamecmn/enemy_category")) else {
        return Vec::new();
    };
    if r3.len() < 0x2C || &r3[..4] != b"BXON" || ec.len() < 0x2C || &ec[..4] != b"BXON" {
        return Vec::new();
    }
    let cnt3 = u32::from_le_bytes([r3[0x20], r3[0x21], r3[0x22], r3[0x23]]) as usize;
    let rel3 = u32::from_le_bytes([r3[0x24], r3[0x25], r3[0x26], r3[0x27]]) as usize;
    let start3 = 0x24usize.saturating_add(rel3);
    let mut res3d = Vec::with_capacity(cnt3);
    for i in 0..cnt3 {
        let off = start3 + i * 12;
        if off + 4 > r3.len() {
            res3d.push(String::new());
            continue;
        }
        let srel = u32::from_le_bytes([r3[off], r3[off + 1], r3[off + 2], r3[off + 3]]) as usize;
        let so = off.saturating_add(srel);
        if so >= r3.len() {
            res3d.push(String::new());
            continue;
        }
        let end = r3[so..].iter().position(|&b| b == 0).map(|p| so + p).unwrap_or(r3.len());
        res3d.push(String::from_utf8_lossy(&r3[so..end]).into_owned());
    }
    let cntc = u32::from_le_bytes([ec[0x20], ec[0x21], ec[0x22], ec[0x23]]) as usize;
    let relc = u32::from_le_bytes([ec[0x24], ec[0x25], ec[0x26], ec[0x27]]) as usize;
    let startc = 0x24usize.saturating_add(relc);
    let mut out = Vec::with_capacity(cntc);
    for i in 0..cntc {
        let off = startc + i * 164;
        if off + 0x98 > ec.len() {
            out.push(String::new());
            continue;
        }
        let m3d_idx = u16::from_le_bytes([ec[off + 0x96], ec[off + 0x97]]) as usize;
        out.push(res3d.get(m3d_idx).cloned().unwrap_or_default());
    }
    out
}

struct InfoDrop {
    row: u16,
    label: String,
    icon: String,
    rate: &'static str,
}

struct MonsterInfoSnapshot {
    name: String,
    model: String,
    family: &'static str,
    level: i64,
    is_placeholder: bool,
    rarefied: Option<(u16, String, f32)>,
    has_battle: bool,
    stats: Option<(i64, i64, i64, i64, i64, i64, i64)>,
    drops: [Option<InfoDrop>; 2],
    elements: Vec<(&'static str, &'static str, i64)>,
    statuses: Vec<(&'static str, usize, i64)>,
    skills: Vec<(u16, String, String)>,
}

fn info_section(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(egui::RichText::new(title).color(theme::TEXT).size(12.5).strong());
            ui.add_space(4.0);
            body(ui);
        });
}

fn info_kv(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(theme::faint_label(label));
    ui.label(egui::RichText::new(value).strong());
}

fn info_resist_pill(ui: &mut egui::Ui, label: &str, pct: i64, tip: &str) {
    let col = if pct == 100 { theme::TEXT_FAINT } else { resist_color(pct) };
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.label(egui::RichText::new(label).color(theme::TEXT_DIM).size(11.0));
                ui.label(egui::RichText::new(format!("{pct}%")).color(col).size(11.0).strong());
            });
        })
        .response
        .on_hover_text(tip);
}

fn draw_thumb_in(ui: &mut egui::Ui, tex: Option<&egui::TextureHandle>, size: f32, sense: egui::Sense) -> egui::Response {
    let dim = egui::vec2(size, size);
    let (rect, resp) = ui.allocate_exact_size(dim, sense);
    ui.painter().rect_filled(rect, 4.0, theme::BG_INPUT);
    if let Some(t) = tex {
        let sz = t.size_vec2();
        let aspect = (sz.x / sz.y.max(1.0)).max(0.01);
        let draw_sz = if aspect >= 1.0 {
            egui::vec2(size - 4.0, (size - 4.0) / aspect)
        } else {
            egui::vec2((size - 4.0) * aspect, size - 4.0)
        };
        let img_rect = egui::Rect::from_center_size(rect.center(), draw_sz);
        ui.painter().image(
            t.id(),
            img_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }
    let clickable = sense.contains(egui::Sense::click());
    let stroke = if clickable && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        theme::ACCENT
    } else {
        theme::BORDER
    };
    ui.painter().rect_stroke(rect, 4.0, egui::Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    resp
}

pub fn draw_thumb(ui: &mut egui::Ui, tex: Option<&egui::TextureHandle>, size: f32) {
    draw_thumb_in(ui, tex, size, egui::Sense::hover());
}

pub fn draw_thumb_clickable(ui: &mut egui::Ui, tex: Option<&egui::TextureHandle>, size: f32) -> egui::Response {
    draw_thumb_in(ui, tex, size, egui::Sense::click())
}

fn clean_name(raw: &str) -> String {
    raw.trim_start_matches('\u{e008}')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn field_by(doc: &TableDoc, name: &str) -> Option<Field> {
    doc.fields().iter().find(|f| f.name == name).cloned()
}

fn int_val(doc: &TableDoc, row: usize, field: &Field) -> i64 {
    match doc.value(row, field) {
        Value::Int(v) => v,
        _ => 0,
    }
}

fn float_val(doc: &TableDoc, row: usize, field: &Field) -> f32 {
    match doc.value(row, field) {
        Value::Float(v) => v,
        _ => 0.0,
    }
}

fn phase_field(phase: usize, local_off: usize, name: &str, min: f64, max: f64) -> Field {
    Field {
        name: name.to_string(),
        offset: phase * AI_PHASE_STRIDE + local_off,
        ty: FieldType::U8,
        read_only: false,
        range: Some((min, max)),
        labels: Vec::new(),
        reference: None,
        confidence: "proven".into(),
        why: String::new(),
    }
}

fn phase_cond(doc: &TableDoc, row: usize, phase: usize) -> (u8, u8) {
    let Some(bytes) = doc.row_bytes(row) else {
        return (0, 0);
    };
    let base = AI_COND_OFFSET + phase * 2;
    if base + 1 >= bytes.len() {
        return (0, 0);
    }
    (bytes[base], bytes[base + 1])
}

fn phase_has_dirty(doc: &TableDoc, row: usize, phase: usize) -> bool {
    if !doc.row_has_changes(row) {
        return false;
    }
    (0..10).any(|off| doc.is_dirty(row, &phase_field(phase, off, "p", 0.0, 255.0)))
}

fn active_ai_phases(doc: &TableDoc, row: usize) -> Vec<usize> {
    let Some(bytes) = doc.row_bytes(row) else {
        return vec![0];
    };
    let mut phases = Vec::new();
    for p in 0..AI_PHASE_COUNT {
        let start = p * AI_PHASE_STRIDE;
        let end = start + AI_PHASE_STRIDE;
        if end > bytes.len() {
            break;
        }
        let cond = phase_cond(doc, row, p);
        let modified = phase_has_dirty(doc, row, p);
        if p == 0 || bytes[start..end] != UNUSED_PHASE || cond != (0, 0) || modified {
            phases.push(p);
        }
    }
    if phases.is_empty() {
        phases.push(0);
    }
    phases
}

fn row_is_dirty(doc: &TableDoc, row: usize) -> bool {
    doc.row_has_changes(row) || doc.fields().iter().any(|f| doc.is_dirty(row, f))
}

fn count_dirty(doc: &Option<TableDoc>) -> usize {
    let Some(doc) = doc else { return 0 };
    if !doc.has_changes() {
        return 0;
    }
    let mut n = 0;
    for row in 0..doc.row_count() {
        for f in doc.fields() {
            if doc.is_dirty(row, f) {
                n += 1;
            }
        }
    }
    n
}

fn count_action_dirty(doc: &Option<TableDoc>) -> usize {
    let Some(doc) = doc else { return 0 };
    if !doc.has_changes() {
        return 0;
    }
    let mut n = 0;
    for row in 0..doc.row_count() {
        if !doc.row_has_changes(row) {
            continue;
        }
        for p in 0..monster_ai::BLOCKS {
            for off in 0..10 {
                if doc.is_dirty(row, &phase_field(p, off, "p", 0.0, 255.0)) {
                    n += 1;
                }
            }
        }
    }
    n.max(1)
}

fn set_int(panel: &mut MonstersPanel, kind: DocKind, row: usize, field: &Field, value: i64) {
    if let Some(doc) = panel.doc_mut(kind) {
        match doc.set(row, field, &Value::Int(value)) {
            Ok(_) => {
                panel.record(EditTarget::Single(kind));
                panel.status.clear();
                panel.status_bad = false;
            }
            Err(e) => {
                panel.status = e;
                panel.status_bad = true;
            }
        }
    }
}

fn set_text(panel: &mut MonstersPanel, kind: DocKind, row: usize, field: &Field, value: &str) {
    if let Some(doc) = panel.doc_mut(kind) {
        match doc.set(row, field, &Value::Text(value.to_string())) {
            Ok(_) => {
                panel.record(EditTarget::Single(kind));
                panel.status.clear();
                panel.status_bad = false;
            }
            Err(e) => {
                panel.status = e;
                panel.status_bad = true;
            }
        }
    }
}

/// Bone names this field holds on the monsters of the same model family (enemy_base family_id; the battle rows are in
/// the same order), most common first: names that exist in the shared model.
fn family_bone_names(panel: &MonstersPanel, row: usize, field: &Field) -> Vec<String> {
    let (Some(base), Some(battle)) = (panel.base.as_ref(), panel.battle.as_ref()) else { return Vec::new() };
    let Some(fam) = field_by(base, "family_id") else { return Vec::new() };
    let mine = int_val(base, row, &fam);
    let mut count: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for r in 0..base.row_count().min(battle.row_count()) {
        if int_val(base, r, &fam) == mine {
            let v = battle.text_value(r, field);
            if !v.is_empty() {
                *count.entry(v).or_default() += 1;
            }
        }
    }
    let mut out: Vec<(String, usize)> = count.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out.into_iter().map(|(n, _)| n).collect()
}

fn set_float(panel: &mut MonstersPanel, kind: DocKind, row: usize, field: &Field, value: f32) {
    if let Some(doc) = panel.doc_mut(kind) {
        match doc.set(row, field, &Value::Float(value)) {
            Ok(_) => {
                panel.record(EditTarget::Single(kind));
                panel.status.clear();
                panel.status_bad = false;
            }
            Err(e) => {
                panel.status = e;
                panel.status_bad = true;
            }
        }
    }
}

fn pack_has_member(path: &Path, target: &str) -> Option<bool> {
    let data = std::fs::read(path).ok()?;
    if data.len() < 0x18 || &data[..4] != b"PACK" {
        return None;
    }
    let count = u16::from_le_bytes([data[0x0C], data[0x0D]]) as usize;
    if 0x18 + count * 4 > data.len() {
        return None;
    }
    for i in 0..count {
        let off = u32::from_le_bytes([
            data[0x18 + i * 4],
            data[0x18 + i * 4 + 1],
            data[0x18 + i * 4 + 2],
            data[0x18 + i * 4 + 3],
        ]) as usize;
        if off + 8 > data.len() {
            continue;
        }
        let esize = u16::from_le_bytes([data[off], data[off + 1]]) as usize;
        if esize < 8 || off + esize > data.len() {
            continue;
        }
        let name_bytes = &data[off + 8..off + esize];
        let end = name_bytes.iter().position(|&b| b == 0).unwrap_or(name_bytes.len());
        if let Ok(name) = std::str::from_utf8(&name_bytes[..end])
            && name == target {
                return Some(true);
            }
    }
    Some(false)
}

fn family_field_bxon_state(root: &Path, family: &str) -> FieldBxonState {
    if family.is_empty() {
        return FieldBxonState::NoPack;
    }
    let mod_pack = root.join(format!("mod/romfs/3d/motion/{family}_fld.pack"));
    let retail_pack = root.join(format!("game_data/romfs/3d/motion/{family}_fld.pack"));
    let pack = if mod_pack.is_file() {
        mod_pack
    } else if retail_pack.is_file() {
        retail_pack
    } else {
        return FieldBxonState::NoPack;
    };
    match pack_has_member(&pack, "field.bxon") {
        Some(true) => FieldBxonState::Present,
        Some(false) => FieldBxonState::Missing,
        None => FieldBxonState::NoPack,
    }
}

fn category_row_count(bytes: &[u8]) -> usize {
    if bytes.len() < 0x2C || &bytes[..4] != b"BXON" {
        return 0;
    }
    u32::from_le_bytes([bytes[0x20], bytes[0x21], bytes[0x22], bytes[0x23]]) as usize
}

fn category_row_offset(bytes: &[u8], row: usize) -> Option<usize> {
    if bytes.len() < 0x2C || &bytes[..4] != b"BXON" {
        return None;
    }
    let cnt = u32::from_le_bytes([bytes[0x20], bytes[0x21], bytes[0x22], bytes[0x23]]) as usize;
    if row >= cnt {
        return None;
    }
    let rel = u32::from_le_bytes([bytes[0x24], bytes[0x25], bytes[0x26], bytes[0x27]]) as usize;
    let start = 0x24usize.checked_add(rel)?;
    let off = start.checked_add(row.checked_mul(CATEGORY_ROW_BYTES)?)?;
    if off.checked_add(CATEGORY_ROW_BYTES)? <= bytes.len() {
        Some(off)
    } else {
        None
    }
}

fn category_float_bytes(bytes: &[u8], row: usize, field_off: usize) -> Option<[u8; 4]> {
    let base = category_row_offset(bytes, row)?;
    if field_off + 4 > CATEGORY_ROW_BYTES {
        return None;
    }
    let at = base + field_off;
    Some([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn category_float(bytes: &[u8], row: usize, field_off: usize) -> Option<f32> {
    category_float_bytes(bytes, row, field_off).map(f32::from_le_bytes)
}

fn set_category_float(bytes: &mut [u8], row: usize, field_off: usize, val: f32) -> bool {
    let Some(base) = category_row_offset(bytes, row) else {
        return false;
    };
    if field_off + 4 > CATEGORY_ROW_BYTES {
        return false;
    }
    let at = base + field_off;
    bytes[at..at + 4].copy_from_slice(&val.to_le_bytes());
    true
}

fn copy_category_sizes(bytes: &mut [u8], dst_row: usize, src_row: usize) -> bool {
    if category_row_offset(bytes, dst_row).is_none() || category_row_offset(bytes, src_row).is_none() {
        return false;
    }
    let vals: Vec<(usize, [u8; 4])> = CATEGORY_SIZE_FIELDS
        .iter()
        .filter_map(|&(off, _, _)| category_float_bytes(bytes, src_row, off).map(|b| (off, b)))
        .collect();
    let Some(dst_base) = category_row_offset(bytes, dst_row) else {
        return false;
    };
    for (off, b) in vals {
        bytes[dst_base + off..dst_base + off + 4].copy_from_slice(&b);
    }
    true
}

fn category_row_dirty(bytes: &[u8], original: &[u8], row: usize) -> bool {
    CATEGORY_SIZE_FIELDS
        .iter()
        .any(|&(off, _, _)| category_float_bytes(bytes, row, off) != category_float_bytes(original, row, off))
}

fn revert_category_row_sizes(bytes: &mut [u8], original: &[u8], row: usize) -> bool {
    let Some(dst_base) = category_row_offset(bytes, row) else {
        return false;
    };
    for &(off, _, _) in CATEGORY_SIZE_FIELDS {
        if let Some(orig) = category_float_bytes(original, row, off) {
            bytes[dst_base + off..dst_base + off + 4].copy_from_slice(&orig);
        }
    }
    true
}

fn gltf_model_size(root: &Path, family: &str) -> Option<(f32, f32)> {
    let base = root.join("game_assets/models/packs/3d/model");
    let low = base.join(format!("{family}a_l/{family}a_l/{family}a_l.gltf"));
    let high = base.join(format!("{family}a_h/{family}a_h/{family}a_h.gltf"));
    let path = if low.is_file() {
        low
    } else if high.is_file() {
        high
    } else {
        return None;
    };
    let text = std::fs::read_to_string(path).ok()?;
    let val: serde_json::Value = serde_json::from_str(&text).ok()?;
    let accessors = val.get("accessors")?.as_array()?;
    let meshes = val.get("meshes")?.as_array()?;
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    let mut any = false;
    for mesh in meshes {
        let Some(prims) = mesh.get("primitives").and_then(|p| p.as_array()) else { continue };
        for prim in prims {
            let Some(idx) = prim.get("attributes").and_then(|a| a.get("POSITION")).and_then(|v| v.as_u64()) else {
                continue;
            };
            let Some(acc) = accessors.get(idx as usize) else { continue };
            let (Some(amin), Some(amax)) = (acc.get("min").and_then(|v| v.as_array()), acc.get("max").and_then(|v| v.as_array())) else {
                continue;
            };
            if amin.len() < 3 || amax.len() < 3 {
                continue;
            }
            for k in 0..3 {
                let (Some(mn), Some(mx)) = (amin[k].as_f64(), amax[k].as_f64()) else { continue };
                lo[k] = lo[k].min(mn as f32);
                hi[k] = hi[k].max(mx as f32);
            }
            any = true;
        }
    }
    if !any {
        return None;
    }
    let w = (hi[0] - lo[0]).max(hi[2] - lo[2]);
    let h = hi[1] - lo[1];
    if w.is_finite() && h.is_finite() && w >= 0.0 && h >= 0.0 {
        Some((w, h))
    } else {
        None
    }
}

fn card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    crate::ui::widgets::form_card(ui, title, body);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::mesh::load_obj;
    use crate::utils::Dirs;

    #[test]
    fn calasmos_pieces_part_filters_keep_geometry_and_finite_bounds() {
        let root = Dirs::detect().root;
        let obj = root.join("game_assets/models/packs/3d/model/m134b_h/m134b_h/m134b_h.obj");
        let base_mesh = load_obj(&obj).expect("m134b_h.obj");

        for (code, min_groups) in [("m149a", 1usize), ("m150a", 1usize)] {
            let spec = preview_spec(code);
            assert_eq!(spec.target_code, "m134b");
            assert!(spec.dummy_error.is_none());
            assert!(spec.note.is_some());
            let mut mesh = base_mesh.clone();
            filter_mesh_part(&mut mesh, spec.part);
            assert!(mesh.groups.len() >= min_groups, "{code} should retain its arm groups");
            assert!(mesh.groups.iter().all(|g| !g.hidden), "{code} kept groups must be visible");
            let ext = mesh.bounds.max_extent();
            assert!(ext.is_finite() && ext > 0.1, "{code} bounds must be finite and non-degenerate (got {ext})");
        }
    }

    #[test]
    fn calasmos_ai_phases_and_skill_names_decode_cleanly() {
        let dirs = Dirs::detect();
        let mut doc = TableDoc::open(&dirs, BATTLE_ACTION_REL).expect("enemy_battleAction.bxon");
        let phases = active_ai_phases(&doc, 400);
        assert_eq!(phases, (0..40).collect::<Vec<_>>());
        assert!(!doc.row_has_changes(400));

        // Verify unaligned Phase 5 u8 edit & row dirty tracking
        let f_slot = phase_field(5, 0, "slot_1", 0.0, 255.0);
        let orig = int_val(&doc, 400, &f_slot);
        let next = if orig == 0 { 1 } else { 0 };
        doc.set(400, &f_slot, &Value::Int(next)).expect("set Phase 5 slot_1");
        assert!(doc.row_has_changes(400));
        assert!(phase_has_dirty(&doc, 400, 5));
        assert!(!phase_has_dirty(&doc, 400, 0));
        assert!(doc.revert_row(400));
        assert!(!doc.row_has_changes(400));

        let skills = load_skill_names(&dirs.root);
        // phases are shown counted from 1: data phase 6 reads "Phase 7"
        assert_eq!(skills.get(799).map(String::as_str), Some("Switch to Phase 7"));
        assert_eq!(skills.get(225).map(String::as_str), Some("Kerplunk Dance"));
        assert_eq!(skills.get(953).map(String::as_str), Some("Skill #953"));
    }

    #[test]
    fn clean_name_collapses_newlines_and_double_spaces() {
        assert_eq!(clean_name("\u{e008}Malicious \nplatypunk"), "Malicious platypunk");
        assert_eq!(clean_name("\u{e008}Malicious  \n  cyclops "), "Malicious cyclops");
    }

    #[test]
    fn pack_has_member_detects_missing_and_present_field_bxon() {
        let root = Dirs::detect().root;
        let m160 = root.join("game_data/romfs/3d/motion/m160_fld.pack");
        let m161 = root.join("game_data/romfs/3d/motion/m161_fld.pack");
        assert_eq!(pack_has_member(&m160, "field.bxon"), Some(false));
        assert_eq!(pack_has_member(&m160, "motion_fld.bch"), Some(true));
        assert_eq!(pack_has_member(&m161, "field.bxon"), Some(true));
        assert_eq!(pack_has_member(&m161, "motion_fld.bch"), Some(true));
    }

    #[test]
    fn enemy_category_size_edit_copy_and_revert() {
        let root = Dirs::detect().root;
        let raw = std::fs::read(root.join("game_data/packs/gamecmn/enemy_category.bxon")).expect("enemy_category.bxon");
        let mut panel = MonstersPanel::default();
        panel.category_original = raw.clone();
        panel.category_bytes = raw;
        assert_eq!(panel.category_changes(), 0);

        let slime_fp = category_float(&panel.category_bytes, 3, 0x74).expect("row 3 +0x74");
        assert!((slime_fp - 1.2).abs() < 0.01, "expected row 3 +0x74 ~= 1.2, got {slime_fp}");
        assert!(set_category_float(&mut panel.category_bytes, 3, 0x74, 2.5));
        assert_eq!(panel.category_changes(), 1);
        assert!(category_row_dirty(&panel.category_bytes, &panel.category_original, 3));
        assert!(revert_category_row_sizes(&mut panel.category_bytes, &panel.category_original, 3));
        assert_eq!(panel.category_changes(), 0);

        assert!(copy_category_sizes(&mut panel.category_bytes, 205, 3));
        assert!(category_row_dirty(&panel.category_bytes, &panel.category_original, 205));
        for &(off, _, _) in CATEGORY_SIZE_FIELDS {
            assert_eq!(
                category_float_bytes(&panel.category_bytes, 205, off),
                category_float_bytes(&panel.category_bytes, 3, off)
            );
        }
        assert!(revert_category_row_sizes(&mut panel.category_bytes, &panel.category_original, 205));
        assert_eq!(panel.category_changes(), 0);
        assert_eq!(panel.category_bytes, panel.category_original);

        let (w, h) = gltf_model_size(&root, "m005").expect("m005 gltf bounds");
        assert!(w > 0.5 && h > 0.5);
    }
}
