//! Level Editor 2D view: the level as it looks in the game's 2D mode (the 16-bit style view chosen at the priest).
//!
//! Data comes from `dqxi map2d export` (dqxi_formats::map2d_export):
//! * `game_assets/textures/2d_maps/<background>_<time>.png`: the rendered tile map (CHIP container + tile sheets),
//! * `game_assets/maps/<level>/scene2d.json`: the `level2d.bxon` objects, positions in 8 px units,
//! * `game_assets/textures/2d_sprites/<sprite>.png (tools/export_bch_assets.py)` + `game_assets/maps/sprites2d.json`: each region character's
//!   sprite sheet (npc_list word 10 -> res_model2d, word 12 = variant).
//!
//! Editing: drag an object (whole 8 px cells), Delete, Ctrl+D duplicate, field values in the Inspector, undo/redo.
//! The changes go into the `level2d` section of `editor_projects/<level>.json`; Save to mod applies them with
//! `tools/map2d.py apply_level2d` (u16 field writes + the append-only record tool) and stages
//! `mod/romfs/level2d/<level>.pack`. Move, duplicate and delete are emulator-proven (tools/emu/map2d_probe.py).

use std::collections::HashMap;
use std::path::Path;

use eframe::egui;

use crate::app::ViewerApp;
use crate::theme;
use crate::ui::window::AppWindow;
use crate::ui::panels::editor2d_map::{
    default_time_tint, hex_bytes, paint_chip, CollGrid, TileMap, BLOCKED, EMPTY, FLAG_ENTER_DOWN, FLAG_ENTER_UP, FLAG_LEDGE_DROP, OP_FLIP, OP_MIRROR,
    OP_ROTATE_LEFT, OP_ROTATE_RIGHT,
};

pub mod anim2d;
mod tiles_ui;
use tiles_ui::{fill_rect, flood_fill, line_cells, pattern_chip, stamp_at, Brush, OtherMap, SheetCache};

/// What the pointer does in the 2D view.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool2D {
    /// select and move actors, gimmicks, triggers, points
    Objects,
    /// paint, pick, select and move map tiles
    Tiles,
    /// paint the walk grid (blocked / walkable cells)
    Collision,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TileTool {
    Paint,
    Erase,
    /// drag a rectangle, filled with the brush on release
    Rect,
    /// flood fill: the connected cells holding the same tile
    Fill,
    Pick,
    Select,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CollTool {
    Paint,
    Select,
    PlaceLadder,
    PlaceStairs,
    PlaceRope,
    PlaceLedge,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CollFilter {
    All,
    Level(u16),
    Gadgets,
}

/// One undo step.
#[derive(Clone)]
enum Step {
    Objects(Vec<Obj2D>),
    /// (index in the map's ids, old chip, new chip)
    Tiles(Vec<(usize, u16, u16)>),
    /// (grid, cell, old flags, new flags)
    Cells(Vec<(usize, usize, u8, u8)>),
}

/// One entry of the 2D Add menu.
#[derive(Clone)]
pub struct Donor2D {
    pub title: String,
    pub level: String,
    pub object: serde_json::Value,
}

/// One importable +0x178 effect record per (sheet, time of day) (donors2d.json "effects"); the Add menu offers one per
/// effect kind (stem), the Inspector switches the sheet and the time.
pub fn effect_donors(root: &Path) -> &'static [Donor2D] {
    static CACHE: crate::data::reload_cell::ReloadCell<Vec<Donor2D>> = crate::data::reload_cell::ReloadCell::new();
    CACHE.get_or_init(|| {
        std::fs::read_to_string(root.join("game_assets/maps/donors2d.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| {
                v["effects"].as_array().map(|a| {
                    a.iter()
                        .filter_map(|d| Some(Donor2D { title: d["title"].as_str()?.to_string(), level: d["level"].as_str()?.to_string(), object: d["object"].clone() }))
                        .collect()
                })
            })
            .unwrap_or_default()
    })
}

pub fn donors2d(root: &Path) -> &'static [Donor2D] {
    static CACHE: crate::data::reload_cell::ReloadCell<Vec<Donor2D>> = crate::data::reload_cell::ReloadCell::new();
    CACHE.get_or_init(|| {
        std::fs::read_to_string(root.join("game_assets/maps/donors2d.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| {
                v["donors"].as_array().map(|a| {
                    a.iter()
                        .filter_map(|d| Some(Donor2D { title: d["title"].as_str()?.to_string(), level: d["level"].as_str()?.to_string(), object: d["object"].clone() }))
                        .collect()
                })
            })
            .unwrap_or_default()
    })
}

#[derive(Clone, Debug, Default)]
pub struct Obj2D {
    pub kind: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub entity_id: Option<i64>,
    pub facing: Option<i64>,
    pub destination_map: Option<i64>,
    pub locator: Option<i64>,
    pub group: i64,
    /// level work id of the group (byte +0x0C of the group entry; scripts switch it with SetLevelWorkEnable)
    pub work: i64,
    /// party layout record (+0xE0): the party member's player id (1 Erik ... 7 Hendrik)
    pub party_member: Option<i64>,
    /// party layout prop (+0xF0): 2 forge, 4 horse
    pub camp_prop: Option<i64>,
    /// typed values written in place (monster zones: the encounter ids of their story lists)
    pub props: Vec<super::editor::Prop>,
    pub array: String,
    pub index: i64,
    pub record_offset: String,
    pub has_position: bool,
    /// editable u16 fields: (name, offset inside the record)
    pub fields: Vec<(String, u32)>,
    /// gimmicks (chest, pot, door, bookshelf, sparkly spot ...): what it is
    pub label: String,
    /// gimmick sprite sheet (2d_sprites), when it has one
    pub sprite: Option<String>,
    /// row of fieldcmn/fixed_drop_param (what a chest / pot / drawer holds; 65535 = nothing)
    pub drop_row: Option<i64>,
    /// sparkly spots: row of fieldcmn/glitter_drop_param and the item of that row (None = random materials)
    pub glitter_row: Option<i64>,
    pub glitter_item: Option<i64>,
    /// bookshelves: direct u16 item id (recipe book; 65535 = none)
    pub book_item: Option<i64>,
    /// signboards (+0x158): u16 at +0x18 (high byte = sign text id in region book_ie, 255 = empty)
    pub sign_word: Option<i64>,
    /// removed in the editor (retail records only; new ones are simply dropped)
    pub deleted: bool,
    /// a new record: the retail record it is a copy of
    pub new_from: Option<String>,
    /// effects (+0x178): res_model2d sprite id, sheet letter (a + variant), draw level, time word (high byte 1 day,
    /// 2 night, 3 always)
    pub sprite_id: Option<i64>,
    pub variant: Option<i64>,
    pub level: Option<i64>,
    pub time: Option<i64>,
    /// a character's walk path (actor +0x10; offsets in pixels from its spot), dqxi_formats::npc_path
    pub npc_path: Option<dqxi_formats::npc_path::NpcPath>,
    /// the walk path was read from the level file (a saved None then means "removed")
    pub path_read: bool,
}

impl Obj2D {
    pub fn get(&self, name: &str) -> i64 {
        match name {
            "x" => self.x as i64,
            "y" => self.y as i64,
            "w" => self.w as i64,
            "h" => self.h as i64,
            "entity_id" => self.entity_id.unwrap_or(0),
            "drop_row" => self.drop_row.unwrap_or(0xFFFF),
            "glitter_row" => self.glitter_row.unwrap_or(0),
            "book_item" => self.book_item.unwrap_or(0xFFFF),
            "sign_word" => self.sign_word.unwrap_or(0xFF04),
            "destination_map" => self.destination_map.unwrap_or(0),
            "locator" => self.locator.unwrap_or(0),
            "head" => 0xFF | (self.variant.unwrap_or(0) << 8),
            "sprite_id" => self.sprite_id.unwrap_or(0),
            "level" => self.level.unwrap_or(0),
            "time" => self.time.unwrap_or(0),
            _ => 0,
        }
    }

    pub fn set(&mut self, name: &str, value: i64) {
        let value = value.clamp(0, 0xFFFF);
        match name {
            "x" => self.x = value as f32,
            "y" => self.y = value as f32,
            "w" => self.w = value.max(1) as f32,
            "h" => self.h = value.max(1) as f32,
            "entity_id" => self.entity_id = Some(value),
            "drop_row" => self.drop_row = Some(value),
            "glitter_row" => self.glitter_row = Some(value),
            "book_item" => self.book_item = Some(value),
            "sign_word" => self.sign_word = Some(value),
            "destination_map" => self.destination_map = Some(value),
            "locator" => self.locator = Some(value),
            "head" => self.variant = Some(value >> 8),
            "sprite_id" => self.sprite_id = Some(value),
            "level" => self.level = Some(value),
            "time" => self.time = Some(value),
            _ => {}
        }
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "kind": self.kind, "x": self.x as i64, "y": self.y as i64, "w": self.w as i64, "h": self.h as i64,
            "entity_id": self.entity_id, "facing": self.facing, "destination_map": self.destination_map, "locator": self.locator,
            "group": self.group, "work": self.work, "party_member": self.party_member, "camp_prop": self.camp_prop,
            "props": self.props, "array": self.array, "index": self.index, "record_offset": self.record_offset,
            "fields": self.fields.iter().map(|(n, o)| (n.clone(), *o)).collect::<std::collections::BTreeMap<_, _>>(),
            "deleted": self.deleted, "new_from": self.new_from,
            "label": self.label, "sprite": self.sprite, "drop_row": self.drop_row,
            "glitter_row": self.glitter_row, "glitter_item": self.glitter_item, "book_item": self.book_item, "sign_word": self.sign_word,
            "sprite_id": self.sprite_id, "variant": self.variant, "level": self.level, "time": self.time,
            "npc_path": self.npc_path, "npc_path_read": self.path_read,
        })
    }
}

#[derive(Default)]
pub(crate) struct Doc2D {
    pub(crate) level: String,
    background: Option<String>,
    times: Vec<String>,
    width: f32,
    height: f32,
    pub(crate) objects: Vec<Obj2D>,
}

pub struct View2D {
    /// show the 2D view instead of the 3D viewport
    pub on: bool,
    pub time: String,
    pub(crate) doc: Option<Doc2D>,
    loaded_for: String,
    map_tex: Option<egui::TextureHandle>,
    map_key: String,
    sprites: HashMap<String, Option<egui::TextureHandle>>,
    /// sheet -> its walk row (which frame shows which facing), worked out when the sheet is loaded
    walk: HashMap<String, Option<WalkRow>>,
    sprite_table: Option<HashMap<i32, Vec<String>>>,
    /// sheet -> first animation frame [x, y, w, h] from the sprite's .bspa (sprites2d.json "frames")
    sprite_frames: HashMap<String, [f32; 4]>,
    /// .bspa animations by stem (g0850), sprites2d.json "anims"
    sprite_anims: HashMap<String, Vec<anim2d::SpriteAnim>>,
    /// res_model2d sprite names (index = sprite id), sprites2d.json "names"
    sprite_names: Vec<String>,
    /// play chip animations and effects
    pub animate: bool,
    pub show_effects: bool,
    /// "your own picture" for an effect: PNG path, animation speed, brightness, last result
    fx_png: String,
    fx_speed: f32,
    fx_alpha: f32,
    fx_note: Option<(bool, String)>,
    zoom: f32,
    pan: egui::Vec2,
    fit: bool,
    /// size of the canvas in the last frame
    canvas: egui::Vec2,
    /// viewport size at the last automatic fit; a resize refits until the user pans or zooms
    fit_size: egui::Vec2,
    user_moved: bool,
    pub pending_focus: Option<usize>,
    pub selected: Option<usize>,
    pub show_actors: bool,
    pub show_triggers: bool,
    pub show_monsters: bool,
    pub show_points: bool,
    pub show_labels: bool,
    /// level group (container) filter: None = all
    pub group: Option<i64>,
    /// when a level group is selected, draw other groups' actors faintly instead of hiding them
    pub dim_other_groups: bool,
    /// retail objects as exported (what the edits are measured against)
    original: Vec<Obj2D>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    pub tool: Tool2D,
    pub show_gimmicks: bool,
    pub show_collision: bool,
    /// the editable tile map (None: not exported yet, the rendered PNG is shown instead)
    tiles: Option<TileMap>,
    grids: Vec<CollGrid>,
    /// active tile layer
    layer: usize,
    tile_tool: TileTool,
    /// brush: width in cells, the chips row by row, and whether they are ground (16 px) chips
    stamp: (usize, Vec<u16>),
    stamp_base: bool,
    /// selected cells of the active layer: x, y, w, h
    sel: Option<[usize; 4]>,
    sel_anchor: Option<(usize, usize)>,
    /// moving the selection: where inside it the pointer grabbed
    moving: Option<(usize, usize)>,
    hover_cell: Option<(usize, usize)>,
    /// pointer (map pixels) of the previous frame while painting: strokes are filled in between
    last_paint: Option<egui::Vec2>,
    stroke_tiles: Vec<(usize, u16, u16)>,
    stroke_cells: Vec<(usize, usize, u8, u8)>,
    show_grid: bool,
    /// the side dock: Layers, Brush, Tileset (P)
    dock_open: bool,
    /// popped-out resizable full-sheet Tileset window (for large 2D block selection)
    pub(super) tileset_window: bool,
    /// tile pixel size in the popped-out Tileset window
    pub(super) tileset_zoom: f32,
    /// recently used brushes, newest first
    recent: std::collections::VecDeque<Brush>,
    /// block of the tileset the brush came from (ground sheet?, x, y, w, h)
    sheet_sel: Option<(bool, [usize; 4])>,
    sheet_anchor: Option<(usize, usize)>,
    sheet_cache: Option<SheetCache>,
    /// bumped when a sheet's pixels change (time of day, import)
    sheet_gen: usize,
    /// tileset slot under a right-click
    ctx_slot: Option<(usize, usize)>,
    /// result of the last tile import: (is an error, text)
    note: Option<(bool, String)>,
    other: Option<OtherMap>,
    /// Layers panel thumbnails, one per tile layer
    thumbs: Vec<egui::TextureHandle>,
    thumbs_dirty: bool,
    /// Rect tool: the cell where the drag started
    rect_anchor: Option<(usize, usize)>,
    /// Paint tool: the cell of the last click (Shift+click draws a straight line from it)
    last_click: Option<(usize, usize)>,
    /// collision grid to paint into / selected gadget (None = any grid on the active elevation)
    coll_grid: Option<usize>,
    coll_value: u8,
    coll_tool: CollTool,
    coll_filter: CollFilter,
    /// dragging a collision grid/gadget on the canvas: (grid index, grab cell offset (dx, dy))
    coll_drag: Option<(usize, (i64, i64))>,
    /// click-and-drag start cell when placing a Ladder / Rope / Stairs on the canvas
    coll_place_anchor: Option<(i64, i64)>,
    /// automatically paint ladder / rope / stairs tiles onto the overlay layer when placing
    coll_paint_tiles: bool,
    /// selected tile style index when a map has multiple ladder / rope / stairs styles
    coll_style: usize,
    /// visual Light & Effects picker window state
    fx_picker_open: bool,
    fx_picker_filter: String,
    fx_picker_anim: bool,
    /// screen rect of the toolbar's Light & Effects button (the picker opens under it)
    fx_picker_anchor: Option<egui::Rect>,
    /// object being dragged: (index, its cell when the drag started, snapshot for undo)
    drag: Option<(usize, egui::Pos2, Vec<Obj2D>)>,
    /// set when something changed this frame (the editor marks the level dirty)
    edited: bool,
    /// screen rects of the drawn objects (last frame), to start a drag on the selected one
    last_hits: Vec<(usize, egui::Rect)>,
    drag_accum: egui::Vec2,
    /// dragging a walk path point: (object, point, its offset at the start, pointer travel, objects before)
    path_drag: Option<(usize, usize, [f32; 3], egui::Vec2, Vec<Obj2D>)>,
    /// other objects that move with the selection (the copies of a character in other level groups)
    pub follow: Vec<usize>,
}

impl Default for View2D {
    fn default() -> Self {
        Self {
            // DQXI_EDITOR_2D=1 opens levels in the 2D view (like DQXI_EDITOR_MAP / _SELECT for scripted checks)
            on: std::env::var("DQXI_EDITOR_2D").is_ok_and(|v| v == "1"),
            time: "daytime".into(),
            doc: None,
            loaded_for: String::new(),
            map_tex: None,
            map_key: String::new(),
            sprites: HashMap::new(),
            walk: HashMap::new(),
            sprite_table: None,
            sprite_frames: HashMap::new(),
            sprite_anims: HashMap::new(),
            sprite_names: Vec::new(),
            animate: true,
            show_effects: true,
            fx_png: String::new(),
            fx_speed: 1.0,
            fx_alpha: 1.0,
            fx_note: None,
            zoom: 1.0,
            pan: egui::Vec2::ZERO,
            fit: true,
            canvas: egui::Vec2::ZERO,
            fit_size: egui::Vec2::ZERO,
            user_moved: false,
            pending_focus: None,
            selected: None,
            show_actors: true,
            show_triggers: true,
            show_monsters: true,
            show_points: false,
            show_labels: false,
            group: None,
            dim_other_groups: false,
            original: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            tool: match std::env::var("DQXI_EDITOR_2D_TOOL").as_deref() {
                Ok("tiles") => Tool2D::Tiles,
                Ok("collision") => Tool2D::Collision,
                _ => Tool2D::Objects,
            },
            show_gimmicks: true,
            show_collision: false,
            tiles: None,
            grids: Vec::new(),
            layer: 0,
            tile_tool: TileTool::Paint,
            stamp: (1, vec![0]),
            stamp_base: true,
            sel: None,
            sel_anchor: None,
            moving: None,
            hover_cell: None,
            last_paint: None,
            stroke_tiles: Vec::new(),
            stroke_cells: Vec::new(),
            show_grid: true,
            dock_open: true,
            tileset_window: false,
            tileset_zoom: 28.0,
            recent: std::collections::VecDeque::new(),
            sheet_sel: None,
            sheet_anchor: None,
            sheet_cache: None,
            sheet_gen: 0,
            ctx_slot: None,
            note: None,
            other: None,
            thumbs: Vec::new(),
            thumbs_dirty: true,
            rect_anchor: None,
            last_click: None,
            coll_grid: None,
            coll_value: BLOCKED,
            coll_tool: CollTool::Paint,
            coll_filter: CollFilter::All,
            coll_drag: None,
            coll_place_anchor: None,
            coll_paint_tiles: true,
            coll_style: 0,
            fx_picker_open: false,
            fx_picker_anchor: None,
            fx_picker_filter: String::new(),
            fx_picker_anim: true,
            drag: None,
            edited: false,
            last_hits: Vec::new(),
            drag_accum: egui::Vec2::ZERO,
            path_drag: None,
            follow: Vec::new(),
        }
    }
}

fn num(v: &serde_json::Value, k: &str) -> Option<i64> {
    v.get(k).and_then(|x| x.as_i64())
}

fn parse_objects(list: &serde_json::Value) -> Vec<Obj2D> {
    list.as_array()
        .map(|a| {
            a.iter()
                .map(|o| {
                    let x = num(o, "x");
                    let y = num(o, "y");
                    Obj2D {
                        kind: o["kind"].as_str().unwrap_or("").to_string(),
                        x: x.unwrap_or(0) as f32,
                        y: y.unwrap_or(0) as f32,
                        w: num(o, "w").unwrap_or(1).max(1) as f32,
                        h: num(o, "h").unwrap_or(1).max(1) as f32,
                        entity_id: num(o, "entity_id"),
                        facing: num(o, "facing"),
                        destination_map: num(o, "destination_map"),
                        locator: num(o, "locator"),
                        group: num(o, "group").unwrap_or(0),
                        work: num(o, "work").or_else(|| num(o, "group")).unwrap_or(0),
                        party_member: num(o, "party_member"),
                        camp_prop: num(o, "camp_prop"),
                        props: o.get("props").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default(),
                        array: o["array"].as_str().unwrap_or("").to_string(),
                        index: num(o, "index").unwrap_or(0),
                        record_offset: o["record_offset"].as_str().unwrap_or("").to_string(),
                        has_position: x.is_some() && y.is_some(),
                        fields: o["fields"]
                            .as_object()
                            .map(|f| f.iter().filter_map(|(k, v)| Some((k.clone(), v.as_u64()? as u32))).collect())
                            .unwrap_or_default(),
                        label: o["label"].as_str().unwrap_or("").to_string(),
                        sprite: o["sprite"].as_str().filter(|s| !s.is_empty()).map(str::to_owned),
                        drop_row: num(o, "drop_row"),
                        glitter_row: num(o, "glitter_row"),
                        glitter_item: num(o, "glitter_item"),
                        book_item: num(o, "book_item"),
                        sign_word: num(o, "sign_word"),
                        deleted: o["deleted"].as_bool().unwrap_or(false),
                        new_from: o["new_from"].as_str().map(str::to_owned),
                        sprite_id: num(o, "sprite_id"),
                        variant: num(o, "variant"),
                        level: num(o, "level"),
                        time: num(o, "time"),
                        npc_path: o.get("npc_path").and_then(|v| serde_json::from_value(v.clone()).ok()),
                        path_read: o["npc_path_read"].as_bool().unwrap_or(false),
                    }
                })
                .map(|mut o: Obj2D| {
                    // exits of scene2d.json files written before the destination word became editable
                    if o.kind == "exit" && o.fields.is_empty() && o.array == "+0x50" {
                        o.fields = vec![("destination_map".into(), 0x10), ("locator".into(), 0x12)];
                    }
                    o
                })
                .collect()
        })
        .unwrap_or_default()
}

fn load_doc(root: &Path, level: &str) -> Option<(Doc2D, Vec<CollGrid>)> {
    let text = std::fs::read_to_string(root.join("game_assets/maps").join(level).join("scene2d.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let map = &v["map"];
    let objects = parse_objects(&v["objects"]);
    let grids = CollGrid::parse(&v["collision"]);
    Some((Doc2D {
        level: level.to_string(),
        background: v["background"].as_str().map(str::to_owned),
        times: v["times"].as_array().map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect()).unwrap_or_default(),
        width: map["width"].as_f64().unwrap_or(0.0) as f32,
        height: map["height"].as_f64().unwrap_or(0.0) as f32,
        objects,
    }, grids))
}

/// First frame of a gimmick sheet: four frames in a strip (pots, double doors), two side by side (chests, dressers,
/// plus the 32x32 2-frame wardrobe g0040 / drawer g0042 sheets) or a single picture (doors, signs, books, cupboards g0047).
fn gimmick_frame(name: &str, size: [usize; 2]) -> (egui::Rect, egui::Vec2) {
    let (w, h) = (size[0] as f32, size[1] as f32);
    let two_in_square = w == h && w >= 32.0 && matches!(anim2d::stem(name), "g0040" | "g0042");
    let fw = if w >= 4.0 * h {
        w / 4.0
    } else if two_in_square || w == 2.0 * h {
        w / 2.0
    } else {
        w
    };
    (egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(fw / w, 1.0)), egui::vec2(fw, h))
}

/// What a gimmick holds, as text ("" when it holds nothing by itself).
fn gimmick_text(o: &Obj2D) -> String {
    if let Some(row) = o.drop_row {
        return crate::ui::panels::editor::drop_contents(row).unwrap_or_else(|| format!("drop row {row}"));
    }
    if let Some(row) = o.glitter_row {
        if let Some(s) = crate::ui::panels::loot_ui::describe_glitter_row(row) {
            return s;
        }
        return match o.glitter_item {
            Some(item) => format!("{} (glitter row {row})", crate::ui::panels::editor::item_name(item as u32)),
            None => format!("random materials of the area (glitter row {row})"),
        };
    }
    if let Some(item) = o.book_item {
        return crate::ui::panels::loot_ui::describe_book_item(item);
    }
    if let Some(w) = o.sign_word {
        let id = (w >> 8) & 0xFF;
        return if id == 255 { "empty sign".into() } else { format!("sign text #{id}") };
    }
    String::new()
}

fn push_tile(stroke: &mut Vec<(usize, u16, u16)>, c: (usize, u16, u16)) {
    match stroke.iter_mut().find(|s| s.0 == c.0) {
        Some(s) => s.2 = c.2,
        None => stroke.push(c),
    }
}

fn load_sprite_table(root: &Path) -> HashMap<i32, Vec<String>> {
    let mut all = game_sprite_table(root);
    for o in super::shopkeeper::read(root) {
        if let (Some(rows), Ok(id), Ok(like)) = (all.get_mut(&(o.region - 1)), usize::try_from(o.id), usize::try_from(o.like))
            && let (true, Some(s)) = (id < rows.len(), rows.get(like).cloned())
        {
            rows[id] = s;
        }
    }
    all
}

fn game_sprite_table(root: &Path) -> HashMap<i32, Vec<String>> {
    std::fs::read_to_string(root.join("game_assets/maps/sprites2d.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("npc_sprites").and_then(|o| o.as_object()).cloned())
        .map(|o| {
            o.into_iter()
                .filter_map(|(k, v)| {
                    let rows = v.as_array()?.iter().map(|s| s.as_str().unwrap_or("").to_string()).collect();
                    Some((k.parse().ok()?, rows))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn load_sprite_frames(root: &Path) -> HashMap<String, [f32; 4]> {
    std::fs::read_to_string(root.join("game_assets/maps/sprites2d.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("frames").and_then(|o| o.as_object()).cloned())
        .map(|o| {
            o.into_iter()
                .filter_map(|(k, v)| {
                    let a = v.as_array()?;
                    let n = |i: usize| a.get(i).and_then(|x| x.as_f64()).map(|x| x as f32);
                    Some((k, [n(0)?, n(1)?, n(2)?, n(3)?]))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The game's first frame of a sheet (from its .bspa) as (UV rect, frame size), else the size guess `fallback`.
fn sheet_frame(
    frames: &HashMap<String, [f32; 4]>,
    name: &str,
    size: [usize; 2],
    fallback: impl FnOnce(&str, [usize; 2]) -> (egui::Rect, egui::Vec2),
) -> (egui::Rect, egui::Vec2) {
    let (w, h) = (size[0] as f32, size[1] as f32);
    match frames.get(name) {
        Some(&[x, y, fw, fh]) if w > 0.0 && h > 0.0 => {
            (egui::Rect::from_min_max(egui::pos2(x / w, y / h), egui::pos2((x + fw) / w, (y + fh) / h)), egui::vec2(fw, fh))
        }
        _ => fallback(name, size),
    }
}

fn load_texture(ctx: &egui::Context, path: &Path, key: &str) -> Option<egui::TextureHandle> {
    let image = crate::utils::decode_image(path, None).ok()?;
    // pixel art: no smoothing
    Some(ctx.load_texture(key, image, egui::TextureOptions::NEAREST))
}

/// First frame of a sprite sheet (UV rect, frame size in pixels). Most sheets are rows of 16x32 frames
/// (504 of 984 are 128x32); square sheets of 64 px and more hold 2x2 bigger frames.
/// The walk row of a character sheet: the first row of frames, one direction after another clockwise from "up"
/// (16 frames = 8 directions x 2 steps, 8 frames = 4 directions x 2 steps). Seen on p0101a (Erik), p0201a, n3001a,
/// m0401a; some sheets leave the left-facing frames empty (the game mirrors the right ones) or hold only a few
/// frames (m1101a: front only).
pub(crate) struct WalkRow {
    fw: f32,
    fh: f32,
    /// per slot of the row: has pixels
    filled: Vec<bool>,
}

impl WalkRow {
    fn of(img: &egui::ColorImage, bspa: Option<&[f32; 4]>) -> Option<Self> {
        let [w, h] = img.size;
        if h < 16 || h > 64 || w < 64 {
            return None;
        }
        let alpha_col = |x: usize, rows: usize| (0..rows.min(h)).filter(|y| img.pixels[y * w + x].a() > 0).count();
        let (fw, fh) = match bspa {
            // an animation frame in the top row gives the size
            Some(&[_, y, fw, fh]) if y == 0.0 && fw >= 8.0 => (fw as usize, fh as usize),
            _ => {
                let fh = h.min(32);
                // 32 px frames: their middles (16, 48, ...) are inside a body, while 16 px frames meet there
                let mid: usize = (0..w / 32).map(|k| alpha_col(k * 32 + 16, fh) + alpha_col(k * 32 + 15, fh)).sum();
                let edge: usize = (0..w / 32).map(|k| alpha_col(k * 32, fh) + alpha_col(k * 32 + 31, fh)).sum();
                (if w % 32 == 0 && mid > 3 * edge.max(4) { 32 } else { 16 }, fh)
            }
        };
        let slots = w / fw.max(1);
        if slots < 4 || fh > h {
            return None;
        }
        let filled = (0..slots).map(|k| (0..fh).any(|y| (k * fw..(k + 1) * fw).any(|x| img.pixels[y * w + x].a() > 0))).collect();
        Some(Self { fw: fw as f32, fh: fh as f32, filled })
    }

    /// UV rect (mirrored when the left-facing frame is borrowed from the right one), frame size, and whether
    /// this facing has a 2-step idle march (`slot` and `slot + 1`). `facing` high byte is 0..7 clockwise from up
    /// (0 up, 2 right, 4 down, 6 left); `step` is 0 or 1.
    fn frame(&self, facing: i64, size: [usize; 2], step: usize) -> (egui::Rect, egui::Vec2, bool) {
        let dir = ((facing >> 8) & 7) as usize;
        let slots = self.filled.len();
        let slot_of = |d: usize| if slots >= 16 { d * 2 } else { (d / 2) * 2 };
        let ok = |k: usize| self.filled.get(k).copied().unwrap_or(false);
        let (base_slot, mirror) = if ok(slot_of(dir)) {
            (slot_of(dir), false)
        } else if ok(slot_of((8 - dir) % 8)) {
            (slot_of((8 - dir) % 8), dir != 0 && dir != 4)
        } else if ok(slot_of(4)) {
            (slot_of(4), false)
        } else {
            ((0..slots).find(|k| ok(*k)).unwrap_or(0), false)
        };
        let has_step = base_slot % 2 == 0 && ok(base_slot + 1);
        let slot = if has_step && (step & 1) == 1 { base_slot + 1 } else { base_slot };
        let (w, h) = (size[0] as f32, size[1] as f32);
        let (u0, u1) = (slot as f32 * self.fw / w, (slot + 1) as f32 * self.fw / w);
        let (u0, u1) = if mirror { (u1, u0) } else { (u0, u1) };
        (egui::Rect::from_min_max(egui::pos2(u0, 0.0), egui::pos2(u1, self.fh / h)), egui::vec2(self.fw, self.fh), has_step)
    }
}

/// UV rects of a character sheet's front and back, and the frame size. None for sheets that are no walk row.
pub(super) fn front_and_back(img: &egui::ColorImage, bspa: Option<&[f32; 4]>) -> Option<([egui::Rect; 2], egui::Vec2)> {
    let row = WalkRow::of(img, bspa)?;
    let ((front, size, _), (back, ..)) = (row.frame(4 << 8, img.size, 0), row.frame(0, img.size, 0));
    Some(([front, back], size))
}

fn first_frame(size: [usize; 2]) -> (egui::Rect, egui::Vec2) {
    let (w, h) = (size[0] as f32, size[1] as f32);
    let (fw, fh) = if h <= 32.0 {
        (16f32.min(w), h)
    } else if w <= 32.0 {
        (w, 32f32.min(h))
    } else {
        (w / (w / (h / 2.0)).max(1.0).round().max(1.0), h / 2.0)
    };
    let fw = fw.min(w).max(1.0);
    (egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(fw / w, fh / h)), egui::vec2(fw, fh))
}

impl View2D {
    /// Level of the open 2D document and the selected object (for the Inspector's script links).
    pub fn picked(&self) -> Option<(String, Option<Obj2D>)> {
        let doc = self.doc.as_ref()?;
        Some((doc.level.clone(), self.selected.and_then(|i| doc.objects.get(i)).cloned()))
    }

    #[cfg(test)]
    pub fn has_grid(&self) -> bool {
        !self.grids.is_empty()
    }

    /// The hero fits on the ground here.
    fn free(&self, x: i64, y: i64) -> bool {
        let ground = |g: &&CollGrid| g.depth == 0 && g.grid_type == 0;
        let open = |x: i64| {
            self.grids.iter().filter(ground).any(|g| {
                let (cx, cy) = (x - g.x as i64, y - g.y as i64);
                (0..g.w as i64).contains(&cx) && (0..g.h as i64).contains(&cy) && g.flags[cy as usize * g.w + cx as usize] & BLOCKED == 0
            })
        };
        // the hero is two cells wide
        open(x) && open(x + 1)
    }

    /// Cells that can be walked to from an arrival point. Free cells are also behind walls and around the map.
    fn walked(&self) -> std::collections::HashSet<[i64; 2]> {
        let objects = self.doc.as_ref().map(|d| d.objects.as_slice()).unwrap_or_default();
        let mut walked = std::collections::HashSet::new();
        let mut open: Vec<[i64; 2]> = objects.iter().filter(|o| !o.deleted && o.has_position && o.kind == "trigger").map(|o| [o.x as i64, o.y as i64]).filter(|c| self.free(c[0], c[1])).collect();
        while let Some([x, y]) = open.pop() {
            if walked.insert([x, y]) {
                open.extend([[x + 1, y], [x - 1, y], [x, y + 1], [x, y - 1]].into_iter().filter(|c| !walked.contains(c) && self.free(c[0], c[1])));
            }
        }
        walked
    }

    #[cfg(test)]
    pub fn test_walked(&self) -> std::collections::HashSet<[i64; 2]> {
        self.walked()
    }

    /// Cell for a test run: below the selected object, else in the middle of the view. With the object's name.
    pub fn play_cell(&self) -> Option<([usize; 2], Option<String>)> {
        let objects = self.doc.as_ref().map(|d| d.objects.as_slice()).unwrap_or_default();
        let chosen = self.selected.and_then(|i| objects.get(i)).filter(|o| !o.deleted && o.has_position);
        let ground = |g: &&CollGrid| g.depth == 0 && g.grid_type == 0;
        let want = match chosen {
            Some(o) if o.kind == "trigger" => [o.x as i64, o.y as i64],
            Some(o) => [o.x as i64, o.y as i64 + 2],
            None => {
                let middle = (self.canvas * 0.5 - self.pan) / (self.zoom.max(0.01) * 8.0);
                [middle.x as i64, middle.y as i64]
            }
        };
        let taken = |x: i64, y: i64| chosen.is_some_and(|o| o.kind != "trigger" && (o.x as i64 - x).abs() < 2 && (o.y as i64 - y).abs() < 2);
        let far = |x: i64, y: i64, to: [i64; 2]| (x - to[0]).pow(2) + (y - to[1]).pow(2);
        let walked = self.walked();
        let nearest = |cells: &mut dyn Iterator<Item = [i64; 2]>| cells.filter(|c| !taken(c[0], c[1])).min_by_key(|c| (far(c[0], c[1], want), *c));
        let best = nearest(&mut walked.iter().copied()).or_else(|| {
            let cells = self.grids.iter().filter(ground).flat_map(|g| (0..g.h).flat_map(move |y| (0..g.w).map(move |x| [(g.x + x) as i64, (g.y + y) as i64])));
            nearest(&mut cells.filter(|c| self.free(c[0], c[1])))
        });
        let [x, y] = best.unwrap_or(want);
        Some(([x.max(0) as usize, y.max(0) as usize], chosen.map(|o| if o.label.is_empty() { o.kind.replace('_', " ") } else { o.label.clone() })))
    }

    pub fn has_data(root: &Path, level: &str) -> bool {
        root.join("game_assets/maps").join(level).join("scene2d.json").is_file()
    }

    pub fn shows(&self, level: &str) -> bool {
        self.loaded_for == level
    }

    /// The level as it is on disk, with the view on its middle: for a test run without the 2D view.
    pub fn from_files(root: &Path, level: &str) -> Option<View2D> {
        let (doc, mut grids) = load_doc(root, level)?;
        CollGrid::enrich_from_dmap(&mut grids, root, level);
        let size = grids.iter().fold([0, 0], |s, g| [s[0].max(g.x + g.w), s[1].max(g.y + g.h)]);
        let mut v = View2D { loaded_for: level.into(), doc: Some(doc), grids, ..Default::default() };
        v.pan = v.canvas * 0.5 - egui::vec2(size[0] as f32, size[1] as f32) * (v.zoom.max(0.01) * 4.0);
        Some(v)
    }

    pub(crate) fn ensure(&mut self, ctx: &egui::Context, root: &Path, level: &str, drafts: &super::editor::Drafts) {
        if self.loaded_for != level {
            self.loaded_for = level.to_string();
            let (doc, grids) = match load_doc(root, level) {
                Some((d, g)) => (Some(d), g),
                None => (None, Vec::new()),
            };
            self.doc = doc;
            self.grids = grids;
            CollGrid::enrich_from_dmap(&mut self.grids, root, level);
            self.tiles = None;
            self.sel = None;
            self.moving = None;
            self.layer = 0;
            self.coll_grid = None;
            self.coll_tool = CollTool::Paint;
            self.coll_drag = None;
            // Default to Ground (L0) when a map has multiple elevations so overlapping rooftops don't pile up
            let has_multi_levels = self.grids.iter().any(|g| g.grid_type == 0 && g.depth != 0);
            self.coll_filter = if has_multi_levels { CollFilter::Level(0) } else { CollFilter::All };
            self.recent.clear();
            self.sheet_sel = None;
            self.sheet_anchor = None;
            self.sheet_cache = None;
            self.note = None;
            self.other = None;
            self.thumbs.clear();
            self.thumbs_dirty = true;
            self.rect_anchor = None;
            self.last_click = None;
            self.stamp = (1, vec![0]);
            self.stamp_base = true;
            self.stroke_tiles.clear();
            self.stroke_cells.clear();
            self.original = self.doc.as_ref().map(|d| d.objects.clone()).unwrap_or_default();
            self.undo.clear();
            self.redo.clear();
            self.drag = None;
            // 2D edits made earlier: unsaved ones of a level that was in the background, else the project file's
            let project = drafts.project(root, level);
            let saved = Some(parse_objects(&project["level2d"]["objects"])).filter(|o| !o.is_empty());
            if let (Some(doc), Some(mut saved)) = (self.doc.as_mut(), saved) {
                // projects saved before gimmicks were exported lack them: keep the retail ones
                let known: std::collections::HashSet<String> = saved.iter().filter(|o| o.new_from.is_none()).map(|o| o.record_offset.clone()).collect();
                saved.extend(doc.objects.iter().filter(|o| !known.contains(&o.record_offset)).cloned());
                doc.objects = saved;
            }
            // Enrich 2D signboards (+0x158) with their u16 at +0x18 (high byte = sign text id in region book_ie),
            // running after project load so saved projects from before sign_word existed still get it.
            if let Ok(raw) = std::fs::read(root.join("game_data/packs/level2d").join(level).join("level2d.bxon")) {
                let enrich = |list: &mut [Obj2D]| {
                    for o in list {
                        if o.kind == "gimmick" && o.array == "+0x158" && o.sign_word.is_none()
                            && let Ok(off) = usize::from_str_radix(o.record_offset.trim_start_matches("0x"), 16)
                            && let Some(bytes) = raw.get(off + 0x18..off + 0x1A)
                        {
                            o.sign_word = Some(u16::from_le_bytes([bytes[0], bytes[1]]) as i64);
                            if !o.fields.iter().any(|(n, _)| n == "sign_word") {
                                o.fields.push(("sign_word".into(), 0x18));
                            }
                        }
                    }
                };
                enrich(&mut self.original);
                if let Some(doc) = self.doc.as_mut() {
                    enrich(&mut doc.objects);
                }
                // characters' walk paths (actor +0x10), unless the project already holds the edited ones
                let paths = |list: &mut [Obj2D]| {
                    for o in list.iter_mut().filter(|o| o.kind == "actor" && o.party_member.is_none() && o.new_from.is_none() && !o.path_read) {
                        if let Ok(off) = usize::from_str_radix(o.record_offset.trim_start_matches("0x"), 16) {
                            o.npc_path = dqxi_formats::npc_path::read(&raw, off, dqxi_formats::npc_path::Dim::D2);
                            o.path_read = true;
                        }
                    }
                };
                paths(&mut self.original);
                if let Some(doc) = self.doc.as_mut() {
                    paths(&mut doc.objects);
                }
            }
            // the editable tile map of the background, with the tile and collision edits saved in the project
            if let Some(bg) = self.doc.as_ref().and_then(|d| d.background.clone()) {
                self.tiles = TileMap::load(ctx, root, &bg, &self.time);
            }
            if let (Some(map), Some(list)) = (self.tiles.as_mut(), project["level2d"]["new_chips"].as_array()) {
                // tiles created in the editor come back in their saved order, so the saved chip ids fit again
                for c in list {
                    let get = |i: usize| c.get(i).and_then(|v| v.as_u64()).unwrap_or(0) as u8;
                    map.chips.push([get(0), get(1), get(2), get(3), get(4)]);
                }
            }
            // start with the ground tile the map uses most (chip 0 is often black void)
            if let Some(map) = self.tiles.as_ref()
                && map.layers.first().is_some_and(|l| l.base)
            {
                let g = map.geom(0);
                let mut count: HashMap<u16, usize> = HashMap::new();
                for c in &map.ids[..(g.cols * g.rows).min(map.ids.len())] {
                    *count.entry(*c).or_default() += 1;
                }
                let blank_chip = |c: u16| {
                    map.chip_parts(c)
                        .is_none_or(|(col, row, _)| crate::ui::panels::editor2d_map::tile_blank(&map.slot_pixels(true, col as usize, row as usize)))
                };
                if let Some((chip, _)) = count.into_iter().filter(|(c, _)| *c != EMPTY && !blank_chip(*c)).max_by_key(|(c, n)| (*n, std::cmp::Reverse(*c))) {
                    self.stamp = (1, vec![chip]);
                }
            }
            if let (Some(map), Some(list)) = (self.tiles.as_mut(), project["level2d"]["sheet_tiles"].as_array()) {
                // tiles drawn into free sheet slots (imported pictures, tiles of other maps)
                for t in list {
                    let get = |k: &str| t[k].as_u64().unwrap_or(0) as usize;
                    let (size, base) = (get("size"), t["kind"].as_str() == Some("rgb"));
                    let raw: Vec<u8> = t["rgba"].as_str().map(|h| (0..h.len() / 2).filter_map(|i| u8::from_str_radix(h.get(2 * i..2 * i + 2)?, 16).ok()).collect()).unwrap_or_default();
                    if size == if base { 16 } else { 8 } && raw.len() == size * size * 4 {
                        let px: Vec<egui::Color32> = raw.chunks_exact(4).map(|c| egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])).collect();
                        map.put_slot(ctx, base, get("col") as u8, get("row") as u8, &px);
                    }
                }
            }
            if let (Some(map), Some(list)) = (self.tiles.as_mut(), project["level2d"]["tiles"].as_array()) {
                for t in list {
                    if let (Some(i), Some(v)) = (t["index"].as_u64(), t["value"].as_u64()) {
                        map.set_index(i as usize, v as u16);
                    }
                }
            }
            if let Some(list) = project["level2d"]["cells"].as_array() {
                for c in list {
                    if let (Some(g), Some(cell), Some(v)) = (c["grid"].as_u64(), c["cell"].as_u64(), c["value"].as_u64())
                        && let Some(grid) = self.grids.iter_mut().find(|x| !x.is_new && x.index == g as usize) {
                            grid.set(cell as usize, v as u8);
                        }
                }
            }
            if let Some(list) = project["level2d"]["grid_edits"].as_array() {
                for e in list {
                    if let Some(idx) = e["index"].as_u64()
                        && let Some(grid) = self.grids.iter_mut().find(|x| !x.is_new && x.index == idx as usize)
                    {
                        if let Some(v) = e["x"].as_u64() { grid.x = v as usize; }
                        if let Some(v) = e["y"].as_u64() { grid.y = v as usize; }
                        if let Some(v) = e["depth"].as_u64() { grid.depth = v as u16; }
                        if let Some(v) = e["grid_type"].as_u64() { grid.grid_type = v as u16; }
                        if let Some(v) = e["sub"].as_u64() { grid.sub = v as u16; }
                        if let Some(v) = e["from_depth"].as_u64() { grid.from_depth = Some(v as u16); }
                        if let Some(v) = e["to_depth"].as_u64() { grid.to_depth = Some(v as u16); }
                    }
                }
            }
            if let Some(list) = project["level2d"]["new_grids"].as_array() {
                let mut parsed = CollGrid::parse(&serde_json::Value::Array(list.clone()));
                for g in &mut parsed {
                    g.is_new = true;
                    g.index = self.grids.len();
                    self.grids.push(std::mem::replace(g, CollGrid::new_drop_ledge(0, 0, 0, 0, 2, 2)));
                }
            }
            self.selected = std::env::var("DQXI_EDITOR_2D_SELECT").ok().and_then(|v| v.parse().ok());
            self.fit = true;
            // When a 2D map has multiple story groups containing actors (e.g. Cobblestone), default to the first
            // actor group instead of stacking every story phase on top of each other.
            self.group = if self.selected.is_some() {
                None
            } else {
                self.doc.as_ref().and_then(|d| {
                    let mut ag: Vec<i64> = d.objects.iter().filter(|o| !o.deleted && o.kind == "actor").map(|o| o.group).collect();
                    ag.sort();
                    ag.dedup();
                    (ag.len() > 1).then(|| ag[0])
                })
            };
            if let Some(doc) = &self.doc {
                // DQXI_EDITOR_2D_TIME=night opens the map at that time of day (scripted checks)
                if let Ok(t) = std::env::var("DQXI_EDITOR_2D_TIME")
                    && doc.times.contains(&t) {
                        self.time = t;
                    }
                if !doc.times.contains(&self.time) {
                    self.time = doc.times.first().cloned().unwrap_or_else(|| "daytime".into());
                }
            }
        }
        if self.sprite_table.is_none() {
            self.sprite_table = Some(load_sprite_table(root));
            self.sprite_frames = load_sprite_frames(root);
            self.sprite_anims = anim2d::load_sprite_anims(root);
            self.sprite_names = anim2d::load_sprite_names(root);
        }
        let Some(doc) = &self.doc else { return };
        let Some(bg) = &doc.background else {
            self.map_tex = None;
            return;
        };
        let key = format!("{bg}_{}", self.time);
        if let Some(map) = self.tiles.as_mut() {
            if map.time != self.time {
                self.thumbs_dirty = true;
                self.sheet_gen += 1;
            }
            map.set_time(ctx, root, &self.time);
            return;
        }
        if self.map_key != key {
            self.map_key = key.clone();
            self.map_tex = load_texture(ctx, &root.join("game_assets/textures/2d_maps").join(format!("{key}.png")), &format!("map2d/{key}"));
        }
    }

    fn sprite_name(&self, region: i32, id: i64) -> Option<&str> {
        let s = self.sprite_table.as_ref()?.get(&region)?.get(usize::try_from(id).ok()?)?;
        (!s.is_empty()).then_some(s.as_str())
    }

    fn sprite(&mut self, ctx: &egui::Context, root: &Path, name: &str) -> Option<egui::TextureHandle> {
        if !self.sprites.contains_key(name) {
            // one-texture sheets are <name>.png; a sheet with several textures is a folder <name>/<texture>.png
            let dir = root.join("game_assets/textures/2d_sprites");
            let path = [dir.join(format!("{name}.png")), dir.join(name).join(format!("{name}.png"))].into_iter().find(|p| p.is_file()).or_else(|| {
                let mut pngs: Vec<_> = std::fs::read_dir(dir.join(name)).ok()?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "png")).collect();
                pngs.sort();
                pngs.into_iter().next()
            });
            let tex = path.as_ref().and_then(|p| load_texture(ctx, p, &format!("sprite2d/{name}")));
            let row = path.as_ref().and_then(|p| crate::utils::decode_image(p, None).ok()).and_then(|img| WalkRow::of(&img, self.sprite_frames.get(name)));
            self.walk.insert(name.to_string(), row);
            self.sprites.insert(name.to_string(), tex);
        }
        self.sprites.get(name).cloned().flatten()
    }

    // -- editing ---------------------------------------------------------------------------------------------
    /// Is the character in the 2D version of the level? `None` while that is not open.
    pub(super) fn has_person(&self, id: i64) -> Option<bool> {
        self.doc.as_ref().map(|d| d.objects.iter().any(|o| !o.deleted && o.kind == "actor" && o.entity_id == Some(id)))
    }

    pub(super) fn select_person(&mut self, id: i64) {
        self.selected = self.doc.as_ref().and_then(|d| d.objects.iter().position(|o| o.kind == "actor" && o.entity_id == Some(id)));
    }

    pub(super) fn forget_sprites(&mut self) {
        self.sprite_table = None;
    }

    /// The selected character, and the same one at this spot at other moments of the story, become another one.
    pub(super) fn swap_person(&mut self, was: i64, new: i64) {
        let Some(at) = self.selected.and_then(|i| self.doc.as_ref()?.objects.get(i)).filter(|o| o.entity_id == Some(was)).map(|o| (o.x, o.y)) else { return };
        self.snapshot();
        for o in self.objects_mut().into_iter().flatten().filter(|o| o.kind == "actor" && o.entity_id == Some(was) && (o.x, o.y) == at) {
            o.set("entity_id", new);
        }
    }

    fn objects_mut(&mut self) -> Option<&mut Vec<Obj2D>> {
        self.doc.as_mut().map(|d| &mut d.objects)
    }

    fn snapshot(&mut self) {
        if let Some(objs) = self.doc.as_ref().map(|d| d.objects.clone()) {
            self.undo.push(Step::Objects(objs));
            self.redo.clear();
        }
        self.edited = true;
    }

    /// Applies a step backwards (`back`) or forwards and returns the step that reverses it.
    fn apply_step(&mut self, step: Step, back: bool) -> Step {
        match step {
            Step::Objects(objs) => match self.doc.as_mut() {
                Some(doc) => {
                    let other = std::mem::replace(&mut doc.objects, objs);
                    self.selected = self.selected.filter(|i| *i < doc.objects.len());
                    Step::Objects(other)
                }
                None => Step::Objects(objs),
            },
            Step::Tiles(list) => {
                self.thumbs_dirty = true;
                if let Some(map) = self.tiles.as_mut() {
                    for (i, old, new) in &list {
                        map.set_index(*i, if back { *old } else { *new });
                    }
                }
                Step::Tiles(list)
            }
            Step::Cells(list) => {
                for (g, cell, old, new) in &list {
                    if let Some(grid) = self.grids.get_mut(*g) {
                        grid.set(*cell, if back { *old } else { *new });
                    }
                }
                Step::Cells(list)
            }
        }
    }

    /// Ends a paint stroke: one undo step per stroke.
    fn commit_strokes(&mut self) {
        if !self.stroke_tiles.is_empty() {
            self.thumbs_dirty = true;
            self.undo.push(Step::Tiles(std::mem::take(&mut self.stroke_tiles)));
            self.redo.clear();
            self.edited = true;
        }
        if !self.stroke_cells.is_empty() {
            self.undo.push(Step::Cells(std::mem::take(&mut self.stroke_cells)));
            self.redo.clear();
            self.edited = true;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn steps(&self) -> usize {
        self.undo.len()
    }

    pub fn clear_redo(&mut self) {
        self.redo.clear();
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        if let Some(step) = self.undo.pop() {
            let other = self.apply_step(step, true);
            self.redo.push(other);
            self.edited = true;
        }
    }

    pub fn redo(&mut self) {
        if let Some(step) = self.redo.pop() {
            let other = self.apply_step(step, false);
            self.undo.push(other);
            self.edited = true;
        }
    }

    /// Takes the "something changed" flag (the editor marks the level dirty).
    pub fn take_edited(&mut self) -> bool {
        std::mem::take(&mut self.edited)
    }

    fn editable(o: &Obj2D) -> bool {
        !o.fields.is_empty()
    }

    pub fn duplicate_selected(&mut self) {
        let Some(i) = self.selected else { return };
        let Some(src) = self.doc.as_ref().and_then(|d| d.objects.get(i)).cloned() else { return };
        if !Self::editable(&src) || src.deleted {
            return;
        }
        self.snapshot();
        let mut copy = src.clone();
        copy.new_from = Some(src.new_from.clone().unwrap_or_else(|| src.record_offset.clone()));
        copy.record_offset = String::new();
        copy.x += 2.0;
        copy.y += 2.0;
        if let Some(objs) = self.objects_mut() {
            objs.push(copy);
            self.selected = Some(objs.len() - 1);
        }
    }

    /// Adds a copy of a record of another level (game_assets/maps/donors2d.json, `dqxi editor-data`),
    /// at the centre of the map, into the container (group) of the selected object or of the group filter.
    pub fn add_from_donor(&mut self, d: &Donor2D) -> Result<(), String> {
        let Some(doc) = self.doc.as_ref() else { return Err("No 2D level loaded".into()) };
        let mut o = parse_objects(&serde_json::Value::Array(vec![d.object.clone()])).pop().ok_or("Bad donor record")?;
        let usable = |a: &&Obj2D| a.new_from.is_none() && a.has_position && !a.record_offset.is_empty() && !a.deleted;
        let anchor_obj = self
            .selected
            .and_then(|i| doc.objects.get(i))
            .filter(usable)
            .or_else(|| doc.objects.iter().filter(usable).find(|a| self.group.is_none_or(|g| a.group == g)))
            .cloned();
        let anchor = anchor_obj.as_ref().map(|a| a.record_offset.clone()).unwrap_or_default();
        o.new_from = Some(format!("import:{}:{}:{}", d.level, o.record_offset, anchor));
        o.record_offset = String::new();
        o.deleted = false;
        if let Some(a) = &anchor_obj {
            o.group = a.group;
            o.work = a.work;
        }
        if o.has_position {
            o.x = (doc.width / 16.0).floor().max(0.0);
            o.y = (doc.height / 16.0).floor().max(0.0);
        }
        // a new effect shows at every time of day until the Inspector says otherwise
        if o.kind == "effect" {
            o.time = Some((o.time.unwrap_or(0) & 0xFF) | 0x300);
            o.label = effect_label(&o);
        }
        // a donor NPC id is a character of another region: start with a character of this level
        if o.kind == "actor" {
            let here = doc.objects.iter().find(|a| a.kind == "actor" && a.party_member.is_none() && a.entity_id.is_some()).and_then(|a| a.entity_id);
            if let Some(id) = here {
                o.entity_id = Some(id);
            }
        }
        self.snapshot();
        if let Some(objs) = self.objects_mut() {
            objs.push(o);
            self.selected = Some(objs.len() - 1);
        }
        Ok(())
    }

    pub fn delete_selected(&mut self) {
        let Some(i) = self.selected else { return };
        let Some(o) = self.doc.as_ref().and_then(|d| d.objects.get(i)).cloned() else { return };
        if !Self::editable(&o) {
            return;
        }
        self.snapshot();
        if let Some(objs) = self.objects_mut() {
            if o.new_from.is_some() {
                objs.remove(i);
            } else {
                objs[i].deleted = true;
            }
        }
        self.selected = None;
    }

    fn revert(&mut self, i: usize) {
        let Some(o) = self.doc.as_ref().and_then(|d| d.objects.get(i)).cloned() else { return };
        let Some(orig) = self.original.iter().find(|r| r.new_from.is_none() && r.record_offset == o.record_offset && o.new_from.is_none()).cloned() else { return };
        self.snapshot();
        if let Some(objs) = self.objects_mut() {
            objs[i] = orig;
        }
    }

    fn original_of(&self, o: &Obj2D) -> Option<&Obj2D> {
        if o.new_from.is_some() {
            return None;
        }
        self.original.iter().find(|r| r.record_offset == o.record_offset)
    }

    fn is_changed(&self, o: &Obj2D) -> bool {
        match self.original_of(o) {
            None => o.new_from.is_some(),
            Some(r) => {
                o.deleted
                    || o.fields.iter().any(|(n, _)| o.get(n) != r.get(n))
                    || o.props.iter().zip(&r.props).any(|(a, b)| a.value != b.value)
                    || o.npc_path != r.npc_path
            }
        }
    }

    /// Moves one object and changes one walk cell (editor_save_tests.rs).
    #[cfg(test)]
    pub(crate) fn test_edit(&mut self) {
        self.doc.as_mut().expect("2D data").objects[0].x += 8.0;
        let grid = self.grids.iter_mut().find(|g| !g.is_new && !g.flags.is_empty()).expect("a walk grid");
        let v = grid.flags[0] ^ 1;
        grid.set(0, v);
    }

    /// The same with an undo step.
    #[cfg(test)]
    pub(crate) fn test_step(&mut self) {
        self.snapshot();
        self.doc.as_mut().expect("2D data").objects[0].x += 8.0;
    }

    /// Whether this view has `level` loaded.
    pub fn holds(&self, level: &str) -> bool {
        self.doc.as_ref().is_some_and(|d| d.level == level)
    }

    pub fn change_count(&self) -> usize {
        self.doc.as_ref().map(|d| d.objects.iter().filter(|o| self.is_changed(o)).count()).unwrap_or(0) + self.tile_changes() + self.cell_changes()
    }

    fn tile_changes(&self) -> usize {
        self.tiles.as_ref().map(|t| t.change_count() + t.custom.len()).unwrap_or(0)
    }

    fn cell_changes(&self) -> usize {
        self.grids.iter().map(CollGrid::change_count).sum()
    }

    /// The `level2d` section of the project file (None when this view holds another level or nothing changed).
    pub fn project_section(&self, level: &str) -> Option<serde_json::Value> {
        let doc = self.doc.as_ref().filter(|d| d.level == level)?;
        let hex = |s: &str| i64::from_str_radix(s.trim_start_matches("0x"), 16).unwrap_or(0);
        let mut edits = Vec::new();
        let mut ops = Vec::new();
        for o in doc.objects.iter().filter(|o| !o.deleted && o.new_from.is_none()) {
            let Some(r) = self.original_of(o) else { continue };
            for (name, rel) in &o.fields {
                if o.get(name) != r.get(name) {
                    edits.push(serde_json::json!({"offset": format!("0x{:X}", hex(&o.record_offset) + *rel as i64), "value": o.get(name), "field": name}));
                }
            }
            // typed values (monster zone encounter ids): absolute file offsets
            for (p, q) in o.props.iter().zip(&r.props) {
                if p.value != q.value {
                    edits.push(serde_json::json!({"offset": p.offset, "value": p.value, "type": p.ty, "field": p.name}));
                }
            }
        }
        for o in doc.objects.iter().filter(|o| !o.deleted) {
            if let Some(src) = &o.new_from {
                let set: std::collections::BTreeMap<String, i64> = o.fields.iter().map(|(n, rel)| (rel.to_string(), o.get(n))).collect();
                match src.strip_prefix("import:") {
                    // "import:<donor level>:<donor offset>:<anchor record of this level>"
                    Some(rest) => {
                        let mut it = rest.split(':');
                        let (donor, off, anchor) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
                        let anchor = if anchor.is_empty() { serde_json::Value::Null } else { serde_json::Value::from(anchor) };
                        let mut op = serde_json::json!({"op": "import", "donor": donor, "offset": off, "anchor": anchor, "set": set});
                        // 2D path points are offsets from the character, so a donor's path still fits: only an edited one is written
                        if o.npc_path.is_some() {
                            op["path"] = serde_json::to_value(&o.npc_path).unwrap_or_default();
                        }
                        ops.push(op);
                    }
                    None => {
                        let mut op = serde_json::json!({"op": "duplicate", "offset": src, "set": set});
                        let source = self.original.iter().find(|r| &r.record_offset == src).and_then(|r| r.npc_path.clone());
                        if o.kind == "actor" && o.npc_path != source {
                            op["path"] = serde_json::to_value(&o.npc_path).unwrap_or_default();
                        }
                        ops.push(op);
                    }
                }
            }
        }
        for o in doc.objects.iter().filter(|o| o.deleted && o.new_from.is_none()) {
            ops.push(serde_json::json!({"op": "delete", "offset": o.record_offset}));
        }
        // characters' walk paths last (records moved by the operations above are followed)
        for o in doc.objects.iter().filter(|o| !o.deleted && o.new_from.is_none() && o.kind == "actor") {
            if let Some(r) = self.original_of(o)
                && r.npc_path != o.npc_path
            {
                ops.push(serde_json::json!({"op": "npc_path", "offset": o.record_offset, "path": o.npc_path}));
            }
        }
        let (new_chips, remap) = self.tiles.as_ref().map(TileMap::new_chips).unwrap_or_default();
        let tiles: Vec<serde_json::Value> = self
            .tiles
            .as_ref()
            .map(|t| t.changed().into_iter().map(|(i, v)| serde_json::json!({"index": i, "value": remap.get(&v).copied().unwrap_or(v)})).collect())
            .unwrap_or_default();
        let cells: Vec<serde_json::Value> = self
            .grids
            .iter()
            .filter(|g| !g.is_new)
            .flat_map(|g| {
                g.flags.iter().zip(&g.original).enumerate().filter(|(_, (a, b))| a != b).map(move |(c, (a, _))| {
                    serde_json::json!({"offset": g.offset + 2 * c, "value": a, "grid": g.index, "cell": c})
                })
            })
            .collect();
        let grid_edits: Vec<serde_json::Value> = self
            .grids
            .iter()
            .filter(|g| g.meta_changed())
            .map(|g| {
                serde_json::json!({
                    "index": g.index, "x": g.x, "y": g.y, "depth": g.depth,
                    "grid_type": g.grid_type, "sub": g.sub,
                    "from_depth": g.from_depth, "to_depth": g.to_depth,
                })
            })
            .collect();
        let new_grids: Vec<serde_json::Value> = self
            .grids
            .iter()
            .filter(|g| g.is_new)
            .map(|g| {
                serde_json::json!({
                    "index": g.index, "gid": g.gid, "x": g.x, "y": g.y, "w": g.w, "h": g.h,
                    "depth": g.depth, "grid_type": g.grid_type, "sub": g.sub,
                    "from_depth": g.from_depth, "to_depth": g.to_depth,
                    "flags": hex_bytes(&g.flags), "zones": hex_bytes(&g.zones),
                })
            })
            .collect();
        let sheet_tiles: Vec<serde_json::Value> = self
            .tiles
            .as_ref()
            .map(|t| {
                t.custom
                    .iter()
                    .map(|c| {
                        let hex: String = c.pixels.iter().flat_map(|p| p.to_srgba_unmultiplied()).map(|b| format!("{b:02x}")).collect();
                        serde_json::json!({"kind": if c.base { "rgb" } else { "rgba" }, "col": c.col, "row": c.row, "size": if c.base { 16 } else { 8 }, "rgba": hex})
                    })
                    .collect()
            })
            .unwrap_or_default();
        if edits.is_empty() && ops.is_empty() && tiles.is_empty() && cells.is_empty() && grid_edits.is_empty() && new_grids.is_empty() && sheet_tiles.is_empty() {
            return Some(serde_json::Value::Null);
        }
        Some(serde_json::json!({
            "source": format!("game_data/packs/level2d/{level}/level2d.bxon"),
            "background": self.tiles.as_ref().map(|t| t.bg.clone()),
            "tiles": tiles,
            "new_chips": new_chips.iter().map(|c| c.to_vec()).collect::<Vec<_>>(),
            "new_anims": self.tiles.as_ref().map(|t| t.anims[t.retail_anims.min(t.anims.len())..].iter().map(|a| serde_json::json!({
                "len": a.frames.iter().map(|f| f.2).sum::<u32>(), "frames": a.frames.iter().map(|f| [f.0 as u32, f.1 as u32, f.2]).collect::<Vec<_>>()
            })).collect::<Vec<_>>()).unwrap_or_default(),
            "sheet_tiles": sheet_tiles,
            // effect sheets the level shows (Save to mod stages the custom ones: tools/effect2d.py)
            "effect_sheets": doc.objects.iter().filter(|o| !o.deleted && o.kind == "effect").filter_map(|o| o.sprite.clone()).collect::<std::collections::BTreeSet<_>>(),
            "cells": cells,
            "grid_edits": grid_edits,
            "new_grids": new_grids,
            "edits": edits,
            "ops": ops,
            "objects": doc.objects.iter().map(Obj2D::to_json).collect::<Vec<_>>(),
        }))
    }

    /// Party layouts are alternatives (a camp picks one at random), so "All groups" shows only the first one.
    fn hidden_layout(&self, o: &Obj2D) -> bool {
        if self.group.is_some() || (o.party_member.is_none() && o.camp_prop.is_none()) {
            return false;
        }
        let first = self.doc.as_ref().and_then(|d| d.objects.iter().filter(|c| c.party_member.is_some()).map(|c| c.work).min());
        first.is_some_and(|w| w != o.work)
    }

    fn actor_dimmed(&self, o: &Obj2D) -> bool {
        self.dim_other_groups && o.kind == "actor" && self.group.is_some_and(|g| g != o.group)
    }

    fn visible(&self, o: &Obj2D) -> bool {
        let group_hidden = self.group.is_some_and(|g| {
            g != o.group && (o.kind == "actor" || o.party_member.is_some() || o.camp_prop.is_some()) && !(self.dim_other_groups && o.kind == "actor")
        });
        if o.deleted || group_hidden || !o.has_position || self.hidden_layout(o) {
            return false;
        }
        match o.kind.as_str() {
            "monster_zone" => self.show_monsters,
            "actor" => self.show_actors,
            "gimmick" => self.show_gimmicks,
            "trigger" => self.show_triggers,
            "point" => self.show_points,
            "effect" => self.show_effects,
            _ => false,
        }
    }
}

impl View2D {
    pub(crate) fn has_tile_selection(&self) -> bool {
        self.sel.is_some()
    }

    fn has_editable_selection(&self) -> bool {
        self.selected
            .and_then(|i| self.doc.as_ref().and_then(|d| d.objects.get(i)))
            .is_some_and(|o| Self::editable(o) && !o.deleted)
    }

    fn copy_selection(&mut self) {
        let (Some(map), Some([x, y, w, h])) = (self.tiles.as_ref(), self.sel) else { return };
        let mut chips = Vec::with_capacity(w * h);
        for dy in 0..h {
            for dx in 0..w {
                chips.push(map.get(self.layer, x + dx, y + dy));
            }
        }
        let base = map.layers.get(self.layer).is_some_and(|l| l.base);
        self.sheet_sel = None;
        self.set_brush(w, chips, base);
    }

    fn clear_selection(&mut self) {
        let (Some(map), Some([x, y, w, h])) = (self.tiles.as_mut(), self.sel) else { return };
        let blank = map.blank(self.layer);
        for dy in 0..h {
            for dx in 0..w {
                if let Some(c) = map.set(self.layer, x + dx, y + dy, blank) {
                    push_tile(&mut self.stroke_tiles, c);
                }
            }
        }
        self.commit_strokes();
    }

    fn revert_tiles(&mut self) {
        if let Some(map) = self.tiles.as_mut() {
            let list: Vec<(usize, u16, u16)> = map.changed().into_iter().map(|(i, v)| (i, v, map.original[i])).collect();
            for (i, _, orig) in &list {
                map.set_index(*i, *orig);
            }
            self.undo.push(Step::Tiles(list));
            self.redo.clear();
            self.edited = true;
            self.thumbs_dirty = true;
        }
    }

    fn revert_collision(&mut self) {
        let mut list = Vec::new();
        self.grids.retain(|g| !g.is_new);
        if self.coll_grid.is_some_and(|i| i >= self.grids.len()) {
            self.coll_grid = None;
            self.coll_tool = CollTool::Paint;
            self.coll_drag = None;
            // Default to Ground (L0) when a map has multiple elevations so overlapping rooftops don't pile up
            let has_multi_levels = self.grids.iter().any(|g| g.grid_type == 0 && g.depth != 0);
            self.coll_filter = if has_multi_levels { CollFilter::Level(0) } else { CollFilter::All };
        }
        for (gi, g) in self.grids.iter_mut().enumerate() {
            let (ox, oy, od, ot, os, ofd, otd) = g.orig_meta;
            g.x = ox;
            g.y = oy;
            g.depth = od;
            g.grid_type = ot;
            g.sub = os;
            g.from_depth = ofd;
            g.to_depth = otd;
            for cell in 0..g.flags.len() {
                let orig = g.original[cell];
                if let Some((c, old, new)) = g.set(cell, orig) {
                    list.push((gi, c, old, new));
                }
            }
        }
        if !list.is_empty() {
            self.undo.push(Step::Cells(list));
            self.redo.clear();
        }
        self.edited = true;
    }

    fn next_grid_gid(&self) -> u16 {
        self.grids.iter().map(|g| g.gid).max().map(|m| m.saturating_add(1)).unwrap_or(0)
    }

    /// Stamps `0x20` (enter up) on the floor grid matching `from_depth` at the bottom of ladder/stairs `gi`,
    /// and `0x40` (enter down) on the floor grid matching `to_depth` at the top of `gi`. Returns number of cells stamped.
    fn stamp_gadget_entries(&mut self, gi: usize) -> usize {
        let Some(g) = self.grids.get(gi) else { return 0 };
        let (Some(fd), Some(td)) = (g.from_depth, g.to_depth) else { return 0 };
        let (gx, gy, gw, gh, gtype) = (g.x, g.y, g.w, g.h, g.grid_type);
        if gw < 3 || gh < 3 {
            return 0;
        }
        let mut stamped = 0usize;
        let mut edits = Vec::new();
        let x0 = gx + 1;
        let x1 = gx + gw - 1;
        // Ladders use a 2-row entry pad at bottom (y+h-2..y+h) and top (y+1..y+3); stairs use 1 row at base/top.
        let bot_rows: &[usize] = if gtype == 3 { &[gy + gh - 2, gy + gh - 1] } else { &[gy + gh - 2] };
        let top_rows: &[usize] = if gtype == 3 { &[gy + 1, gy + 2] } else { &[gy + 1] };
        for (target_gi, target) in self.grids.iter_mut().enumerate() {
            if target_gi == gi || target.grid_type != 0 {
                continue;
            }
            if target.depth == fd {
                for &ry in bot_rows {
                    for rx in x0..x1 {
                        if let Some(cell) = target.cell_at(rx as i64, ry as i64)
                            && let Some((c, old, new)) = target.set(cell, FLAG_ENTER_UP)
                        {
                            edits.push((target_gi, c, old, new));
                            stamped += 1;
                        }
                    }
                }
            }
            if target.depth == td {
                for &ry in top_rows {
                    for rx in x0..x1 {
                        if let Some(cell) = target.cell_at(rx as i64, ry as i64)
                            && let Some((c, old, new)) = target.set(cell, FLAG_ENTER_DOWN)
                        {
                            edits.push((target_gi, c, old, new));
                            stamped += 1;
                        }
                    }
                }
            }
        }
        if !edits.is_empty() {
            self.undo.push(Step::Cells(edits));
            self.redo.clear();
            self.edited = true;
        }
        stamped
    }

    /// Floating vertical tool rail on the left edge of the 2D canvas (Tiles mode).
    /// Returns the occupied screen rect so canvas input never leaks through it.
    fn tile_tool_rail(&mut self, ctx: &egui::Context, pos: egui::Pos2) -> Option<egui::Rect> {
        if self.tool != Tool2D::Tiles || self.tiles.is_none() {
            return None;
        }
        use crate::ui::icons::{self, Icon};
        let area = egui::Area::new(egui::Id::unique("editor2d_tile_rail"))
            .fixed_pos(pos)
            .order(egui::Order::Middle)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(theme::BG_PANEL.gamma_multiply(0.95))
                    .stroke(egui::Stroke::new(1.0, theme::BORDER_LIGHT))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::same(4))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        let sz = egui::vec2(28.0, 28.0);
                        for (tool, icon, tip) in [
                            (TileTool::Paint, Icon::Brush, "Brush  (B)\nDrag to paint with the brush. Shift+click: straight line from the last click. Alt+click: pick a tile."),
                            (TileTool::Rect, Icon::RectFill, "Rectangle  (U)\nDrag a rectangle; it is filled with the brush (a block brush repeats)"),
                            (TileTool::Fill, Icon::Bucket, "Fill  (G)\nClick: every connected cell with the same tile gets the brush"),
                            (TileTool::Erase, Icon::Eraser, "Eraser  (E)\nDrag to clear cells (overlay: empty; ground: plain ground)"),
                            (TileTool::Pick, Icon::Eyedropper, "Pick  (I)\nClick a cell to paint with its tile (or Alt+click with any tool)"),
                            (TileTool::Select, Icon::Marquee, "Select / Move  (M)\nDrag a rectangle of cells; drag inside it to move it; Ctrl+C makes it the brush; Delete clears it"),
                        ] {
                            if icons::icon_button_sized(ui, icon, sz, self.tile_tool == tool, true, None, tip).clicked() {
                                self.tile_tool = tool;
                            }
                        }
                        icons::hsep(ui);
                        if icons::icon_button_sized(ui, Icon::Grid, sz, self.show_grid, true, None, "Tile grid  (Shift+G)").clicked() {
                            self.show_grid = !self.show_grid;
                        }
                        if icons::icon_button_sized(ui, Icon::Layers, sz, self.dock_open, true, None, "Layers and tiles panel  (P)").clicked() {
                            self.dock_open = !self.dock_open;
                        }
                    });
            });
        Some(area.response.rect)
    }

    /// Floating vertical tool rail on the left edge of the 2D canvas (Collision mode), matching `tile_tool_rail`.
    fn coll_tool_rail(&mut self, ctx: &egui::Context, pos: egui::Pos2) -> Option<egui::Rect> {
        if self.tool != Tool2D::Collision || self.grids.is_empty() {
            return None;
        }
        use crate::ui::icons::{self, Icon};
        let area = egui::Area::new(egui::Id::unique("editor2d_coll_rail"))
            .fixed_pos(pos)
            .order(egui::Order::Middle)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(theme::BG_PANEL.gamma_multiply(0.95))
                    .stroke(egui::Stroke::new(1.0, theme::BORDER_LIGHT))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::same(4))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        let sz = egui::vec2(28.0, 28.0);
                        for (tool, icon, tip) in [
                            (CollTool::Paint, Icon::Brush, "Paint collision  (B / E)\nPaint blocked, walkable, or transition cells on the active elevation level"),
                            (CollTool::Select, Icon::Move, "Select / Move gadgets  (V)\nClick any ladder, stairs, rope, or ledge on the map and drag to move it"),
                        ] {
                            if icons::icon_button_sized(ui, icon, sz, self.coll_tool == tool, true, None, tip).clicked() {
                                self.coll_tool = tool;
                                if tool == CollTool::Paint
                                    && let Some(gi) = self.coll_grid
                                    && self.grids.get(gi).is_some_and(|g| g.grid_type != 0)
                                    && matches!(self.coll_filter, CollFilter::Level(_))
                                {
                                    self.coll_grid = None;
                                }
                            }
                        }
                        icons::hsep(ui);
                        for (tool, icon, tip) in [
                            (CollTool::PlaceLadder, Icon::Ladder, "Draw Ladder\nClick & drag top to bottom to place a Ladder (auto-wires levels & draws ladder tiles)"),
                            (CollTool::PlaceStairs, Icon::Stairs, "Draw Stairs\nClick & drag a rectangle to place Stairs (auto-wires top/bottom levels)"),
                            (CollTool::PlaceRope, Icon::Rope, "Draw Rope / Bridge\nDrag vertically or horizontally to place an elevated Rope (auto-draws rope tiles)"),
                            (CollTool::PlaceLedge, Icon::Ledge, "Drop Ledge\nClick or drag to place a one-way Drop Ledge"),
                        ] {
                            if icons::icon_button_sized(ui, icon, sz, self.coll_tool == tool, true, None, tip).clicked() {
                                self.coll_tool = tool;
                            }
                        }
                        icons::hsep(ui);
                        if icons::icon_button_sized(ui, Icon::Layers, sz, self.dock_open, true, None, "Layers panel  (P)").clicked() {
                            self.dock_open = !self.dock_open;
                        }
                    });
            });
        Some(area.response.rect)
    }
}

/// Center-left section of the unified level-editor toolbar when in 2D mode.
pub(crate) fn toolbar_center(app: &mut ViewerApp, ui: &mut egui::Ui, compact: bool) {
    use crate::ui::icons::{self, Icon};
    let root = app.dirs.root.clone();
    let status = &mut app.panels.editor.status;
    let view = &mut app.panels.editor.view2d;
    let (times, groups): (Vec<String>, Vec<i64>) = match view.doc.as_ref() {
        Some(doc) => {
            let mut g: Vec<i64> = doc.objects.iter().map(|o| o.group).collect();
            g.sort();
            g.dedup();
            (doc.times.clone(), g)
        }
        None => {
            ui.label(theme::faint_label("No 2D data for this level"));
            return;
        }
    };
    let has_tiles = view.tiles.is_some();
    let has_grids = !view.grids.is_empty();
    if (view.tool == Tool2D::Tiles && !has_tiles) || (view.tool == Tool2D::Collision && !has_grids) {
        view.tool = Tool2D::Objects;
    }

    // Domain switcher: Objects | Tiles | Collision
    if let Some(i) = icons::segmented(
        ui,
        &[
            ("Objects", view.tool == Tool2D::Objects, true, "Objects  (1)\nSelect, move, duplicate and delete actors, chests, pots, doors, triggers"),
            (
                "Tiles",
                view.tool == Tool2D::Tiles,
                has_tiles,
                if has_tiles {
                    "Tiles  (2)\nPaint, pick, select and move the map's tiles, layer by layer"
                } else {
                    "No tile data for this map (dqxi map2d export)"
                },
            ),
            (
                "Collision",
                view.tool == Tool2D::Collision,
                has_grids,
                if has_grids {
                    "Collision  (3)\nPaint where the player can walk (the level's walk grid)"
                } else {
                    "This level has no walk grid (leveldmap.bxon)"
                },
            ),
        ],
    ) {
        view.tool = match i {
            0 => Tool2D::Objects,
            1 => Tool2D::Tiles,
            _ => Tool2D::Collision,
        };
    }

    icons::vsep(ui);

    match view.tool {
        Tool2D::Objects => {
            let mut add: Option<Donor2D> = None;
            icons::icon_menu_button(
                ui,
                "add_donor_menu_2d",
                Icon::Add,
                if compact { None } else { Some("Add") },
                "Add an object: character, chest, pot, door, sign, sparkly spot, trigger\u{2026}",
                |ui| {
                    let list = donors2d(&root);
                    if list.is_empty() {
                        ui.label(theme::faint_label("Run: dqxi editor-data"));
                    }
                    let effects = effect_donors(&root);
                    if !effects.is_empty() {
                        if crate::ui::widgets::btn(ui, "Light & effects\u{2026}").on_hover_text("Open the visual animated Light & Effects picker").clicked() {
                            view.fx_picker_open = true;
                            ui.close();
                        }
                        ui.separator();
                    }
                    for d in list {
                        if crate::ui::widgets::btn(ui, &d.title)
                            .on_hover_text(format!("A copy of a 2D record of {}; works even when this level has none of the kind. It goes into the group of the selected object.", d.level))
                            .clicked()
                        {
                            add = Some(d.clone());
                            ui.close();
                        }
                    }
                },
            );
            if let Some(d) = add
                && let Err(e) = view.add_from_donor(&d) {
                    *status = e;
                }
            if !effect_donors(&root).is_empty() {
                let r = crate::ui::widgets::tool_button(ui, Icon::Light, "Effects", view.fx_picker_open, true, "Light & effects picker (animated previews)");
                view.fx_picker_anchor = Some(r.rect);
                if r.clicked() {
                    view.fx_picker_open = !view.fx_picker_open;
                }
            }
            let can_edit = view.has_editable_selection();
            if crate::ui::widgets::tool_button(ui, Icon::Duplicate, "Duplicate", false, can_edit, "Duplicate selected  (Ctrl+D)").clicked() {
                view.duplicate_selected();
            }
            if crate::ui::widgets::tool_button(ui, Icon::Delete, "Delete", false, can_edit, "Delete selected  (Delete)").clicked() {
                view.delete_selected();
            }
            if groups.len() > 1 || times.len() > 1 {
                icons::vsep(ui);
            }
            if groups.len() > 1 {
                let works: HashMap<i64, i64> = view.doc.as_ref().map(|d| d.objects.iter().map(|o| (o.group, o.work)).collect()).unwrap_or_default();
                let mut actor_counts: HashMap<i64, usize> = HashMap::new();
                if let Some(d) = view.doc.as_ref() {
                    for o in &d.objects {
                        if !o.deleted && o.kind == "actor" {
                            *actor_counts.entry(o.group).or_default() += 1;
                        }
                    }
                }
                let party: std::collections::HashSet<i64> = view
                    .doc
                    .as_ref()
                    .map(|d| d.objects.iter().filter(|o| o.party_member.is_some()).map(|o| o.group).collect())
                    .unwrap_or_default();
                let group_name = |g: i64| -> String {
                    let w = works.get(&g).copied().unwrap_or(g);
                    let n = actor_counts.get(&g).copied().unwrap_or(0);
                    let count = if n > 0 { format!(" \u{b7} {n} actor{}", if n == 1 { "" } else { "s" }) } else { String::new() };
                    if party.contains(&g) {
                        format!("Group {g} \u{b7} work {w} \u{b7} party layout{count}")
                    } else {
                        format!("Group {g} \u{b7} work {w}{count}")
                    }
                };
                let text = match view.group {
                    Some(g) => {
                        let pos = groups.iter().position(|id| *id == g).map(|i| i + 1).unwrap_or(1);
                        if compact { format!("G{g} ({pos}/{})", groups.len()) } else { format!("Group {g} ({pos}/{})", groups.len()) }
                    }
                    None => {
                        if compact { format!("All ({})", groups.len()) } else { format!("All groups ({})", groups.len()) }
                    }
                };
                crate::ui::widgets::toolbar_caption(ui, "Story phase");
                egui::ComboBox::from_id_salt("group2d_bar")
                    .selected_text(text)
                    .width(if compact { 82.0 } else { 116.0 })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut view.group, None, format!("All groups ({})", groups.len()));
                        for g in &groups {
                            ui.selectable_value(&mut view.group, Some(*g), group_name(*g));
                        }
                        ui.separator();
                        ui.checkbox(&mut view.dim_other_groups, "Dim other groups")
                            .on_hover_text("Show other story groups' actors faintly instead of hiding them");
                    })
                    .response
                    .on_hover_text("Filter level2d story groups (SetLevelWorkEnable). Doors, chests and exits stay visible across groups.");
            }
            if times.len() > 1 {
                crate::ui::widgets::toolbar_caption(ui, "Time");
                egui::ComboBox::from_id_salt("time2d_bar")
                    .selected_text(view.time.clone())
                    .width(if compact { 68.0 } else { 86.0 })
                    .show_ui(ui, |ui| {
                        for t in &times {
                            ui.selectable_value(&mut view.time, t.clone(), t);
                        }
                    });
            }
        }
        Tool2D::Tiles => {
            let mut copy = false;
            let mut clear = false;
            let mut revert = false;
            if let Some(map) = view.tiles.as_mut() {
                view.layer = view.layer.min(map.layers.len().saturating_sub(1));
                let base = map.layers.get(view.layer).is_some_and(|l| l.base);
                let name = map.layer_name(view.layer);
                let hidden = map.hidden.get(view.layer).copied().unwrap_or(false);
                if ui
                    .add(egui::Button::new(egui::RichText::new(format!("Layer: {}", name.split(" (").next().unwrap_or(&name))).size(12.0)).frame(false))
                    .on_hover_text("The layer you paint on. Choose layers, hide or show them in the Layers panel  (P; [ and ] step through them)")
                    .clicked()
                {
                    view.dock_open = true;
                }
                if hidden {
                    ui.label(egui::RichText::new("hidden").size(11.0).color(theme::WARN)).on_hover_text("This layer is hidden: show it (eye in the Layers panel) to paint on it");
                }

                icons::vsep(ui);

                // Clickable brush preview chip                // Clickable brush preview chip + label -> opens/toggles tile palette
                let rows = view.stamp.1.len() / view.stamp.0.max(1);
                let chip_text = if view.stamp.1.len() == 1 {
                    match view.stamp.1[0] {
                        EMPTY => "empty".to_string(),
                        c => format!("chip {c}"),
                    }
                } else {
                    format!("{}×{}", view.stamp.0, rows)
                };
                let brush_tip = format!("Brush ({chip_text}): click to show or hide the Layers and tiles panel  (P)");
                let brush_resp = ui
                    .horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let (r, r_resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
                        ui.painter().rect_filled(r, 2.5, egui::Color32::from_gray(28));
                        if let Some(&c) = view.stamp.1.first().filter(|&&c| c != EMPTY) {
                            paint_chip(ui.painter(), map, c, view.stamp_base, r.shrink(1.0), egui::Color32::WHITE);
                        }
                        let stroke_col = if view.dock_open { theme::ACCENT } else { theme::BORDER_LIGHT };
                        ui.painter().rect_stroke(r, 2.5, egui::Stroke::new(1.0, stroke_col), egui::StrokeKind::Inside);
                        if compact {
                            r_resp
                        } else {
                            let lbl = ui.add(egui::Label::new(theme::mono(&chip_text)).sense(egui::Sense::click()));
                            r_resp.union(lbl)
                        }
                    })
                    .inner
                    .on_hover_text(brush_tip);
                if brush_resp.clicked() {
                    view.dock_open = !view.dock_open;
                }
                if view.stamp_base != base {
                    ui.label(
                        egui::RichText::new(if base { "pick ground" } else { "pick overlay" })
                            .color(theme::WARN)
                            .size(11.0),
                    )
                    .on_hover_text(if base {
                        "Brush is an overlay tile; pick a ground tile for this layer"
                    } else {
                        "Brush is a ground tile; pick an overlay tile for this layer"
                    });
                }

                // Contextual tile selection actions
                if let Some(sel) = view.sel {
                    icons::vsep(ui);
                    ui.label(theme::faint_label(format!("{}×{}", sel[2], sel[3])));
                    if crate::ui::widgets::btn_small(ui, "Copy").on_hover_text("Copy selection to brush  (Ctrl+C)").clicked() {
                        copy = true;
                    }
                    if crate::ui::widgets::btn_small(ui, "Clear").on_hover_text("Clear selected cells  (Delete)").clicked() {
                        clear = true;
                    }
                    if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Deselect  (Esc)").clicked() {
                        view.sel = None;
                    }
                }

                let n = map.change_count();
                if n > 0 {
                    icons::vsep(ui);
                    ui.label(egui::RichText::new(format!("\u{25cf} {n}")).color(theme::ACCENT).size(11.5))
                        .on_hover_text(format!("{n} tile(s) modified"));
                    if crate::ui::widgets::btn_danger_small(ui, "Revert").on_hover_text("Revert all tile edits (can be undone)").clicked() {
                        revert = true;
                    }
                }
            }
            if copy {
                view.copy_selection();
            }
            if clear {
                view.clear_selection();
            }
            if revert {
                view.revert_tiles();
            }
        }
        Tool2D::Collision => {
            let mut drew_left = false;
            if view.coll_tool == CollTool::Paint {
                drew_left = true;
                for (val, icon, tip) in [
                    (BLOCKED, Icon::Blocked, "Blocked wall (0x01)  (B)"),
                    (0, Icon::Eraser, "Walkable floor (0x00)  (E)"),
                    (FLAG_ENTER_UP, Icon::ArrowUp, "Climb / walk up entry (bottom of ladder or stairs)"),
                    (FLAG_ENTER_DOWN, Icon::ArrowDown, "Climb / walk down entry (top of ladder or stairs)"),
                    (FLAG_LEDGE_DROP, Icon::Ledge, "Drop ledge edge"),
                ] {
                    if icons::icon_button(ui, icon, view.coll_value == val, true, tip).clicked() {
                        view.coll_value = val;
                    }
                }
                ui.add(egui::DragValue::new(&mut view.coll_value).range(0..=255).speed(0.2).prefix("0x").hexadecimal(2, false, false))
                    .on_hover_text("Raw cell flag byte: 0x00 walkable, 0x01 blocked, 0x20 up entry, 0x40 down entry, 0x80 drop ledge, 0x02/0x04/0x08/0x10 one-way edges");
            } else if matches!(view.coll_tool, CollTool::PlaceLadder | CollTool::PlaceRope | CollTool::PlaceStairs) {
                drew_left = true;
                ui.checkbox(&mut view.coll_paint_tiles, "Draw tiles")
                    .on_hover_text("Automatically paint matching ladder / rope / stairs tiles from this map onto the overlay layer when placing");
                if view.coll_paint_tiles {
                    view.traversal_style_swatches(ui);
                }
            }
            let lvls = view.coll_levels();
            if lvls.len() > 1 || view.grids.iter().any(|g| g.grid_type != 0) {
                if drew_left {
                    icons::vsep(ui);
                }
                let cur_text = match view.coll_filter {
                    CollFilter::All => "All levels".into(),
                    CollFilter::Level(d) => View2D::level_label(d),
                    CollFilter::Gadgets => "Traversals".into(),
                };
                egui::ComboBox::from_id_salt("coll_level_bar")
                    .selected_text(cur_text)
                    .width(105.0)
                    .show_ui(ui, |ui| {
                        for d in &lvls {
                            if ui.selectable_label(view.coll_filter == CollFilter::Level(*d), View2D::level_label(*d)).clicked() {
                                view.coll_filter = CollFilter::Level(*d);
                                view.coll_grid = None;
                            }
                        }
                        ui.separator();
                        if ui.selectable_label(view.coll_filter == CollFilter::Gadgets, "Traversals").clicked() {
                            view.coll_filter = CollFilter::Gadgets;
                            view.coll_grid = None;
                        }
                        if ui.selectable_label(view.coll_filter == CollFilter::All, "All levels").clicked() {
                            view.coll_filter = CollFilter::All;
                            view.coll_grid = None;
                        }
                    })
                    .response
                    .on_hover_text("Isolate a specific floor elevation (Ground, Level 3, Level 6…) so overlapping levels never get in the way while painting");
            }
            let n = view.cell_changes();
            if n > 0 {
                icons::vsep(ui);
                ui.label(egui::RichText::new(format!("\u{25cf} {n}")).color(theme::ACCENT).size(11.5))
                    .on_hover_text(format!("{n} collision edit(s)"));
                if crate::ui::widgets::btn_danger_small(ui, "Revert").on_hover_text("Revert all collision & traversal edits").clicked() {
                    view.revert_collision();
                }
            }
        }
    }
}

/// Right-side 2D view controls (Overlays popover + Fit button) inside the unified top toolbar.
pub(crate) fn toolbar_right(app: &mut ViewerApp, ui: &mut egui::Ui, compact: bool) {
    use crate::ui::icons::{self, Icon};
    let panel = &mut app.panels.editor;
    let view = &mut panel.view2d;
    let has_doc = view.doc.is_some();
    if !has_doc {
        return;
    }
    let has_tiles = view.tiles.is_some();
    let has_grids = !view.grids.is_empty();
    let counts = |k: &str| view.doc.as_ref().map(|d| d.objects.iter().filter(|o| o.kind == k).count()).unwrap_or(0);
    let (n_actors, n_gimmicks, n_triggers, n_points) = (counts("actor"), counts("gimmick"), counts("trigger"), counts("point"));
    let n_monsters = counts("monster_zone");
    let n_effects = counts("effect");

    icons::icon_menu_button(
        ui,
        "overlays2d_menu",
        Icon::Eye,
        if compact { None } else { Some("View") },
        "2D overlays & docks",
        |ui| {
        ui.horizontal(|ui| {
            ui.label(theme::faint_label("OBJECTS"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::ui::widgets::btn_small(ui, "None").clicked() {
                    panel.view2d.show_actors = false;
                    panel.view2d.show_gimmicks = false;
                    panel.view2d.show_triggers = false;
                    panel.view2d.show_points = false;
                }
                if crate::ui::widgets::btn_small(ui, "All").clicked() {
                    panel.view2d.show_actors = true;
                    panel.view2d.show_gimmicks = true;
                    panel.view2d.show_triggers = true;
                    panel.view2d.show_points = true;
                }
            });
        });
        ui.checkbox(&mut panel.view2d.show_actors, format!("Actors ({n_actors})"));
        ui.checkbox(&mut panel.view2d.show_gimmicks, format!("Interactables ({n_gimmicks})"))
            .on_hover_text("Chests, pots, drawers, wardrobes, doors, signboards, bookshelves, sparkly spots");
        ui.checkbox(&mut panel.view2d.show_triggers, format!("Triggers ({n_triggers})"));
        ui.checkbox(&mut panel.view2d.show_monsters, format!("Monster zones ({n_monsters})"))
            .on_hover_text("Where random battles happen and which monster groups they draw from");
        ui.checkbox(&mut panel.view2d.show_points, format!("Points ({n_points})"));
        ui.checkbox(&mut panel.view2d.show_effects, format!("Light & effects ({n_effects})"))
            .on_hover_text("Light rays, window glows, lamp flames (level2d +0x178), animated as in the game; night ones show at the Night time of day");
        ui.separator();
        ui.label(theme::faint_label("MAP"));
        if has_grids {
            ui.checkbox(&mut panel.view2d.show_collision, "Walk grid  (C)")
                .on_hover_text("Show the walk grid: red = blocked");
        }
        ui.checkbox(&mut panel.view2d.animate, "Animate")
            .on_hover_text("Play the animated tiles (braziers, water) and effects as the game does");
        crate::ui::panels::npc_walk::view_menu(ui, true);
        ui.checkbox(&mut panel.view2d.show_labels, "Labels  (L)")
            .on_hover_text("Actor ids and what each chest / pot / spot holds");
        if has_tiles {
            ui.checkbox(&mut panel.view2d.show_grid, "Tile grid  (G)");
        }
        ui.separator();
        ui.label(theme::faint_label("DOCKS"));
        ui.checkbox(&mut panel.show_scene_dock, "Scene dock");
        ui.checkbox(&mut panel.show_inspector_dock, "Inspector dock");
        ui.checkbox(&mut panel.swap_docks, "Swap dock sides");
        ui.checkbox(&mut panel.float_scene, "Float Scene");
        ui.checkbox(&mut panel.float_inspector, "Float Inspector");
    });

    if crate::ui::widgets::tool_button(ui, Icon::Focus, "Fit", false, true, "Fit the whole map in the view  (F)").clicked() {
        panel.view2d.fit = true;
    }
}

impl View2D {
    /// Pointer handling of the Tiles tool. `m` = pointer in map pixels.
    #[allow(clippy::too_many_arguments)]
    fn tile_input(&mut self, m: egui::Vec2, down: bool, pressed: bool, released: bool, alt: bool, shift: bool) {
        let Some(map) = self.tiles.as_mut() else { return };
        if map.layers.is_empty() {
            return;
        }
        let layer = self.layer.min(map.layers.len() - 1);
        let base = map.layers[layer].base;
        let cell = map.cell_at(layer, m.x, m.y);
        self.hover_cell = cell;
        let hidden = map.hidden.get(layer).copied().unwrap_or(false);
        let (w, chips) = (self.stamp.0.max(1), self.stamp.1.clone());
        let brush_fits = self.stamp_base == base;
        let mut picked: Option<(usize, Vec<u16>, bool)> = None;
        if alt || self.tile_tool == TileTool::Pick {
            if let (true, Some((cx, cy))) = (pressed, cell) {
                picked = Some((1, vec![map.get(layer, cx, cy)], base));
            }
        } else if hidden && self.tile_tool != TileTool::Select {
            // a hidden layer is not painted on (the status line says so)
        } else {
            match self.tile_tool {
                TileTool::Paint => {
                    if let (true, true, Some((cx, cy))) = (down, brush_fits, cell) {
                        match (pressed && shift, self.last_click) {
                            (true, Some(from)) => {
                                for (x, y) in line_cells(from, (cx, cy)) {
                                    stamp_at(map, layer, x, y, w, &chips, &mut self.stroke_tiles);
                                }
                            }
                            _ => stamp_at(map, layer, cx, cy, w, &chips, &mut self.stroke_tiles),
                        }
                    }
                    if let (true, Some(c)) = (pressed, cell) {
                        self.last_click = Some(c);
                    }
                }
                TileTool::Erase => {
                    if let (true, Some((cx, cy))) = (down, cell) {
                        let blank = map.blank(layer);
                        if let Some(c) = map.set(layer, cx, cy, blank) {
                            push_tile(&mut self.stroke_tiles, c);
                        }
                    }
                }
                TileTool::Rect => {
                    if let (true, true, Some(c)) = (pressed, brush_fits, cell) {
                        self.rect_anchor = Some(c);
                    }
                }
                TileTool::Fill => {
                    if let (true, true, Some((cx, cy))) = (pressed, brush_fits, cell) {
                        flood_fill(map, layer, cx, cy, w, &chips, &mut self.stroke_tiles);
                    }
                }
                TileTool::Select => {
                    if pressed {
                        match cell {
                            Some((cx, cy)) => {
                                let inside = self.sel.is_some_and(|s| cx >= s[0] && cy >= s[1] && cx < s[0] + s[2] && cy < s[1] + s[3]);
                                if let (true, Some(s)) = (inside, self.sel) {
                                    self.moving = Some((cx - s[0], cy - s[1]));
                                } else {
                                    self.moving = None;
                                    self.sel_anchor = Some((cx, cy));
                                    self.sel = Some([cx, cy, 1, 1]);
                                }
                            }
                            None => self.sel = None,
                        }
                    } else if let (true, None, Some((ax, ay)), Some((cx, cy))) = (down, self.moving, self.sel_anchor, cell) {
                        self.sel = Some([ax.min(cx), ay.min(cy), ax.abs_diff(cx) + 1, ay.abs_diff(cy) + 1]);
                    }
                }
                TileTool::Pick => {}
            }
        }
        if released {
            if let (Some(a), Some(b)) = (self.rect_anchor.take(), cell) {
                fill_rect(map, layer, a, b, w, &chips, &mut self.stroke_tiles);
            }
            if let (Some((gx, gy)), Some([x, y, w, h]), Some((cx, cy))) = (self.moving.take(), self.sel, cell) {
                let (nx, ny) = (cx.saturating_sub(gx), cy.saturating_sub(gy));
                if (nx, ny) != (x, y) {
                    // lift the block, clear where it was, put it down at the new place
                    let mut block = Vec::with_capacity(w * h);
                    for dy in 0..h {
                        for dx in 0..w {
                            block.push(map.get(layer, x + dx, y + dy));
                        }
                    }
                    let blank = map.blank(layer);
                    for dy in 0..h {
                        for dx in 0..w {
                            if let Some(c) = map.set(layer, x + dx, y + dy, blank) {
                                push_tile(&mut self.stroke_tiles, c);
                            }
                        }
                    }
                    for (k, chip) in block.iter().enumerate() {
                        if let Some(c) = map.set(layer, nx + k % w, ny + k / w, *chip) {
                            push_tile(&mut self.stroke_tiles, c);
                        }
                    }
                    self.sel = Some([nx, ny, w, h]);
                }
            }
            self.moving = None;
            self.sel_anchor = None;
            self.rect_anchor = None;
            self.commit_strokes();
        }
        if let Some((w, chips, base)) = picked {
            self.sheet_sel = None;
            let keep = self.tile_tool != TileTool::Pick;
            let tool = self.tile_tool;
            self.set_brush(w, chips, base);
            if keep {
                self.tile_tool = tool;
            }
        }
    }

    /// Distinct floor elevation depths on this map (sorted ascending), ignoring 1×1 placeholder grids.
    fn coll_levels(&self) -> Vec<u16> {
        let mut lvls: Vec<u16> = self
            .grids
            .iter()
            .filter(|g| g.grid_type == 0 && (g.w > 1 || g.h > 1))
            .map(|g| g.depth)
            .collect();
        lvls.sort();
        lvls.dedup();
        lvls
    }

    fn level_label(d: u16) -> String {
        if d == 0 { "Ground (L0)".into() } else { format!("Level {d}") }
    }

    /// Finds the internal climb-down twin (`sub == 0x4001`) paired with ladder `gi` (`sub == 0x4002`).
    fn ladder_twin(&self, gi: usize) -> Option<usize> {
        let g = self.grids.get(gi)?;
        if g.grid_type != 3 || g.sub != 0x4002 {
            return None;
        }
        self.grids
            .iter()
            .enumerate()
            .find(|&(j, t)| j != gi && t.grid_type == 3 && t.sub == 0x4001 && t.x == g.x && t.y == g.y)
            .map(|(j, _)| j)
    }

    fn move_grid(&mut self, gi: usize, nx: usize, ny: usize) {
        let Some((ox, oy)) = self.grids.get(gi).map(|g| (g.x, g.y)) else { return };
        if ox == nx && oy == ny {
            return;
        }
        let twin = self.ladder_twin(gi);
        self.grids[gi].x = nx;
        self.grids[gi].y = ny;
        if let Some(ti) = twin {
            self.grids[ti].x = nx;
            self.grids[ti].y = ny;
        }
        self.edited = true;
    }

    fn resize_gadget(&mut self, gi: usize, nw: usize, nh: usize) {
        let twin = self.ladder_twin(gi);
        if let Some(g) = self.grids.get_mut(gi) {
            g.resize_new(nw, nh);
        }
        if let Some(ti) = twin
            && let Some(t) = self.grids.get_mut(ti)
        {
            t.resize_new(nw, nh.saturating_sub(1).max(3));
        }
        self.edited = true;
    }

    fn set_gadget_depths(&mut self, gi: usize, fd: u16, td: u16) {
        let twin = self.ladder_twin(gi);
        if let Some(g) = self.grids.get_mut(gi) {
            g.from_depth = Some(fd);
            g.to_depth = Some(td);
        }
        if let Some(ti) = twin
            && let Some(t) = self.grids.get_mut(ti)
        {
            t.from_depth = Some(fd);
            t.to_depth = Some(td);
        }
        self.edited = true;
    }

    fn delete_gadget(&mut self, gi: usize) {
        if !self.grids.get(gi).is_some_and(|g| g.is_new) {
            return;
        }
        let twin = self.ladder_twin(gi);
        // Remove higher index first so the lower index stays valid
        match twin {
            Some(ti) if ti > gi => {
                self.grids.remove(ti);
                self.grids.remove(gi);
            }
            Some(ti) => {
                self.grids.remove(gi);
                self.grids.remove(ti);
            }
            None => {
                self.grids.remove(gi);
            }
        }
        for (i, gr) in self.grids.iter_mut().enumerate() {
            if gr.is_new {
                gr.index = i;
            }
        }
        self.coll_grid = None;
        self.edited = true;
    }

    /// Detects the floor depth (`grid_type == 0`) at a map cell `(cx, cy)`.
    fn floor_depth_at(&self, cx: i64, cy: i64) -> Option<u16> {
        self.grids
            .iter()
            .filter(|g| g.grid_type == 0 && (g.w > 1 || g.h > 1) && g.cell_at(cx, cy).is_some())
            .map(|g| g.depth)
            .max()
    }

    /// Grid and cell under a map cell for Collision painting (respects the active elevation filter!).
    fn coll_pick(&self, cx: i64, cy: i64) -> Option<(usize, usize)> {
        if let Some(g) = self.coll_grid
            && let Some(grid) = self.grids.get(g)
            && !grid.is_hidden_twin()
        {
            return grid.cell_at(cx, cy).map(|c| (g, c));
        }
        self.grids.iter().enumerate().find_map(|(gi, grid)| {
            if grid.is_hidden_twin() || (grid.w <= 1 && grid.h <= 1) {
                return None;
            }
            let ok = match self.coll_filter {
                CollFilter::All => true,
                CollFilter::Level(d) => grid.grid_type == 0 && grid.depth == d,
                CollFilter::Gadgets => grid.grid_type != 0,
            };
            ok.then(|| grid.cell_at(cx, cy).map(|c| (gi, c))).flatten()
        })
    }

    /// Picks a gadget (or grid on the active filter) to select/drag in `CollTool::Select`.
    fn coll_pick_gadget(&self, cx: i64, cy: i64) -> Option<usize> {
        // Prefer ladders/stairs/climbs/ledges first so they are always easy to grab
        if let Some(gi) = self.grids.iter().enumerate().rev().find_map(|(gi, g)| {
            (!g.is_hidden_twin() && g.grid_type != 0 && g.cell_at(cx, cy).is_some()).then_some(gi)
        }) {
            return Some(gi);
        }
        // Otherwise pick a newly added floor/rope bridge on the active elevation
        self.grids.iter().enumerate().rev().find_map(|(gi, g)| {
            let ok = match self.coll_filter {
                CollFilter::All => true,
                CollFilter::Level(d) => g.depth == d,
                CollFilter::Gadgets => false,
            };
            (ok && !g.is_hidden_twin() && g.is_new && g.cell_at(cx, cy).is_some()).then_some(gi)
        })
    }

    /// Computes the `(x, y, w, h)` cell rectangle for placing a gadget from `anchor` to `cur` (or default size on click).
    fn coll_place_rect(tool: CollTool, anchor: Option<(i64, i64)>, cur: (i64, i64)) -> (usize, usize, usize, usize) {
        let (cx, cy) = cur;
        match (tool, anchor) {
            (CollTool::PlaceLadder, Some((ax, ay))) => {
                let h = (cy - ay).unsigned_abs() as usize + 1;
                if h >= 3 {
                    ((ax - 2).max(0) as usize, ay.min(cy).max(0) as usize, 4, h.clamp(4, 32))
                } else {
                    ((cx - 2).max(0) as usize, (cy - 5).max(0) as usize, 4, 10)
                }
            }
            (CollTool::PlaceLadder, None) => ((cx - 2).max(0) as usize, (cy - 5).max(0) as usize, 4, 10),
            (CollTool::PlaceRope, Some((ax, ay))) => {
                let dx = (cx - ax).unsigned_abs() as usize;
                let dy = (cy - ay).unsigned_abs() as usize;
                if dx > dy && dx >= 2 {
                    // Horizontal rope
                    (ax.min(cx).max(0) as usize, (ay - 2).max(0) as usize, (dx + 1).clamp(4, 64), 4)
                } else if dy >= 2 {
                    // Vertical rope
                    ((ax - 2).max(0) as usize, ay.min(cy).max(0) as usize, 4, (dy + 1).clamp(4, 64))
                } else {
                    ((cx - 2).max(0) as usize, (cy - 5).max(0) as usize, 4, 10)
                }
            }
            (CollTool::PlaceRope, None) => ((cx - 2).max(0) as usize, (cy - 5).max(0) as usize, 4, 10),
            (CollTool::PlaceStairs, Some((ax, ay))) => {
                let dx = (cx - ax).unsigned_abs() as usize;
                let dy = (cy - ay).unsigned_abs() as usize;
                if dx >= 2 || dy >= 2 {
                    (ax.min(cx).max(0) as usize, ay.min(cy).max(0) as usize, (dx + 1).clamp(4, 32), (dy + 1).clamp(4, 32))
                } else {
                    ((cx - 3).max(0) as usize, (cy - 6).max(0) as usize, 6, 12)
                }
            }
            (CollTool::PlaceStairs, None) => ((cx - 3).max(0) as usize, (cy - 6).max(0) as usize, 6, 12),
            (CollTool::PlaceLedge, Some((ax, ay))) => {
                let dx = (cx - ax).unsigned_abs() as usize;
                if dx >= 2 {
                    (ax.min(cx).max(0) as usize, (ay - 1).max(0) as usize, (dx + 1).clamp(2, 32), 3)
                } else {
                    ((cx - 2).max(0) as usize, (cy - 1).max(0) as usize, 4, 3)
                }
            }
            (CollTool::PlaceLedge, None) => ((cx - 2).max(0) as usize, (cy - 1).max(0) as usize, 4, 3),
            _ => (cx.max(0) as usize, cy.max(0) as usize, 4, 4),
        }
    }

    /// Topmost non-empty overlay chip at map cell `(mx, my)`.
    fn top_overlay_chip(map: &TileMap, mx: usize, my: usize) -> Option<u16> {
        for li in (0..map.layers.len()).rev() {
            if map.layers[li].base {
                continue;
            }
            let g = map.geom(li);
            if mx >= g.ox && my >= g.oy && mx - g.ox < g.cols && my - g.oy < g.rows {
                let c = map.get(li, mx - g.ox, my - g.oy);
                if c != EMPTY {
                    return Some(c);
                }
            }
        }
        None
    }

    /// Samples all distinct `(top_l, top_r, mid_l, mid_r, bot_l, bot_r)` ladder chip styles present on this map.
    fn sample_ladder_styles(&self) -> Vec<[u16; 6]> {
        let Some(map) = self.tiles.as_ref() else { return Vec::new() };
        let mut out = Vec::new();
        for g in &self.grids {
            if g.grid_type == 3 && g.sub == 0x4002 && !g.is_new && g.w >= 4 && g.h >= 5 {
                let (x, y, h) = (g.x, g.y, g.h);
                let mid_y = y + h / 2;
                let (Some(tl), Some(tr), Some(ml), Some(mr)) = (
                    Self::top_overlay_chip(map, x + 1, y + 1),
                    Self::top_overlay_chip(map, x + 2, y + 1),
                    Self::top_overlay_chip(map, x + 1, mid_y),
                    Self::top_overlay_chip(map, x + 2, mid_y),
                ) else { continue };
                let bl = Self::top_overlay_chip(map, x + 1, y + h - 2).unwrap_or(ml);
                let br = Self::top_overlay_chip(map, x + 2, y + h - 2).unwrap_or(mr);
                let pat = [tl, tr, ml, mr, bl, br];
                if !out.contains(&pat) {
                    out.push(pat);
                }
            }
        }
        out
    }

    /// Samples all distinct repeating 2-chip `(a, b)` rope styles from narrow upper-level corridors on this map.
    fn sample_rope_styles(&self, vertical: bool) -> Vec<[u16; 2]> {
        let Some(map) = self.tiles.as_ref() else { return Vec::new() };
        let mut out = Vec::new();
        for g in &self.grids {
            if g.grid_type != 0 || g.depth == 0 || g.is_new || g.w < 4 || g.h < 4 {
                continue;
            }
            if vertical {
                for row in 1..g.h.saturating_sub(3) {
                    for col in 0..g.w.saturating_sub(3) {
                        let is_corridor = (0..3).all(|dy| {
                            let r = (row + dy) * g.w + col;
                            g.flags[r] == BLOCKED && g.flags[r + 1] == 0 && g.flags[r + 2] == 0 && g.flags[r + 3] == BLOCKED
                        });
                        if is_corridor
                            && let (Some(a), Some(b)) = (Self::top_overlay_chip(map, g.x + col + 1, g.y + row + 1), Self::top_overlay_chip(map, g.x + col + 2, g.y + row + 1))
                            && !out.contains(&[a, b])
                        {
                            out.push([a, b]);
                        }
                    }
                }
            } else {
                for row in 0..g.h.saturating_sub(3) {
                    for col in 1..g.w.saturating_sub(3) {
                        let is_corridor = (0..3).all(|dx| {
                            let c = col + dx;
                            g.flags[row * g.w + c] == BLOCKED
                                && g.flags[(row + 1) * g.w + c] == 0
                                && (g.flags[(row + 2) * g.w + c] == BLOCKED || (g.flags[(row + 2) * g.w + c] == 0 && g.flags[(row + 3) * g.w + c] == BLOCKED))
                        });
                        if is_corridor
                            && let (Some(a), Some(b)) = (Self::top_overlay_chip(map, g.x + col + 1, g.y + row + 1), Self::top_overlay_chip(map, g.x + col + 1, g.y + row + 2))
                            && !out.contains(&[a, b])
                        {
                            out.push([a, b]);
                        }
                    }
                }
            }
        }
        out
    }

    /// Samples distinct stairs step-tile styles `(left_rail, step_a, step_b, right_rail)` from existing stairs on this map.
    fn sample_stairs_styles(&self) -> Vec<[u16; 4]> {
        let Some(map) = self.tiles.as_ref() else { return Vec::new() };
        let mut out = Vec::new();
        for g in &self.grids {
            if !matches!(g.grid_type, 1 | 2) || g.is_new || g.w < 4 || g.h < 4 {
                continue;
            }
            let mid_y = g.y + g.h / 2;
            let mid_x = g.x + g.w / 2;
            let Some(sa) = Self::top_overlay_chip(map, mid_x.saturating_sub(1), mid_y) else { continue };
            let sb = Self::top_overlay_chip(map, mid_x, mid_y).unwrap_or(sa);
            let lr = Self::top_overlay_chip(map, g.x + 1, mid_y).unwrap_or(sa);
            let rr = Self::top_overlay_chip(map, g.x + g.w - 2, mid_y).unwrap_or(sb);
            let pat = [lr, sa, sb, rr];
            if !out.contains(&pat) {
                out.push(pat);
            }
        }
        out
    }

    /// Renders compact visual tile swatches for the active traversal placement tool so users can see & choose styles.
    fn traversal_style_swatches(&mut self, ui: &mut egui::Ui) {
        let Some(map) = self.tiles.as_ref() else { return };
        let preview_pairs: Vec<(u16, u16)> = match self.coll_tool {
            CollTool::PlaceLadder => self.sample_ladder_styles().into_iter().map(|s| (s[2], s[3])).collect(),
            CollTool::PlaceRope => {
                let mut v = self.sample_rope_styles(true);
                if v.is_empty() {
                    v = self.sample_rope_styles(false);
                }
                v.into_iter().map(|s| (s[0], s[1])).collect()
            }
            CollTool::PlaceStairs => self.sample_stairs_styles().into_iter().map(|s| (s[1], s[2])).collect(),
            _ => Vec::new(),
        };
        if preview_pairs.is_empty() {
            ui.label(theme::faint_label("(no matching tiles on map)"));
            return;
        }
        let sel_idx = self.coll_style.min(preview_pairs.len() - 1);
        for (i, &(c0, c1)) in preview_pairs.iter().enumerate() {
            let (r, resp) = ui.allocate_exact_size(egui::vec2(24.0, 20.0), egui::Sense::click());
            ui.painter().rect_filled(r, 3.0, egui::Color32::from_gray(24));
            let left = egui::Rect::from_min_size(r.min + egui::vec2(2.0, 4.0), egui::vec2(10.0, 12.0));
            let right = egui::Rect::from_min_size(r.min + egui::vec2(12.0, 4.0), egui::vec2(10.0, 12.0));
            paint_chip(ui.painter(), map, c0, false, left, egui::Color32::WHITE);
            paint_chip(ui.painter(), map, c1, false, right, egui::Color32::WHITE);
            let stroke = if i == sel_idx {
                egui::Stroke::new(1.5, theme::ACCENT)
            } else {
                egui::Stroke::new(1.0, theme::BORDER_LIGHT)
            };
            ui.painter().rect_stroke(r, 3.0, stroke, egui::StrokeKind::Inside);
            if resp.on_hover_text(format!("Tile style #{}", i + 1)).clicked() {
                self.coll_style = i;
            }
        }
    }

    /// Writes overlay chip `chip` at map cell `(mx, my)` on the first free overlay layer (Overlay 1, else Overlay 2).
    fn put_overlay_chip(map: &mut TileMap, mx: usize, my: usize, chip: u16, stroke: &mut Vec<(usize, u16, u16)>) {
        let ov_layers: Vec<usize> = (0..map.layers.len()).filter(|&li| !map.layers[li].base).collect();
        if ov_layers.is_empty() {
            return;
        }
        let target_li = ov_layers
            .iter()
            .copied()
            .find(|&li| {
                let g = map.geom(li);
                mx >= g.ox && my >= g.oy && mx - g.ox < g.cols && my - g.oy < g.rows && map.get(li, mx - g.ox, my - g.oy) == EMPTY
            })
            .unwrap_or(ov_layers[0]);
        let g = map.geom(target_li);
        if mx >= g.ox && my >= g.oy && mx - g.ox < g.cols && my - g.oy < g.rows
            && let Some(c) = map.set(target_li, mx - g.ox, my - g.oy, chip)
        {
            push_tile(stroke, c);
        }
    }

    fn paint_ladder_tiles(&mut self, x: usize, y: usize, h: usize) -> bool {
        let styles = self.sample_ladder_styles();
        let Some(&[tl, tr, ml, mr, bl, br]) = styles.get(self.coll_style).or_else(|| styles.first()) else { return false };
        let Some(map) = self.tiles.as_mut() else { return false };
        let mut stroke = Vec::new();
        for row in 1..h.saturating_sub(1) {
            let (l, r) = if row == 1 {
                (tl, tr)
            } else if row + 2 == h {
                (bl, br)
            } else {
                (ml, mr)
            };
            Self::put_overlay_chip(map, x + 1, y + row, l, &mut stroke);
            Self::put_overlay_chip(map, x + 2, y + row, r, &mut stroke);
        }
        if !stroke.is_empty() {
            self.thumbs_dirty = true;
            self.undo.push(Step::Tiles(stroke));
            self.redo.clear();
            self.edited = true;
            true
        } else {
            false
        }
    }

    fn paint_rope_tiles(&mut self, x: usize, y: usize, w: usize, h: usize) -> bool {
        let vertical = h >= w;
        let styles = self.sample_rope_styles(vertical);
        let Some(&[a, b]) = styles.get(self.coll_style).or_else(|| styles.first()) else { return false };
        let Some(map) = self.tiles.as_mut() else { return false };
        let mut stroke = Vec::new();
        if vertical {
            for row in 0..h {
                Self::put_overlay_chip(map, x + 1, y + row, a, &mut stroke);
                Self::put_overlay_chip(map, x + 2, y + row, b, &mut stroke);
            }
        } else {
            for col in 0..w {
                Self::put_overlay_chip(map, x + col, y + 1, a, &mut stroke);
                Self::put_overlay_chip(map, x + col, y + 2, b, &mut stroke);
            }
        }
        if !stroke.is_empty() {
            self.thumbs_dirty = true;
            self.undo.push(Step::Tiles(stroke));
            self.redo.clear();
            self.edited = true;
            true
        } else {
            false
        }
    }

    fn paint_stairs_tiles(&mut self, x: usize, y: usize, w: usize, h: usize) -> bool {
        let styles = self.sample_stairs_styles();
        let Some(&[lr, sa, sb, rr]) = styles.get(self.coll_style).or_else(|| styles.first()) else { return false };
        let Some(map) = self.tiles.as_mut() else { return false };
        let mut stroke = Vec::new();
        for row in 1..h.saturating_sub(1) {
            for col in 1..w.saturating_sub(1) {
                let chip = if col == 1 {
                    lr
                } else if col + 2 == w {
                    rr
                } else if col % 2 == 0 {
                    sa
                } else {
                    sb
                };
                Self::put_overlay_chip(map, x + col, y + row, chip, &mut stroke);
            }
        }
        if !stroke.is_empty() {
            self.thumbs_dirty = true;
            self.undo.push(Step::Tiles(stroke));
            self.redo.clear();
            self.edited = true;
            true
        } else {
            false
        }
    }

    fn coll_input(&mut self, m: egui::Vec2, down: bool, pressed: bool, released: bool) {
        let (cx, cy) = ((m.x / 8.0).floor() as i64, (m.y / 8.0).floor() as i64);
        match self.coll_tool {
            CollTool::Paint => {
                if down
                    && let Some((g, cell)) = self.coll_pick(cx, cy)
                {
                    let value = self.coll_value;
                    if let Some((c, old, new)) = self.grids[g].set(cell, value) {
                        match self.stroke_cells.iter_mut().find(|s| s.0 == g && s.1 == c) {
                            Some(s) => s.3 = new,
                            None => self.stroke_cells.push((g, c, old, new)),
                        }
                    }
                }
                if released {
                    self.commit_strokes();
                }
            }
            CollTool::Select => {
                if pressed {
                    if let Some(gi) = self.coll_pick_gadget(cx, cy) {
                        let (gx, gy) = (self.grids[gi].x as i64, self.grids[gi].y as i64);
                        self.coll_grid = Some(gi);
                        self.coll_drag = Some((gi, (cx - gx, cy - gy)));
                    } else {
                        self.coll_grid = None;
                        self.coll_drag = None;
                    }
                } else if down
                    && let Some((gi, (ox, oy))) = self.coll_drag
                {
                    let nx = (cx - ox).max(0) as usize;
                    let ny = (cy - oy).max(0) as usize;
                    self.move_grid(gi, nx, ny);
                }
                if released {
                    self.coll_drag = None;
                }
            }
            CollTool::PlaceLadder | CollTool::PlaceStairs | CollTool::PlaceRope | CollTool::PlaceLedge => {
                if pressed {
                    self.coll_place_anchor = Some((cx, cy));
                }
                if released && let Some(anchor) = self.coll_place_anchor.take() {
                    let (x, y, w, h) = Self::coll_place_rect(self.coll_tool, Some(anchor), (cx, cy));
                    let idx = self.grids.len();
                    let gid = self.next_grid_gid();
                    let lvls = self.coll_levels();
                    let second_lvl = lvls.iter().copied().find(|&d| d > 0).unwrap_or(3);
                    match self.coll_tool {
                        CollTool::PlaceLadder => {
                            let fd = self.floor_depth_at(x as i64 + 2, y as i64 + h as i64 - 1).unwrap_or(0);
                            let td = self.floor_depth_at(x as i64 + 2, y as i64 + 1).filter(|&d| d != fd).unwrap_or(if fd == 0 { second_lvl } else { fd + 3 });
                            let (up, dn) = CollGrid::new_ladder_pair(idx, gid, x, y, h, fd, td);
                            self.grids.push(up);
                            self.grids.push(dn);
                            let stamped = self.stamp_gadget_entries(idx);
                            let painted = self.coll_paint_tiles && self.paint_ladder_tiles(x, y, h);
                            let tnote = if painted { " + ladder tiles painted" } else { "" };
                            self.note = Some((false, format!("Placed Ladder 4×{h} (L{fd}→L{td}), {stamped} entry cell(s){tnote}.")));
                        }
                        CollTool::PlaceStairs => {
                            let fd = self.floor_depth_at(x as i64 + w as i64 / 2, y as i64 + h as i64 - 1).unwrap_or(0);
                            let td = self.floor_depth_at(x as i64 + w as i64 / 2, y as i64 + 1).filter(|&d| d != fd).unwrap_or(if fd == 0 { second_lvl } else { fd + 3 });
                            self.grids.push(CollGrid::new_stairs(idx, gid, x, y, w, h, fd, td));
                            let stamped = self.stamp_gadget_entries(idx);
                            let painted = self.coll_paint_tiles && self.paint_stairs_tiles(x, y, w, h);
                            let tnote = if painted { " + stairs tiles painted" } else { "" };
                            self.note = Some((false, format!("Placed Stairs {w}×{h} (L{fd}→L{td}), {stamped} floor entry cell(s){tnote}.")));
                        }
                        CollTool::PlaceRope => {
                            let depth = match self.coll_filter {
                                CollFilter::Level(d) if d > 0 => d,
                                _ => second_lvl,
                            };
                            self.grids.push(CollGrid::new_rope_bridge(idx, gid, x, y, w, h, depth));
                            self.coll_filter = CollFilter::Level(depth);
                            let painted = self.coll_paint_tiles && self.paint_rope_tiles(x, y, w, h);
                            let dir = if h >= w { "Vertical" } else { "Horizontal" };
                            let tnote = if painted { " + rope tiles painted" } else { "" };
                            self.note = Some((false, format!("Placed {dir} Rope {w}×{h} on Level {depth}{tnote}.")));
                        }
                        CollTool::PlaceLedge => {
                            self.grids.push(CollGrid::new_drop_ledge(idx, gid, x, y, w, h));
                            self.note = Some((false, format!("Placed Drop Ledge {w}×{h}. Paint Ledge (0x80) on the floor edge above it.")));
                        }
                        _ => {}
                    }
                    self.coll_grid = Some(idx);
                    self.coll_tool = CollTool::Select;
                    self.edited = true;
                }
            }
        }
    }
}

/// The central area while the 2D view is on.
pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui, level: &str, region: i32) {
    let root = app.dirs.root.clone();
    let ctx = ui.ctx().clone();
    let view = &mut app.panels.editor.view2d;
    view.ensure(&ctx, &root, level, &Default::default());

    let Some(doc) = view.doc.as_ref() else {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("No 2D data for this level. Run: dqxi map2d export"));
        });
        return;
    };
    let n_exits = doc.objects.iter().filter(|o| o.kind == "exit").count();
    let background = doc.background.clone();
    let (map_w, map_h) = (doc.width, doc.height);
    let has_tiles = view.tiles.is_some();
    let has_grids = !view.grids.is_empty();
    if (view.tool == Tool2D::Tiles && !has_tiles) || (view.tool == Tool2D::Collision && !has_grids) {
        view.tool = Tool2D::Objects;
    }

    if view.dock_open {
        egui::Panel::left("editor2d_dock")
            .resizable(true)
            .default_size(272.0)
            .size_range(210.0..=560.0)
            .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::symmetric(8, 6)))
            .show(ui, |ui| view.side_dock(ui, &ctx, &root));
    } else if crate::ui::dock::edge_tab(ui, "editor2d_dock_tab", crate::ui::dock::Side::Left, crate::ui::icons::Icon::Layers, "Layers") {
        view.dock_open = true;
    }
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
    let rail_pos = rect.left_top() + egui::vec2(10.0, 10.0);
    let rail_rect = view.tile_tool_rail(&ctx, rail_pos).or_else(|| view.coll_tool_rail(&ctx, rail_pos));
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, egui::Color32::from_gray(12));
    if map_w <= 0.0 {
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, "This level has 2D objects but no 2D map", egui::FontId::proportional(14.0), theme::TEXT_DIM);
    }
    let size = egui::vec2(map_w.max(1.0), map_h.max(1.0));
    // the window or a dock changed size before the user moved the view: frame the map again
    if !view.user_moved && view.fit_size != egui::Vec2::ZERO && (rect.size() - view.fit_size).length() > 2.0 {
        view.fit = true;
    }
    if view.fit {
        view.fit = false;
        view.fit_size = rect.size();
        view.user_moved = false;
        // frame the used part of the map: objects, else the whole map
        let mut lo = egui::pos2(f32::MAX, f32::MAX);
        let mut hi = egui::pos2(f32::MIN, f32::MIN);
        for o in view.doc.as_ref().map(|d| d.objects.clone()).unwrap_or_default().iter().filter(|o| o.has_position && !o.deleted) {
            lo = lo.min(egui::pos2(o.x * 8.0, o.y * 8.0));
            hi = hi.max(egui::pos2((o.x + o.w) * 8.0, (o.y + o.h) * 8.0));
        }
        let frame = if lo.x < hi.x { egui::Rect::from_min_max(lo, hi).expand(96.0) } else { egui::Rect::from_min_size(egui::Pos2::ZERO, size) };
        let frame = frame.intersect(egui::Rect::from_min_size(egui::Pos2::ZERO, size));
        view.zoom = (rect.width() / frame.width()).min(rect.height() / frame.height()).clamp(0.1, 8.0);
        view.pan = (rect.center() - rect.min) - frame.center().to_vec2() * view.zoom;
    }
    if let Some(idx) = view.pending_focus.take()
        && let Some(o) = view.doc.as_ref().and_then(|d| d.objects.get(idx))
        && o.has_position
    {
        let center = egui::vec2((o.x + o.w * 0.5) * 8.0, (o.y + o.h * 0.5) * 8.0);
        view.zoom = view.zoom.max(2.0).clamp(0.1, 8.0);
        view.pan = (rect.center() - rect.min) - center * view.zoom;
    }
    // 2D editor shortcuts (the 3D shortcuts are off while the 2D view is on)
    if !ui.ctx().egui_wants_keyboard_input() {
        let (plain, shifted) = ui.input(|i| (!i.modifiers.command && !i.modifiers.alt && !i.modifiers.shift, !i.modifiers.command && !i.modifiers.alt && i.modifiers.shift));
        let key = |k: egui::Key| ui.input(|i| i.key_pressed(k));
        let (copy, del, dup, esc) = ui.input(|i| {
            (
                i.modifiers.command && i.key_pressed(egui::Key::C),
                i.key_pressed(egui::Key::Delete),
                i.modifiers.command && i.key_pressed(egui::Key::D),
                i.key_pressed(egui::Key::Escape),
            )
        });
        if plain && key(egui::Key::Num1) {
            view.tool = Tool2D::Objects;
        }
        if plain && key(egui::Key::Num2) && has_tiles {
            view.tool = Tool2D::Tiles;
        }
        if plain && key(egui::Key::Num3) && has_grids {
            view.tool = Tool2D::Collision;
        }
        if plain && key(egui::Key::F) {
            if let Some(sel) = view.selected
                && view.doc.as_ref().and_then(|d| d.objects.get(sel)).is_some_and(|o| o.has_position)
            {
                view.pending_focus = Some(sel);
            } else {
                view.fit = true;
            }
        }
        if shifted && key(egui::Key::G) && has_tiles {
            view.show_grid = !view.show_grid;
        }
        if plain && key(egui::Key::L) {
            view.show_labels = !view.show_labels;
        }
        if plain && key(egui::Key::C) && has_grids {
            view.show_collision = !view.show_collision;
        }
        if plain && key(egui::Key::P) {
            view.dock_open = !view.dock_open;
        }
        match view.tool {
            Tool2D::Objects => {
                if del {
                    view.delete_selected();
                }
                if dup {
                    view.duplicate_selected();
                }
                if esc {
                    view.selected = None;
                }
            }
            Tool2D::Tiles => {
                for (k, tool) in [
                    (egui::Key::B, TileTool::Paint),
                    (egui::Key::U, TileTool::Rect),
                    (egui::Key::G, TileTool::Fill),
                    (egui::Key::E, TileTool::Erase),
                    (egui::Key::I, TileTool::Pick),
                    (egui::Key::M, TileTool::Select),
                ] {
                    if plain && key(k) {
                        view.tile_tool = tool;
                    }
                }
                if key(egui::Key::R) && (plain || shifted) {
                    view.transform_brush(if shifted { OP_ROTATE_LEFT } else { OP_ROTATE_RIGHT });
                }
                if plain && key(egui::Key::X) {
                    view.transform_brush(OP_MIRROR);
                }
                if plain && key(egui::Key::Y) {
                    view.transform_brush(OP_FLIP);
                }
                if plain && key(egui::Key::S)
                    && let Some(map) = view.tiles.as_mut() {
                        map.solo(view.layer);
                        map.redraw(&ctx);
                    }
                let (lbr, rbr) = (plain && key(egui::Key::OpenBracket), plain && key(egui::Key::CloseBracket));
                if (lbr || rbr)
                    && let Some(map) = view.tiles.as_mut() {
                        let count = map.layers.len();
                        if count > 1 {
                            // [ goes down the Layers list, ] goes up (towards the top layer)
                            view.layer = if lbr { (view.layer + count - 1) % count } else { (view.layer + 1) % count };
                            view.sel = None;
                        }
                    }
                if copy && view.sel.is_some() {
                    view.copy_selection();
                }
                if del {
                    view.clear_selection();
                }
                if esc {
                    view.sel = None;
                    view.rect_anchor = None;
                }
            }
            Tool2D::Collision => {
                if plain && key(egui::Key::B) {
                    view.coll_tool = CollTool::Paint;
                    view.coll_value = BLOCKED;
                }
                if plain && key(egui::Key::E) {
                    view.coll_tool = CollTool::Paint;
                    view.coll_value = 0;
                }
                if plain && key(egui::Key::V) {
                    view.coll_tool = CollTool::Select;
                }
            }
        }
    }
    let objects_tool = view.tool == Tool2D::Objects;
    let over_rail = |p: egui::Pos2| rail_rect.is_some_and(|r| r.contains(p));
    // right or middle drag always pans
    if response.dragged_by(egui::PointerButton::Secondary) || response.dragged_by(egui::PointerButton::Middle) {
        view.pan += response.drag_delta();
        view.user_moved = true;
    }
    // Objects tool: a drag that starts on a walk path point of the selected character moves that point
    if objects_tool && response.drag_started_by(egui::PointerButton::Primary) && crate::ui::panels::npc_walk::show_paths() {
        let (z0, o0) = (view.zoom, rect.min + view.pan);
        let press = ui.input(|i| i.pointer.press_origin()).or(response.interact_pointer_pos());
        if let (Some(p), Some(sel)) = (press, view.selected)
            && let Some(o) = view.doc.as_ref().and_then(|d| d.objects.get(sel)).filter(|o| !o.deleted && View2D::editable(o))
            && let Some(path) = &o.npc_path
        {
            let base = path_base(o);
            if let Some(k) = path_point_at(path, base, o0, z0, p) {
                crate::ui::panels::npc_walk::select_point(ui.ctx(), &o.record_offset, Some(k));
                let snap = view.doc.as_ref().map(|d| d.objects.clone()).unwrap_or_default();
                view.path_drag = Some((sel, k, path.points[k].pos, egui::Vec2::ZERO, snap));
            }
        }
    }
    if let Some((i, k, start, accum, snap)) = view.path_drag.take() {
        if response.drag_stopped() || !ui.input(|inp| inp.pointer.primary_down()) {
            let moved = view.doc.as_ref().and_then(|d| d.objects.get(i)).and_then(|o| o.npc_path.as_ref()).and_then(|p| p.points.get(k)).is_some_and(|q| q.pos != start);
            if moved {
                view.undo.push(Step::Objects(snap));
                view.redo.clear();
                view.edited = true;
            }
        } else {
            let accum = accum + response.drag_delta();
            // whole cells, like the objects
            let d = accum / (view.zoom.max(0.01) * 8.0);
            if let Some(q) = view.objects_mut().and_then(|objs| objs.get_mut(i)).and_then(|o| o.npc_path.as_mut()).and_then(|p| p.points.get_mut(k)) {
                q.pos = [(start[0] + d.x).round(), (start[1] + d.y).round(), 0.0];
            }
            view.path_drag = Some((i, k, start, accum, snap));
        }
    }
    // Objects tool: a drag that starts on the selected object moves it (whole cells); any other drag pans
    if objects_tool && view.path_drag.is_none() && response.drag_started_by(egui::PointerButton::Primary) {
        // grab the selected object when it is under the pointer (objects of other level groups often stand on the
        // same cell), else the topmost object there, which becomes the selection
        let press = ui.input(|i| i.pointer.press_origin()).or(response.interact_pointer_pos());
        let under = press.map(|p| under_pointer(&view.last_hits, p)).unwrap_or_default();
        let grab = view.selected.filter(|i| under.contains(i)).or_else(|| under.first().copied());
        if let Some(i) = grab {
            let start = view.doc.as_ref().and_then(|d| d.objects.get(i)).filter(|o| View2D::editable(o) && !o.deleted).map(|o| egui::pos2(o.x, o.y));
            if let Some(start) = start {
                if view.selected != Some(i) {
                    view.follow.clear();
                }
                view.selected = Some(i);
                let snap = view.doc.as_ref().map(|d| d.objects.clone()).unwrap_or_default();
                view.drag = Some((i, start, snap));
                view.drag_accum = egui::Vec2::ZERO;
            }
        }
    }
    if objects_tool && view.path_drag.is_none() && response.dragged_by(egui::PointerButton::Primary) {
        if let Some((i, start, snap)) = view.drag.clone() {
            view.drag_accum += response.drag_delta();
            let cells = view.drag_accum / (view.zoom * 8.0);
            let (dx, dy) = (cells.x.round().max(-start.x), cells.y.round().max(-start.y));
            let follow = view.follow.clone();
            if let Some(objs) = view.objects_mut() {
                for j in std::iter::once(i).chain(follow.into_iter().filter(|j| *j != i)) {
                    if let (Some(o), Some(s0)) = (objs.get_mut(j), snap.get(j)) {
                        o.x = (s0.x + dx).max(0.0);
                        o.y = (s0.y + dy).max(0.0);
                    }
                }
            }
        } else {
            view.pan += response.drag_delta();
            view.user_moved = true;
        }
    }
    if response.drag_stopped()
        && let Some((i, start, snap)) = view.drag.take() {
            let moved = view.doc.as_ref().and_then(|d| d.objects.get(i)).is_some_and(|o| o.x != start.x || o.y != start.y);
            if moved {
                view.undo.push(Step::Objects(snap));
                view.redo.clear();
                view.edited = true;
            }
        }
    if let Some(pos) = response.hover_pos() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            let old = view.zoom;
            view.zoom = (view.zoom * (scroll * 0.0025).exp()).clamp(0.1, 12.0);
            view.user_moved = true;
            let anchor = pos - rect.min - view.pan;
            view.pan -= anchor * (view.zoom / old - 1.0);
        }
    }
    view.canvas = rect.size();
    let (zoom, origin) = (view.zoom, rect.min + view.pan);
    let to_screen = |p: egui::Pos2| origin + p.to_vec2() * zoom;

    // Tiles / Collision tool: the left button paints
    if !objects_tool {
        let (primary_down, pressed, released, alt, shift) =
            ui.input(|i| (i.pointer.primary_down(), i.pointer.primary_pressed(), i.pointer.primary_released(), i.modifiers.alt, i.modifiers.shift));
        let pointer = response.interact_pointer_pos().or(response.hover_pos()).filter(|p| !over_rail(*p));
        match pointer {
            Some(p) => {
                let m = (p - origin) / zoom;
                let down = primary_down && response.is_pointer_button_down_on();
                let pressed = pressed && response.is_pointer_button_down_on();
                // a fast drag skips cells between two frames: walk the line from the last pointer position
                let from = view.last_paint.filter(|_| down && !pressed).unwrap_or(m);
                let steps = (((m - from).length() / 4.0).ceil() as usize).clamp(1, 400);
                for k in 1..=steps {
                    let at = from + (m - from) * (k as f32 / steps as f32);
                    let last = k == steps;
                    match view.tool {
                        Tool2D::Tiles => view.tile_input(at, down, pressed && k == 1, released && last, alt, shift),
                        _ => view.coll_input(at, down, pressed && k == 1, released && last),
                    }
                }
                view.last_paint = down.then_some(m);
            }
            None => {
                view.hover_cell = None;
                if released {
                    view.moving = None;
                    view.sel_anchor = None;
                    view.rect_anchor = None;
                    view.commit_strokes();
                }
            }
        }
    }

    let map_tex = view.tiles.as_ref().and_then(|t| t.tex.as_ref().map(|t| t.id())).or(view.map_tex.as_ref().map(|t| t.id()));
    if let Some(tex) = map_tex {
        painter.image(tex, egui::Rect::from_min_size(origin, size * zoom), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
    }
    // animated chips (braziers, water ...) are left out of the composed map and drawn at the current frame
    let anim_t = if view.animate { anim2d::now_frames(&ctx) } else { 0 };
    let map_px = |p: egui::Pos2| origin + p.to_vec2() * zoom;
    let mut animating = false;
    if let Some(map) = view.tiles.as_mut() {
        if map.has_anims() {
            animating = true;
            for shape in map.anim_shapes(anim_t, false, map_px) {
                painter.add(shape);
            }
        }
    }

    // tile grid, selection and brush preview
    if view.tool == Tool2D::Tiles
        && let Some(map) = view.tiles.as_ref() {
            let layer = view.layer.min(map.layers.len().saturating_sub(1));
            let g = map.geom(layer);
            let step = g.cell as f32 * zoom;
            let cell_rect = |cx: usize, cy: usize, w: usize, h: usize| {
                egui::Rect::from_min_size(to_screen(egui::pos2(((g.ox + cx) * g.cell) as f32, ((g.oy + cy) * g.cell) as f32)), egui::vec2(w as f32, h as f32) * step)
            };
            if view.show_grid && step >= 8.0 && g.cols > 0 {
                let area = cell_rect(0, 0, g.cols, g.rows);
                let line = egui::Stroke::new(1.0, egui::Color32::from_white_alpha(22));
                let first_x = (((rect.left() - area.left()) / step).floor().max(0.0)) as usize;
                let last_x = ((((rect.right() - area.left()) / step).ceil()).max(0.0) as usize).min(g.cols);
                for cx in first_x..=last_x {
                    let x = area.left() + cx as f32 * step;
                    painter.line_segment([egui::pos2(x, area.top().max(rect.top())), egui::pos2(x, area.bottom().min(rect.bottom()))], line);
                }
                let first_y = (((rect.top() - area.top()) / step).floor().max(0.0)) as usize;
                let last_y = ((((rect.bottom() - area.top()) / step).ceil()).max(0.0) as usize).min(g.rows);
                for cy in first_y..=last_y {
                    let y = area.top() + cy as f32 * step;
                    painter.line_segment([egui::pos2(area.left().max(rect.left()), y), egui::pos2(area.right().min(rect.right()), y)], line);
                }
            }
            if let Some([x, y, w, h]) = view.sel {
                let r = cell_rect(x, y, w, h);
                painter.rect_filled(r, 0.0, egui::Color32::from_rgba_unmultiplied(232, 184, 75, 30));
                painter.rect_stroke(r, 0.0, egui::Stroke::new(2.0, theme::ACCENT), egui::StrokeKind::Outside);
                if let (Some((gx, gy)), Some((cx, cy))) = (view.moving, view.hover_cell) {
                    let ghost = cell_rect(cx.saturating_sub(gx), cy.saturating_sub(gy), w, h);
                    painter.rect_stroke(ghost, 0.0, egui::Stroke::new(2.0, egui::Color32::WHITE), egui::StrokeKind::Outside);
                }
            }
            if let Some((cx, cy)) = view.hover_cell.filter(|_| response.hovered()) {
                let base = map.layers.get(layer).is_some_and(|l| l.base);
                match view.tile_tool {
                    TileTool::Paint if view.stamp_base == base => {
                        let w = view.stamp.0.max(1);
                        for (k, chip) in view.stamp.1.iter().enumerate() {
                            if *chip != EMPTY {
                                paint_chip(&painter, map, *chip, base, cell_rect(cx + k % w, cy + k / w, 1, 1), egui::Color32::from_white_alpha(190));
                            }
                        }
                        painter.rect_stroke(cell_rect(cx, cy, w, view.stamp.1.len() / w), 0.0, egui::Stroke::new(1.5, egui::Color32::WHITE), egui::StrokeKind::Outside);
                    }
                    TileTool::Rect if view.stamp_base == base => {
                        let (ax, ay) = view.rect_anchor.unwrap_or((cx, cy));
                        let (x0, y0, x1, y1) = (ax.min(cx), ay.min(cy), ax.max(cx), ay.max(cy));
                        let w = view.stamp.0.max(1);
                        if (x1 - x0 + 1) * (y1 - y0 + 1) <= 6000 {
                            for y in y0..=y1 {
                                for x in x0..=x1 {
                                    let chip = pattern_chip(w, &view.stamp.1, (x - x0) as i64, (y - y0) as i64);
                                    if chip != EMPTY {
                                        paint_chip(&painter, map, chip, base, cell_rect(x, y, 1, 1), egui::Color32::from_white_alpha(170));
                                    }
                                }
                            }
                        }
                        painter.rect_stroke(cell_rect(x0, y0, x1 - x0 + 1, y1 - y0 + 1), 0.0, egui::Stroke::new(1.5, egui::Color32::WHITE), egui::StrokeKind::Outside);
                        if view.rect_anchor.is_some() {
                            let label = format!("{} \u{d7} {}", x1 - x0 + 1, y1 - y0 + 1);
                            let at = cell_rect(x1, y1, 1, 1).right_bottom() + egui::vec2(6.0, 4.0);
                            let galley = painter.layout_no_wrap(label, egui::FontId::proportional(11.0), egui::Color32::WHITE);
                            painter.rect_filled(egui::Rect::from_min_size(at, galley.size()).expand(2.0), 3.0, egui::Color32::from_black_alpha(190));
                            painter.galley(at, galley, egui::Color32::WHITE);
                        }
                    }
                    TileTool::Fill if view.stamp_base == base => {
                        if let Some(&chip) = view.stamp.1.first().filter(|c| **c != EMPTY) {
                            paint_chip(&painter, map, chip, base, cell_rect(cx, cy, 1, 1), egui::Color32::from_white_alpha(190));
                        }
                        let r = cell_rect(cx, cy, 1, 1);
                        painter.rect_stroke(r, 0.0, egui::Stroke::new(1.5, egui::Color32::WHITE), egui::StrokeKind::Outside);
                        crate::ui::icons::paint(&painter, egui::Rect::from_min_size(r.right_bottom() + egui::vec2(3.0, 3.0), egui::vec2(14.0, 14.0)), crate::ui::icons::Icon::Bucket, egui::Color32::WHITE);
                    }
                    TileTool::Select => {}
                    _ => {
                        painter.rect_stroke(cell_rect(cx, cy, 1, 1), 0.0, egui::Stroke::new(1.5, egui::Color32::WHITE), egui::StrokeKind::Outside);
                    }
                }
            }
        }

    // objects: triggers, points and gimmicks under actors; remember screen rects for picking
    let objects = view.doc.as_ref().map(|d| d.objects.clone()).unwrap_or_default();
    let mut hits: Vec<(usize, egui::Rect)> = Vec::new();
    let selected = view.selected;
    // When showing All groups, collapse co-located copies of the same NPC onto one sprite with a `×N` badge
    let mut stack_count: HashMap<usize, usize> = HashMap::new();
    let mut stack_skip: std::collections::HashSet<usize> = std::collections::HashSet::new();
    if view.group.is_none() {
        let mut seen: Vec<(i64, f32, f32, Vec<usize>)> = Vec::new();
        for (i, o) in objects.iter().enumerate() {
            if !view.visible(o) || o.kind != "actor" {
                continue;
            }
            let Some(eid) = o.entity_id else { continue };
            if let Some((_, _, _, members)) = seen.iter_mut().find(|(e, x, y, _)| *e == eid && (x - o.x).abs() <= 1.0 && (y - o.y).abs() <= 1.0) {
                members.push(i);
            } else {
                seen.push((eid, o.x, o.y, vec![i]));
            }
        }
        for (_, _, _, members) in seen {
            if members.len() > 1 {
                let rep = members.iter().copied().find(|m| selected == Some(*m)).unwrap_or(members[0]);
                stack_count.insert(rep, members.len());
                for m in members {
                    if m != rep {
                        stack_skip.insert(m);
                    }
                }
            }
        }
    }
    // Sprites go into a slot reserved here, followed by the map chips the game draws over characters (attribute bit
    // 0x01: roof edges, wall tops, door lintels, a church altar), so those cover the sprites while the editor's
    // markers, outlines and labels drawn below stay on top of everything.
    let sprite_slot = painter.add(egui::Shape::Noop);
    // (feet on screen, sprite): the game depth-sorts characters by their screen row, the lower one in front
    let mut sprites: Vec<(f32, egui::Shape)> = Vec::new();
    // effects (light rays, glows, flames): drawn last, as the game draws its rays without a depth test
    let mut effects: Vec<egui::Shape> = Vec::new();
    // time-of-day ambient tint for 2D gimmicks & characters (evening warm, night cool dark; daytime = white)
    let sprite_tint = view.tiles.as_ref().map(|t| t.sprite_tint).unwrap_or_else(|| default_time_tint(&view.time));
    let walk_step = if view.animate { ((anim_t / 18) & 1) as usize } else { 0 };
    // characters with a walk path walk it (preview clock; Space pauses)
    let walk_t = crate::ui::preview_clock::now(&ctx);
    let walk_frames = (walk_t * anim2d::FPS) as u64;
    let mut walkers = false;
    for pass in 0..2 {
        for (i, o) in objects.iter().enumerate() {
            if !view.visible(o) || (pass == 0) == (o.kind == "actor") || stack_skip.contains(&i) {
                continue;
            }
            let sel = selected == Some(i);
            let changed = view.is_changed(o);
            let cell = egui::pos2(o.x * 8.0, o.y * 8.0);
            let r = match o.kind.as_str() {
                "monster_zone" => {
                    let r = egui::Rect::from_min_size(to_screen(cell), egui::vec2(o.w * 8.0, o.h * 8.0) * zoom);
                    let red = egui::Color32::from_rgb(255, 90, 80);
                    painter.rect_filled(r, 0.0, egui::Color32::from_rgba_unmultiplied(255, 90, 80, if sel { 60 } else { 22 }));
                    painter.rect_stroke(r, 0.0, egui::Stroke::new(if sel { 2.5 } else { 1.5 }, red), egui::StrokeKind::Inside);
                    if let Some(text) = crate::ui::panels::encounters_ui::node_summary(&o.props) {
                        let galley = painter.layout_no_wrap(text, egui::FontId::proportional(11.0), egui::Color32::WHITE);
                        let bg = egui::Rect::from_min_size(r.min + egui::vec2(4.0, 4.0), galley.size()).expand(2.0);
                        painter.rect_filled(bg, 3.0, egui::Color32::from_black_alpha(170));
                        painter.galley(bg.min + egui::vec2(2.0, 2.0), galley, egui::Color32::WHITE);
                    }
                    r
                }
                "trigger" => {
                    let r = egui::Rect::from_min_size(to_screen(cell), egui::vec2(o.w * 8.0, o.h * 8.0) * zoom);
                    painter.rect_filled(r, 0.0, egui::Color32::from_rgba_unmultiplied(80, 200, 255, if sel { 90 } else { 40 }));
                    painter.rect_stroke(r, 0.0, egui::Stroke::new(if sel { 2.0 } else { 1.0 }, egui::Color32::from_rgb(80, 200, 255)), egui::StrokeKind::Inside);
                    r
                }
                "point" => {
                    let c = to_screen(cell + egui::vec2(4.0, 4.0));
                    painter.circle_filled(c, (2.5 * zoom).clamp(2.0, 6.0), egui::Color32::from_rgb(255, 210, 80));
                    if sel {
                        painter.circle_stroke(c, (5.0 * zoom).clamp(5.0, 12.0), egui::Stroke::new(2.0, egui::Color32::WHITE));
                    }
                    egui::Rect::from_center_size(c, egui::vec2(10.0, 10.0))
                }
                "effect" => {
                    let lit = anim2d::lit(o.time, &view.time);
                    let sheet = o.sprite.clone().unwrap_or_default();
                    let tex = if lit { view.sprite(&ctx, &root, &sheet) } else { None };
                    // a custom sheet with its own (retimed) animation is listed under its own name
                    let anim = view.sprite_anims.get(&sheet).or_else(|| view.sprite_anims.get(anim2d::stem(&sheet))).and_then(|a| a.first());
                    let anchor = cell + egui::vec2(8.0, 8.0);
                    let mut bounds: Option<egui::Rect> = None;
                    if let (Some(tex), Some(anim)) = (&tex, anim) {
                        animating = true;
                        for q in anim.quads(anim_t, anchor) {
                            effects.push(anim2d::quad_shape(tex, &q, to_screen));
                            let r = egui::Rect::from_min_max(to_screen(q.dst.min), to_screen(q.dst.max));
                            bounds = Some(bounds.map_or(r, |b| b.union(r)));
                        }
                    }
                    let r = match bounds {
                        Some(b) => b,
                        None => {
                            // not lit at this time of day (or no sprite): a small sun / moon marker where it stands
                            let c = to_screen(anchor - egui::vec2(0.0, 4.0));
                            let rad = (3.0 * zoom).clamp(4.0, 9.0);
                            let col = if lit { egui::Color32::from_rgb(255, 200, 90) } else { egui::Color32::from_rgb(150, 170, 255) };
                            painter.circle_filled(c, rad, col.gamma_multiply(0.6));
                            painter.circle_stroke(c, rad, egui::Stroke::new(1.0, col));
                            egui::Rect::from_center_size(c, egui::vec2(rad * 2.5, rad * 2.5))
                        }
                    };
                    if sel {
                        painter.rect_stroke(r.expand(2.0), 2.0, egui::Stroke::new(2.0, theme::ACCENT), egui::StrokeKind::Outside);
                    }
                    if changed {
                        painter.circle_filled(r.right_top(), 3.5, theme::ACCENT);
                    }
                    if view.show_labels || sel {
                        let galley = painter.layout_no_wrap(o.label.clone(), egui::FontId::proportional(11.0), egui::Color32::WHITE);
                        let pos = r.center_top() - egui::vec2(0.0, 2.0);
                        let bg = egui::Rect::from_min_size(pos - egui::vec2(galley.size().x / 2.0, galley.size().y), galley.size()).expand(2.0);
                        painter.rect_filled(bg, 3.0, egui::Color32::from_black_alpha(190));
                        painter.galley(bg.min + egui::vec2(2.0, 2.0), galley, egui::Color32::WHITE);
                    }
                    r
                }
                "gimmick" => {
                    // like actors and effects, gimmick records anchor horizontally at x*8 + 8 (center of the
                    // doorway/footprint). Pots (g0020*) store their 16x16 body centered inside a 32x32 shatter
                    // frame (8 px transparent padding at the bottom) and record their top row, so their 32x32
                    // frame bottom sits at y*8 + 24 (putting the visible pot cleanly on [x*8..+16, y*8..+16]).
                    let spr_name = o.sprite.as_deref().unwrap_or("");
                    let tex = o.sprite.as_deref().and_then(|s| view.sprite(&ctx, &root, s));
                    let is_pot = o.label == "Pot" || anim2d::stem(spr_name) == "g0020";
                    let foot = cell + egui::vec2(8.0, if is_pot { 24.0 } else { 8.0 });
                    let r = match &tex {
                        Some(tex) => {
                            let (uv, frame) = if o.camp_prop.is_some() {
                                if let Some(w) = view.walk.get(spr_name).and_then(|w| w.as_ref()) {
                                    let (uv, frame, has_step) = w.frame(o.facing.unwrap_or(0x400), tex.size(), walk_step);
                                    if has_step {
                                        animating = true;
                                    }
                                    (uv, frame)
                                } else {
                                    sheet_frame(&view.sprite_frames, spr_name, tex.size(), |_, sz| first_frame(sz))
                                }
                            } else {
                                sheet_frame(&view.sprite_frames, spr_name, tex.size(), gimmick_frame)
                            };
                            let r = egui::Rect::from_min_size(to_screen(foot - egui::vec2(frame.x / 2.0, frame.y)), frame * zoom);
                            // Objects are drawn under the characters whatever their rows: a desk (g0502) put one cell
                            // below the Cobblestone priest showed behind him and the hero in the emulator
                            // (tools/emu/map2d_probe, 2026-12-05). Camp props (horse, forge) stay sorted with them.
                            let under_characters = if o.camp_prop.is_none() { -1.0e6 } else { 0.0 };
                            let sort_y = under_characters + if is_pot { r.bottom() - 8.0 * zoom } else { r.bottom() };
                            sprites.push((sort_y, egui::Shape::image(tex.id(), r, uv, sprite_tint)));
                            r
                        }
                        None => {
                            // no sprite of its own (bookshelf, sparkly spot): a marker on the cell
                            let c = to_screen(cell + egui::vec2(4.0, 4.0));
                            let rad = (6.0 * zoom).clamp(7.0, 16.0);
                            if o.glitter_row.is_some() {
                                // dark halo + bright gold 4-point star + white core so it stands out on any map
                                let halo = egui::Color32::from_rgba_unmultiplied(20, 18, 10, 185);
                                let gold = egui::Color32::from_rgb(255, 232, 70);
                                let core = egui::Color32::from_rgb(255, 255, 230);
                                painter.circle_filled(c, rad * 1.15, halo);
                                painter.circle_stroke(c, rad * 1.15, egui::Stroke::new(1.2, gold));
                                let (long, short) = (rad * 1.45, rad * 0.42);
                                painter.add(egui::Shape::convex_polygon(
                                    vec![c + egui::vec2(0.0, -long), c + egui::vec2(short, 0.0), c + egui::vec2(0.0, long), c + egui::vec2(-short, 0.0)],
                                    gold,
                                    egui::Stroke::NONE,
                                ));
                                painter.add(egui::Shape::convex_polygon(
                                    vec![c + egui::vec2(-long, 0.0), c + egui::vec2(0.0, -short), c + egui::vec2(long, 0.0), c + egui::vec2(0.0, short)],
                                    gold,
                                    egui::Stroke::NONE,
                                ));
                                painter.circle_filled(c, rad * 0.32, core);
                            } else {
                                let b = egui::Rect::from_center_size(c, egui::vec2(rad * 1.8, rad * 1.8));
                                painter.rect_filled(b, 2.0, egui::Color32::from_rgba_unmultiplied(110, 150, 255, 165));
                                painter.rect_stroke(b, 2.0, egui::Stroke::new(1.2, egui::Color32::from_rgb(190, 215, 255)), egui::StrokeKind::Inside);
                            }
                            egui::Rect::from_center_size(c, egui::vec2(rad * 2.4, rad * 2.4))
                        }
                    };
                    if sel {
                        painter.rect_stroke(r.expand(2.0), 2.0, egui::Stroke::new(2.0, theme::ACCENT), egui::StrokeKind::Outside);
                    }
                    if changed {
                        painter.circle_filled(r.right_top(), 3.5, theme::ACCENT);
                    }
                    if view.show_labels || sel {
                        let text = gimmick_text(o);
                        let text = if text.is_empty() { o.label.clone() } else { format!("{}: {text}", o.label) };
                        let pos = r.center_top() - egui::vec2(0.0, 2.0);
                        let galley = painter.layout_no_wrap(text, egui::FontId::proportional(11.0), egui::Color32::WHITE);
                        let bg = egui::Rect::from_min_size(pos - egui::vec2(galley.size().x / 2.0, galley.size().y), galley.size()).expand(2.0);
                        painter.rect_filled(bg, 3.0, egui::Color32::from_black_alpha(190));
                        painter.galley(bg.min + egui::vec2(2.0, 2.0), galley, egui::Color32::WHITE);
                    }
                    r
                }
                _ => {
                    // actor: the game draws a character's 16 px wide sprite from x*8 with its bottom edge at y*8 + 8
                    // (GPU draws of the Cobblestone church, tools/emu/depth2d_probe.py: priest record (35, 23) ->
                    // sprite 280..296 x 160..192), so the priest stands mid-altar, his feet on the altar's top edge
                    // party members carry their own sprite; NPCs are looked up by entity id
                    let dimmed = view.actor_dimmed(o) && !sel;
                    let sprite = o.sprite.clone().or_else(|| o.entity_id.and_then(|id| view.sprite_name(region, id)).map(str::to_owned));
                    let tex = sprite.as_deref().and_then(|s| view.sprite(&ctx, &root, s));
                    let home = cell + egui::vec2(8.0, 8.0);
                    let walking = o
                        .npc_path
                        .as_ref()
                        .filter(|_| crate::ui::panels::npc_walk::walking() && view.path_drag.is_none() && view.drag.is_none())
                        .and_then(|p| crate::ui::panels::npc_walk::walk_2d(p, [home.x, home.y], o.facing.unwrap_or(0x400), walk_t));
                    if walking.is_some() {
                        walkers = true;
                    }
                    let foot = walking.map_or(home, |(at, _, _)| egui::pos2(at[0], at[1]));
                    let facing = walking.map_or(o.facing.unwrap_or(0x400), |(_, f, _)| f);
                    let walk_step = match walking {
                        Some((_, _, true)) => ((walk_frames / 9) & 1) as usize,
                        _ => walk_step,
                    };
                    let tint = if dimmed {
                        egui::Color32::from_rgba_unmultiplied(sprite_tint.r(), sprite_tint.g(), sprite_tint.b(), 65)
                    } else {
                        sprite_tint
                    };
                    let r = match &tex {
                        Some(tex) => {
                            // the standing/idle-march frame of the actor's facing (the first .bspa frame can be a cutscene pose)
                            let walk = sprite
                                .as_deref()
                                .and_then(|s| view.walk.get(s))
                                .and_then(|w| w.as_ref())
                                .map(|w| w.frame(facing, tex.size(), walk_step));
                            let (uv, frame) = match walk {
                                Some((uv, frame, has_step)) => {
                                    if has_step {
                                        animating = true;
                                    }
                                    (uv, frame)
                                }
                                None => sheet_frame(&view.sprite_frames, sprite.as_deref().unwrap_or(""), tex.size(), |_, sz| first_frame(sz)),
                            };
                            let r = egui::Rect::from_min_size(to_screen(foot - egui::vec2(frame.x / 2.0, frame.y)), frame * zoom);
                            sprites.push((r.bottom(), egui::Shape::image(tex.id(), r, uv, tint)));
                            r
                        }
                        None => {
                            let r = egui::Rect::from_min_size(to_screen(foot - egui::vec2(6.0, 16.0)), egui::vec2(12.0, 16.0) * zoom);
                            painter.rect_filled(r, 2.0, egui::Color32::from_rgba_unmultiplied(255, 120, 60, if dimmed { 50 } else { 160 }));
                            r
                        }
                    };
                    // a walking character is picked, outlined and dragged at its own spot (the record's position)
                    let r = if foot != home {
                        let r = r.translate((home - foot) * zoom);
                        if !dimmed {
                            painter.add(egui::Shape::dashed_line(
                                &[r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()],
                                egui::Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(255, 170, 90, if sel { 220 } else { 90 })),
                                3.0,
                                3.0,
                            ));
                        }
                        r
                    } else {
                        r
                    };
                    if let Some(&n) = stack_count.get(&i) {
                        let badge = egui::Rect::from_min_size(r.right_top() + egui::vec2(-10.0, -4.0), egui::vec2(20.0, 12.0));
                        painter.rect_filled(badge, 3.0, egui::Color32::from_rgba_unmultiplied(24, 28, 36, 220));
                        painter.rect_stroke(badge, 3.0, egui::Stroke::new(1.0, if sel { theme::ACCENT } else { egui::Color32::from_rgb(90, 190, 255) }), egui::StrokeKind::Inside);
                        painter.text(badge.center(), egui::Align2::CENTER_CENTER, format!("\u{d7}{n}"), egui::FontId::proportional(9.5), theme::TEXT);
                    }
                    if sel {
                        painter.rect_stroke(r.expand(2.0), 2.0, egui::Stroke::new(2.0, theme::ACCENT), egui::StrokeKind::Outside);
                    }
                    if changed {
                        painter.circle_filled(r.right_top(), 3.5, theme::ACCENT);
                    }
                    if view.show_labels && !dimmed {
                        painter.text(r.center_bottom() + egui::vec2(0.0, 2.0), egui::Align2::CENTER_TOP, format!("#{}", o.entity_id.unwrap_or(-1)), egui::FontId::monospace(10.0), egui::Color32::WHITE);
                    }
                    r
                }
            };
            hits.push((i, r));
        }
    }
    sprites.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut sprites: Vec<egui::Shape> = sprites.into_iter().map(|(_, s)| s).collect();
    if let Some(upper) = view.tiles.as_ref().and_then(|t| t.upper_tex.as_ref()) {
        sprites.push(egui::Shape::image(upper.id(), egui::Rect::from_min_size(origin, size * zoom), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE));
    }
    if let Some(map) = view.tiles.as_mut() {
        sprites.extend(map.anim_shapes(anim_t, true, map_px));
    }
    sprites.extend(effects);
    painter.set(sprite_slot, egui::Shape::Vec(sprites));

    // walk paths of the characters (bright and numbered for the selected one)
    if crate::ui::panels::npc_walk::show_paths() {
        let hover = response.hover_pos();
        for (i, o) in objects.iter().enumerate() {
            let Some(path) = o.npc_path.as_ref().filter(|_| o.kind == "actor" && view.visible(o) && !stack_skip.contains(&i)) else { continue };
            if view.actor_dimmed(o) && selected != Some(i) {
                continue;
            }
            let sel = selected == Some(i);
            let base = path_base(o);
            let col = crate::ui::panels::npc_walk::PATH_COLOR;
            let col = if sel { col } else { col.gamma_multiply(if selected.is_some() { 0.3 } else { 0.6 }) };
            let pts: Vec<egui::Pos2> = path.points.iter().map(|q| to_screen(base + egui::vec2(q.pos[0], q.pos[1]) * 8.0)).collect();
            let n = pts.len();
            let segs = if n > 2 { n } else { n.saturating_sub(1) };
            let stroke = egui::Stroke::new(if sel { 2.5 } else { 1.3 }, col);
            for k in 0..segs {
                let (a, b) = (pts[k], pts[(k + 1) % n]);
                painter.line_segment([a, b], stroke);
                if sel && a.distance(b) > 16.0 {
                    let m = a + (b - a) * 0.5;
                    let d = (b - a).normalized();
                    let side = egui::vec2(-d.y, d.x);
                    painter.add(egui::Shape::convex_polygon(vec![m + d * 5.0, m - d * 3.0 + side * 3.5, m - d * 3.0 - side * 3.5], col, egui::Stroke::NONE));
                }
            }
            if let Some(first) = pts.first() {
                let h = to_screen(base);
                if h.distance(*first) > 2.0 {
                    painter.extend(egui::Shape::dashed_line(&[h, *first], egui::Stroke::new(1.0, col), 4.0, 3.0));
                }
            }
            let dragging = view.path_drag.as_ref().filter(|d| d.0 == i).map(|d| d.1);
            let picked = if sel { crate::ui::panels::npc_walk::selected_point(&ctx, &o.record_offset) } else { None };
            for (k, p) in pts.iter().enumerate() {
                let hovered = dragging.is_none() && hover.is_some_and(|h| h.distance(*p) < 9.0);
                let hot = sel && (dragging == Some(k) || hovered || (dragging.is_none() && picked == Some(k)));
                let r = if hot { 6.5 } else if sel { 4.8 } else { 2.3 };
                painter.circle_filled(*p, r, if hot { theme::ACCENT } else { col });
                if sel {
                    painter.circle_stroke(*p, r + 1.5, egui::Stroke::new(if hot { 2.0 } else { 1.0 }, if hot { egui::Color32::WHITE } else { egui::Color32::from_black_alpha(160) }));
                    painter.text(*p + egui::vec2(7.0, 6.0), egui::Align2::LEFT_TOP, format!("{}", k + 1), egui::FontId::proportional(11.0), theme::TEXT);
                }
                if sel && (dragging == Some(k) || hovered) {
                    ctx.set_cursor_icon(if dragging.is_some() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
                }
            }
        }
    }

    // walk grid drawn on top of upper tiles (roofs/railings), sprites, and effects so it is never obstructed
    if view.show_collision || view.tool == Tool2D::Collision {
        let active = view.coll_grid;
        let editing = view.tool == Tool2D::Collision;
        let filter = view.coll_filter;
        for (gi, g) in view.grids.iter_mut().enumerate() {
            if g.is_hidden_twin() || (g.w <= 1 && g.h <= 1) {
                continue;
            }
            let is_sel = active == Some(gi);
            let primary = match filter {
                CollFilter::All => true,
                CollFilter::Level(d) => g.grid_type == 0 && g.depth == d,
                CollFilter::Gadgets => g.grid_type != 0,
            };
            // When isolating a specific level, still show faint outlines of gadgets connected to that level
            let touches_level = match filter {
                CollFilter::Level(d) => g.grid_type != 0 && (g.from_depth == Some(d) || g.to_depth == Some(d)),
                _ => false,
            };
            if !primary && !is_sel && !touches_level {
                continue;
            }
            let r = egui::Rect::from_min_size(to_screen(egui::pos2(g.x as f32 * 8.0, g.y as f32 * 8.0)), egui::vec2(g.w as f32, g.h as f32) * 8.0 * zoom);
            let show_cells = primary || is_sel;
            if show_cells {
                let tex = g.texture(&ctx, level);
                let tint = if editing && active.is_some() && !is_sel && g.grid_type == 0 {
                    egui::Color32::from_white_alpha(95)
                } else {
                    egui::Color32::WHITE
                };
                painter.image(tex, r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), tint);
            }
            if editing || g.grid_type != 0 {
                let col = if is_sel { theme::ACCENT } else { g.outline_color() };
                let col = if !show_cells { col.gamma_multiply(0.55) } else { col };
                let width = if is_sel { 2.5 } else if g.grid_type != 0 { 1.6 } else { 1.0 };
                painter.rect_stroke(r, 0.0, egui::Stroke::new(width, col), egui::StrokeKind::Outside);
                if g.grid_type != 0 && r.width() >= 14.0 {
                    let text = g.kind_name();
                    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(10.5), egui::Color32::WHITE);
                    let pos = egui::pos2(r.center().x - galley.size().x * 0.5, r.top() - galley.size().y - 3.0);
                    let bg = egui::Rect::from_min_size(pos, galley.size()).expand(2.5);
                    painter.rect_filled(bg, 3.0, egui::Color32::from_black_alpha(if show_cells { 195 } else { 130 }));
                    painter.rect_stroke(bg, 3.0, egui::Stroke::new(1.0, col), egui::StrokeKind::Inside);
                    painter.galley(pos, galley, egui::Color32::WHITE);
                }
            }
        }
        // Live ghost preview when click-dragging to place a new gadget on the canvas
        if editing
            && matches!(view.coll_tool, CollTool::PlaceLadder | CollTool::PlaceStairs | CollTool::PlaceRope | CollTool::PlaceLedge)
            && let Some(p) = response.hover_pos().filter(|p| !over_rail(*p))
        {
            let m = (p - origin) / zoom;
            let cur = ((m.x / 8.0).floor() as i64, (m.y / 8.0).floor() as i64);
            let (gx, gy, gw, gh) = View2D::coll_place_rect(view.coll_tool, view.coll_place_anchor, cur);
            let (col, label) = match view.coll_tool {
                CollTool::PlaceLadder => (egui::Color32::from_rgb(70, 220, 255), format!("Drag to draw Ladder ({gw}×{gh})")),
                CollTool::PlaceStairs => (egui::Color32::from_rgb(255, 180, 60), format!("Drag to draw Stairs ({gw}×{gh})")),
                CollTool::PlaceRope => (
                    egui::Color32::from_rgb(220, 220, 255),
                    format!("Drag {} Rope ({gw}×{gh})", if gh >= gw { "Vertical" } else { "Horizontal" }),
                ),
                _ => (egui::Color32::from_rgb(235, 95, 225), format!("Click/drag Drop Ledge ({gw}×{gh})")),
            };
            let gr = egui::Rect::from_min_size(to_screen(egui::pos2(gx as f32 * 8.0, gy as f32 * 8.0)), egui::vec2(gw as f32, gh as f32) * 8.0 * zoom);
            painter.rect_filled(gr, 0.0, col.gamma_multiply(0.28));
            painter.rect_stroke(gr, 0.0, egui::Stroke::new(2.0, col), egui::StrokeKind::Outside);
            let galley = painter.layout_no_wrap(label, egui::FontId::proportional(11.0), egui::Color32::WHITE);
            let pos = egui::pos2(gr.center().x - galley.size().x * 0.5, gr.top() - galley.size().y - 4.0);
            let bg = egui::Rect::from_min_size(pos, galley.size()).expand(3.0);
            painter.rect_filled(bg, 3.0, egui::Color32::from_black_alpha(200));
            painter.galley(pos, galley, egui::Color32::WHITE);
        }
    }
    if ((animating && view.animate) || walkers) && !crate::ui::preview_clock::paused() {
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }

    // event badges over characters (talk event "!", "appears only while" eye), as in the 3D viewport
    let badge_actors: Vec<(egui::Rect, i64)> = hits
        .iter()
        .filter_map(|(i, r)| objects.get(*i).filter(|o| o.kind == "actor" && o.party_member.is_none()).and_then(|o| Some((*r, o.entity_id?))))
        .collect();
    crate::ui::panels::editor::level_events::draw_badges_2d(&app.panels.editor.level_events, level, &painter, &badge_actors);
    view.last_hits = hits.clone();
    // Alt+click: a new last point of the selected character's walk path
    let alt_add = objects_tool && response.clicked() && ui.input(|i| i.modifiers.alt);
    if alt_add
        && let (Some(p), Some(sel)) = (response.interact_pointer_pos(), view.selected)
        && objects.get(sel).is_some_and(|o| o.kind == "actor" && o.party_member.is_none() && !o.deleted && View2D::editable(o))
    {
        let m = (p - origin) / zoom;
        view.snapshot();
        if let Some(o) = view.objects_mut().and_then(|objs| objs.get_mut(sel)) {
            let off = (m - path_base(o).to_vec2()) / 8.0;
            let dim = dqxi_formats::npc_path::Dim::D2;
            let path = o.npc_path.get_or_insert_with(|| dqxi_formats::npc_path::NpcPath {
                points: vec![dqxi_formats::npc_path::PathPoint::new(dim, [0.0; 3])],
                header_tail: vec![],
            });
            path.points.push(dqxi_formats::npc_path::PathPoint::new(dim, [off.x.round(), off.y.round(), 0.0]));
        }
    }
    // a click on a walk path point of the selected character picks that point (the character stays selected)
    let path_click = (objects_tool && response.clicked() && !alt_add && crate::ui::panels::npc_walk::show_paths())
        .then(|| {
            let p = response.interact_pointer_pos()?;
            let o = objects.get(view.selected?).filter(|o| !o.deleted && View2D::editable(o))?;
            let path = o.npc_path.as_ref()?;
            let base = path_base(o);
            let k = path_point_at(path, base, origin, zoom, p)?;
            Some((o.record_offset.clone(), k))
        })
        .flatten();
    if let Some((id, k)) = &path_click {
        crate::ui::panels::npc_walk::select_point(ui.ctx(), id, Some(*k));
    }
    if objects_tool && response.clicked() && !alt_add && path_click.is_none() {
        // clicking again on stacked objects cycles through them
        let under = response.interact_pointer_pos().map(|p| under_pointer(&hits, p)).unwrap_or_default();
        view.selected = match view.selected.and_then(|s| under.iter().position(|i| *i == s)) {
            Some(k) => under.get((k + 1) % under.len()).copied(),
            None => under.first().copied(),
        };
        view.follow.clear();
    }
    if let Some(p) = response.hover_pos() {
        if objects_tool
            && let Some((i, _)) = hits.iter().rev().find(|(_, r)| r.contains(p)) {
                let o = &objects[*i];
                response.clone().on_hover_text(describe(o, view.sprite_name(region, o.entity_id.unwrap_or(-1))));
            }
        let m = (p - origin) / zoom;
        let (cx, cy) = ((m.x / 8.0).floor(), (m.y / 8.0).floor());
        let narrow = rect.width() < 700.0;
        let text = match view.tool {
            Tool2D::Objects => {
                if narrow {
                    format!("cell {cx}, {cy}")
                } else {
                    format!("cell {cx}, {cy}  (8 px)  \u{b7}  drag: move object or pan  \u{b7}  wheel: zoom  \u{b7}  click: select")
                }
            }
            Tool2D::Tiles => {
                let what = match (view.tiles.as_ref(), view.hover_cell) {
                    (Some(map), Some((tx, ty))) => {
                        let layer = view.layer.min(map.layers.len().saturating_sub(1));
                        match map.get(layer, tx, ty) {
                            EMPTY => format!("{} ({tx}, {ty}): empty", map.layer_name(layer)),
                            c => format!("{} ({tx}, {ty}): chip {c}", map.layer_name(layer)),
                        }
                    }
                    _ => "outside layer".to_string(),
                };
                let layer_hidden = view.tiles.as_ref().is_some_and(|m| m.hidden.get(view.layer).copied().unwrap_or(false));
                let brush_wrong = matches!(view.tile_tool, TileTool::Paint | TileTool::Rect | TileTool::Fill)
                    && view.tiles.as_ref().and_then(|m| m.layers.get(view.layer)).is_some_and(|l| l.base != view.stamp_base);
                if layer_hidden && view.tile_tool != TileTool::Select {
                    format!("{what}  \u{b7}  this layer is hidden: show it in the Layers panel to paint")
                } else if brush_wrong {
                    format!("{what}  \u{b7}  the brush holds {} tiles: pick one for this layer", if view.stamp_base { "ground" } else { "overlay" })
                } else if narrow {
                    what
                } else {
                    format!("{what}  \u{b7}  left: {}  \u{b7}  Alt+click: pick  \u{b7}  R / X / Y: turn the brush  \u{b7}  right-drag: pan", match view.tile_tool {
                        TileTool::Paint => "paint (Shift+click: line)",
                        TileTool::Erase => "erase",
                        TileTool::Rect => "drag a rectangle",
                        TileTool::Fill => "fill",
                        TileTool::Pick => "pick",
                        TileTool::Select => "select / move",
                    })
                }
            }
            Tool2D::Collision => match view.coll_pick(cx as i64, cy as i64) {
                Some((g, cell)) => {
                    let grid = &view.grids[g];
                    let zone = grid.zones.get(cell).copied().unwrap_or(0xFF);
                    if narrow {
                        format!(
                            "({cx}, {cy}) flags {}{}",
                            grid.flags[cell],
                            if grid.flags[cell] & BLOCKED != 0 { " blocked" } else { " walk" }
                        )
                    } else {
                        format!(
                            "cell {cx}, {cy}  \u{b7}  grid {g}  \u{b7}  flags {}{}{}  \u{b7}  left: paint  \u{b7}  right-drag: pan",
                            grid.flags[cell],
                            if grid.flags[cell] & BLOCKED != 0 { " (blocked)" } else { " (walkable)" },
                            if zone == 0xFF { String::new() } else { format!("  \u{b7}  zone {zone}") }
                        )
                    }
                }
                None => format!("cell {cx}, {cy}  \u{b7}  no walk grid"),
            },
        };
        let galley = painter.layout_no_wrap(text, egui::FontId::proportional(11.0), theme::TEXT_DIM);
        let pos = rect.left_bottom() + egui::vec2(8.0, -6.0 - galley.size().y);
        painter.rect_filled(egui::Rect::from_min_size(pos, galley.size()).expand(3.0), 3.0, egui::Color32::from_black_alpha(170));
        painter.galley(pos, galley, theme::TEXT_DIM);
    }

    // Bottom-right canvas HUD: metadata + clickable zoom pill
    let changes = view.change_count();
    let zoom_pct = format!("{:.0}%", view.zoom * 100.0);
    egui::Area::new(egui::Id::unique("editor2d_hud_br"))
        .fixed_pos(rect.right_bottom() - egui::vec2(8.0, 6.0))
        .pivot(egui::Align2::RIGHT_BOTTOM)
        .order(egui::Order::Middle)
        .show(&ctx, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_black_alpha(175))
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .corner_radius(4.0)
                .inner_margin(egui::Margin::symmetric(7, 2))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if changes > 0 {
                            ui.label(egui::RichText::new(format!("\u{25cf} {changes} 2D edit(s)")).color(theme::ACCENT).size(11.0))
                                .on_hover_text("2D objects, tiles and collision edits — saved with Save / Save to mod");
                        }
                        if n_exits > 0 {
                            ui.label(theme::faint_label(format!("{n_exits} exits (in Inspector)")));
                        }
                        if let Some(bg) = background.as_deref().filter(|b| *b != level) {
                            ui.label(theme::faint_label(format!("map: {bg}")))
                                .on_hover_text("This level shares another level's 2D tile map: tile edits affect every level using it");
                        }
                        if ui
                            .add(egui::Button::new(egui::RichText::new(zoom_pct).monospace().size(11.0).color(theme::TEXT_DIM)).frame(false))
                            .on_hover_text("Click to fit map to view  (F)")
                            .clicked()
                        {
                            view.fit = true;
                        }
                    });
                });
        });
    let status = &mut app.panels.editor.status;
    app.panels.editor.view2d.effect_picker_window(&ctx, &root, status);
}

impl View2D {
    /// Visual, animated card-grid picker for 2D Light & Effects (`effect_donors`).
    fn effect_picker_window(&mut self, ctx: &egui::Context, root: &Path, status: &mut String) {
        if !self.fx_picker_open {
            return;
        }
        let mut open = self.fx_picker_open;
        let mut picked: Option<Donor2D> = None;
        let t = if self.fx_picker_anim { anim2d::now_frames(ctx) } else { 0 };
        let keep_open = ctx.input(|i| i.modifiers.shift);
        let mut any_anim = false;
        let anchor = self.fx_picker_anchor.unwrap_or_else(|| egui::Rect::from_center_size(ctx.content_rect().center_top() + egui::vec2(0.0, 80.0), egui::Vec2::ZERO));
        let mut animate = self.fx_picker_anim;
        AppWindow::popover("editor2d_fx_picker", "Light & Effects", anchor)
            .size(540.0, 500.0)
            .resizable(true)
            .min_size(300.0, 240.0)
            .header(|ui| {
                ui.checkbox(&mut animate, "Animate")
                    .on_hover_text("Play each effect's live .bspa animation in the preview cards");
            })
            .show(ctx, &mut open, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.fx_picker_filter).hint_text("Filter lights & effects\u{2026}").desired_width(ui.available_width() - 34.0));
                    if !self.fx_picker_filter.is_empty()
                        && crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Clear filter").clicked()
                    {
                        self.fx_picker_filter.clear();
                    }
                });
                ui.label(theme::faint_label("Click a card to add it to the map (Shift+click to keep this window open)."));
                ui.separator();

                let q = self.fx_picker_filter.trim().to_lowercase();
                let mut seen = std::collections::HashSet::new();
                let items: Vec<&Donor2D> = effect_donors(root)
                    .iter()
                    .filter(|d| {
                        let stem = d.object["sprite_type"].as_str().unwrap_or("");
                        if !seen.insert(stem.to_string()) {
                            return false;
                        }
                        if q.is_empty() {
                            return true;
                        }
                        d.title.to_lowercase().contains(&q) || stem.to_lowercase().contains(&q)
                    })
                    .collect();

                if items.is_empty() {
                    ui.label(theme::faint_label("No matching light or effect sprites."));
                    return;
                }

                let card_w = 112.0;
                let card_h = 104.0;
                let gap = 8.0;
                let cols = ((ui.available_width() + gap) / (card_w + gap)).floor().max(2.0) as usize;
                egui::ScrollArea::vertical().id_salt("fx_picker_grid").auto_shrink([false, false]).show(ui, |ui| {
                    for row in items.chunks(cols) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for d in row {
                                let stem = d.object["sprite_type"].as_str().unwrap_or("");
                                let sheet = d.object["sprite"].as_str().unwrap_or(stem).to_string();
                                let name = d.title.split(" (").next().unwrap_or(&d.title);
                                let (rect, resp) = ui.allocate_exact_size(egui::vec2(card_w, card_h), egui::Sense::click());
                                let fill = if resp.hovered() { theme::BG_HOVER } else { theme::BG_INPUT };
                                let stroke = if resp.hovered() { theme::ACCENT } else { theme::BORDER };
                                ui.painter().rect_filled(rect, 5.0, fill);
                                ui.painter().rect_stroke(rect, 5.0, egui::Stroke::new(1.0, stroke), egui::StrokeKind::Inside);

                                // Dark preview box for additive glows / rays / flames
                                let pbox = egui::Rect::from_min_size(rect.min + egui::vec2(6.0, 6.0), egui::vec2(card_w - 12.0, 62.0));
                                ui.painter().rect_filled(pbox, 3.0, egui::Color32::from_rgb(16, 18, 26));
                                let tex = self.sprite(ctx, root, &sheet);
                                let anim = self
                                    .sprite_anims
                                    .get(&sheet)
                                    .or_else(|| self.sprite_anims.get(anim2d::stem(&sheet)))
                                    .and_then(|a| a.first())
                                    .cloned();
                                if let (Some(tex), Some(anim)) = (&tex, &anim) {
                                    any_anim = true;
                                    let quads = anim.quads(t, egui::Pos2::ZERO);
                                    if !quads.is_empty() {
                                        let mut bb = quads[0].dst;
                                        for q in &quads[1..] {
                                            bb = bb.union(q.dst);
                                        }
                                        let bw = bb.width().max(1.0);
                                        let bh = bb.height().max(1.0);
                                        let sc = ((pbox.width() - 8.0) / bw).min((pbox.height() - 8.0) / bh).clamp(0.25, 3.0);
                                        let bc = bb.center();
                                        let pc = pbox.center();
                                        let to_box = |p: egui::Pos2| pc + (p - bc) * sc;
                                        let clipped = ui.painter().with_clip_rect(pbox);
                                        for q in &quads {
                                            clipped.add(anim2d::quad_shape(tex, q, to_box));
                                        }
                                    }
                                } else if let Some(tex) = &tex {
                                    let [tw, th] = tex.size();
                                    let sc = ((pbox.width() - 8.0) / tw.max(1) as f32).min((pbox.height() - 8.0) / th.max(1) as f32).clamp(0.25, 3.0);
                                    let dst = egui::Rect::from_center_size(pbox.center(), egui::vec2(tw as f32 * sc, th as f32 * sc));
                                    ui.painter().image(tex.id(), dst, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                                }

                                // Name + stem ID below the preview
                                let name_pos = egui::pos2(rect.center().x, pbox.bottom() + 4.0);
                                ui.painter().text(name_pos, egui::Align2::CENTER_TOP, name, egui::FontId::proportional(11.0), theme::TEXT);
                                let stem_pos = egui::pos2(rect.center().x, pbox.bottom() + 18.0);
                                ui.painter().text(stem_pos, egui::Align2::CENTER_TOP, &sheet, egui::FontId::monospace(9.5), theme::TEXT_DIM);

                                if resp.on_hover_text(format!("{name} ({sheet}) \u{b7} from {}", d.level)).clicked() {
                                    picked = Some((*d).clone());
                                }
                            }
                        });
                        ui.add_space(gap);
                    }
                });
            });
        self.fx_picker_anim = animate;
        if any_anim && self.fx_picker_anim && open {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
        if let Some(d) = picked {
            self.tool = Tool2D::Objects;
            if let Err(e) = self.add_from_donor(&d) {
                *status = e;
            }
            if !keep_open {
                open = false;
            }
        }
        self.fx_picker_open = open;
    }
}

/// Objects under a screen point, topmost first: actors (drawn last) before triggers/points, smaller rects first.
/// Where a character's walk path offsets (in cells) start, in pixels: its feet (x * 8 + 8, y * 8 + 8).
/// The walk path point under the pointer `p` (screen), if any; `base` = the character's cell corner in map pixels.
fn path_point_at(path: &dqxi_formats::npc_path::NpcPath, base: egui::Pos2, origin: egui::Pos2, zoom: f32, p: egui::Pos2) -> Option<usize> {
    path.points
        .iter()
        .enumerate()
        .map(|(k, q)| (k, (origin + (base + egui::vec2(q.pos[0], q.pos[1]) * 8.0).to_vec2() * zoom).distance(p)))
        .filter(|(_, d)| *d < 9.0)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(k, _)| k)
}

fn path_base(o: &Obj2D) -> egui::Pos2 {
    egui::pos2(o.x * 8.0 + 8.0, o.y * 8.0 + 8.0)
}

fn under_pointer(hits: &[(usize, egui::Rect)], p: egui::Pos2) -> Vec<usize> {
    let mut found: Vec<(usize, usize, f32)> = hits.iter().enumerate().filter(|(_, (_, r))| r.contains(p)).map(|(order, (i, r))| (order, *i, r.area())).collect();
    found.sort_by(|a, b| a.2.total_cmp(&b.2).then(b.0.cmp(&a.0)));
    found.into_iter().map(|(_, i, _)| i).collect()
}

/// "Light rays (day)" from the effect's sheet and time word.
fn effect_label(o: &Obj2D) -> String {
    let name = o.label.split(" (").next().unwrap_or("Effect").to_string();
    let day = match (o.time.unwrap_or(0) >> 8) & 3 {
        1 => "day",
        2 => "night",
        3 => "always",
        _ => "never",
    };
    format!("{name} ({day})")
}

fn describe(o: &Obj2D, sprite: Option<&str>) -> String {
    match o.kind.as_str() {
        "actor" if o.party_member.is_some() => format!("{} (party layout, work {}) at ({}, {})", o.label, o.work, o.x, o.y),
        "monster_zone" => format!("Monster zone at ({}, {}) size {} x {}", o.x, o.y, o.w, o.h),
        "actor" => format!("Actor #{} at ({}, {}){}", o.entity_id.unwrap_or(-1), o.x, o.y, sprite.map(|s| format!("  \u{b7}  sprite {s}")).unwrap_or_default()),
        "trigger" => format!("Trigger at ({}, {}) size {} x {}", o.x, o.y, o.w, o.h),
        "effect" => format!("{} at ({}, {})  \u{b7}  sprite {}", o.label, o.x, o.y, o.sprite.as_deref().unwrap_or("?")),
        "gimmick" => {
            let text = gimmick_text(o);
            format!("{} at ({}, {}){}", o.label, o.x, o.y, if text.is_empty() { String::new() } else { format!("  \u{b7}  {text}") })
        }
        _ => format!("{} at ({}, {})", o.kind, o.x, o.y),
    }
}

/// Inspector part for the 2D view: the selected 2D object (and the level's exits, which have no position).
/// Returns the selected actor's entity id so the caller can show its Dialogue section.
pub fn inspector(app: &mut ViewerApp, ui: &mut egui::Ui, region: i32) -> Option<i64> {
    let root = app.dirs.root.clone();
    let ctx = ui.ctx().clone();
    let view = &mut app.panels.editor.view2d;
    let doc = view.doc.as_ref()?;
    let exits: Vec<Obj2D> = doc.objects.iter().filter(|o| o.kind == "exit").cloned().collect();
    let level = doc.level.clone();
    let picked = view.selected.and_then(|i| doc.objects.get(i)).cloned();
    let picked_index = view.selected;
    let mut actor = None;
    match view.tool {
        Tool2D::Tiles => {
            egui::CollapsingHeader::new(egui::RichText::new("Tiles").strong()).default_open(true).show(ui, |ui| {
                if let Some(map) = view.tiles.as_ref() {
                    ui.label(theme::faint_label(format!(
                        "{} x {} px \u{b7} {} layers \u{b7} {} chips. A chip is one tile of the sheet in one of 8 orientations; a cell holds a chip id.",
                        map.width,
                        map.height,
                        map.layers.len(),
                        map.chips.len()
                    )));
                    ui.label(theme::faint_label("Ground layers use 16 px tiles, overlay layers 8 px see-through tiles. The Layers panel (P) chooses the layer you paint on and hides or shows layers; the tileset below it is the map's tile picture: click or drag over it to pick a brush, turn the brush with R / Shift+R / X / Y. A turned tile the map lacks becomes a new chip, appended to the map's chip table on save (emulator-proven, tools/emu/edit2d_probe.py). Add tiles puts a picture or tiles of another map into the sheet's empty slots; Save to mod redraws those slots in the map's .bch (not emulator-tested yet)."));
                    if map.bg != level {
                        ui.label(egui::RichText::new(format!("This level draws the map of {}: tile changes show in every level sharing it.", map.bg)).color(theme::WARN));
                    }
                }
            });
            animated_tile_section(ui, view);
        }
        Tool2D::Collision => {
            egui::CollapsingHeader::new(egui::RichText::new("Elevation & Traversals").strong()).default_open(true).show(ui, |ui| {
                if matches!(view.coll_tool, CollTool::PlaceLadder | CollTool::PlaceRope | CollTool::PlaceStairs) {
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut view.coll_paint_tiles, "Draw tiles")
                            .on_hover_text("Automatically paint matching ladder / rope / stairs tiles from this map onto the overlay layer when placing");
                        if view.coll_paint_tiles {
                            view.traversal_style_swatches(ui);
                        }
                    });
                    ui.add_space(4.0);
                }
                let lvls = view.coll_levels();
                ui.label(egui::RichText::new("Elevation level (for painting)").strong().size(12.0));
                ui.horizontal_wrapped(|ui| {
                    for &d in &lvls {
                        let sel = view.coll_filter == CollFilter::Level(d);
                        if ui.selectable_label(sel, View2D::level_label(d)).clicked() {
                            view.coll_filter = CollFilter::Level(d);
                            view.coll_grid = None;
                            view.coll_tool = CollTool::Paint;
                        }
                    }
                    if ui.selectable_label(view.coll_filter == CollFilter::Gadgets, "Traversals").clicked() {
                        view.coll_filter = CollFilter::Gadgets;
                        view.coll_grid = None;
                    }
                    if ui.selectable_label(view.coll_filter == CollFilter::All, "All").clicked() {
                        view.coll_filter = CollFilter::All;
                        view.coll_grid = None;
                    }
                });
                ui.label(theme::faint_label("Pick a level above to isolate & paint only that floor without other levels getting in the way."));

                ui.add_space(6.0);
                ui.separator();
                ui.label(egui::RichText::new("Ladders, Stairs & Ledges").strong().size(12.0));
                let gadgets: Vec<usize> = view
                    .grids
                    .iter()
                    .enumerate()
                    .filter(|(_, g)| !g.is_hidden_twin() && (g.grid_type != 0 || g.is_new))
                    .map(|(i, _)| i)
                    .collect();
                if gadgets.is_empty() {
                    ui.label(theme::faint_label("No ladders, stairs or ledges yet. Pick a tool on the left rail and drag on the map to draw one."));
                } else {
                    egui::ScrollArea::vertical().id_salt("coll_gadget_list").max_height(140.0).show(ui, |ui| {
                        for gi in gadgets {
                            let g = &view.grids[gi];
                            let sel = view.coll_grid == Some(gi);
                            let tag = if g.is_new { " [new]" } else if g.change_count() > 0 { " *" } else { "" };
                            let label = format!("{}  ({}, {}){tag}", g.kind_name(), g.x, g.y);
                            ui.horizontal(|ui| {
                                let (dot, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                                ui.painter().circle_filled(dot.center(), 3.5, g.outline_color());
                                if ui.selectable_label(sel, label).clicked() {
                                    view.coll_grid = Some(gi);
                                    view.coll_tool = CollTool::Select;
                                }
                            });
                        }
                    });
                }

                if let Some(gi) = view.coll_grid
                    && gi < view.grids.len()
                    && !view.grids[gi].is_hidden_twin()
                {
                    ui.add_space(6.0);
                    ui.separator();
                    let (kind_title, is_new, gtype, gx, gy, gw, gh, gdepth, gfd, gtd) = {
                        let g = &view.grids[gi];
                        (g.kind_name(), g.is_new, g.grid_type, g.x, g.y, g.w, g.h, g.depth, g.from_depth, g.to_depth)
                    };
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(kind_title).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if is_new && crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Delete, true, "Delete this traversal").clicked() {
                                view.delete_gadget(gi);
                            }
                        });
                    });
                    if view.coll_grid == Some(gi) {
                        ui.label(theme::faint_label("Tip: drag this directly on the map in Move mode."));
                        let (mut nx, mut ny) = (gx, gy);
                        ui.horizontal(|ui| {
                            ui.label(theme::faint_label("Pos"));
                            let c1 = ui.add(egui::DragValue::new(&mut nx).range(0..=512).speed(0.2).prefix("x ")).changed();
                            let c2 = ui.add(egui::DragValue::new(&mut ny).range(0..=512).speed(0.2).prefix("y ")).changed();
                            if c1 || c2 {
                                view.move_grid(gi, nx, ny);
                            }
                        });
                        if is_new {
                            if gtype == 3 {
                                let mut nh = gh;
                                ui.horizontal(|ui| {
                                    ui.label(theme::faint_label("Height"));
                                    if ui.add(egui::Slider::new(&mut nh, 4..=32).suffix(" cells")).changed() {
                                        view.resize_gadget(gi, 4, nh);
                                    }
                                });
                            } else {
                                let (mut nw, mut nh) = (gw, gh);
                                ui.horizontal(|ui| {
                                    ui.label(theme::faint_label("Size"));
                                    let c1 = ui.add(egui::DragValue::new(&mut nw).range(2..=64).speed(0.2).prefix("w ")).changed();
                                    let c2 = ui.add(egui::DragValue::new(&mut nh).range(2..=64).speed(0.2).prefix("h ")).changed();
                                    if c1 || c2 {
                                        view.resize_gadget(gi, nw, nh);
                                    }
                                });
                            }
                        }
                        if matches!(gtype, 1..=4) {
                            let mut fd = gfd.unwrap_or(0);
                            let mut td = gtd.unwrap_or(3);
                            let mut changed_d = false;
                            ui.horizontal(|ui| {
                                ui.label(theme::faint_label("Bottom"));
                                egui::ComboBox::from_id_salt(("gadget_from", gi))
                                    .selected_text(View2D::level_label(fd))
                                    .width(88.0)
                                    .show_ui(ui, |ui| {
                                        for &d in &lvls {
                                            if ui.selectable_label(fd == d, View2D::level_label(d)).clicked() {
                                                fd = d;
                                                changed_d = true;
                                            }
                                        }
                                    });
                                ui.label(theme::faint_label("→ Top"));
                                egui::ComboBox::from_id_salt(("gadget_to", gi))
                                    .selected_text(View2D::level_label(td))
                                    .width(88.0)
                                    .show_ui(ui, |ui| {
                                        for &d in &lvls {
                                            if ui.selectable_label(td == d, View2D::level_label(d)).clicked() {
                                                td = d;
                                                changed_d = true;
                                            }
                                        }
                                    });
                            });
                            if changed_d {
                                view.set_gadget_depths(gi, fd, td);
                            }
                            if crate::ui::widgets::btn(ui, "Connect to floors")
                                .on_hover_text("Marks the floor cells at the bottom and top of this ladder/stairs so the player can step on and off it.")
                                .clicked()
                            {
                                let n = view.stamp_gadget_entries(gi);
                                view.note = Some(if n > 0 {
                                    (false, format!("Connected {n} floor entry cell(s)."))
                                } else {
                                    (true, "No matching floor overlapped the top/bottom of this traversal.".into())
                                });
                            }
                        } else if gtype == 0 {
                            let mut d = gdepth;
                            ui.horizontal(|ui| {
                                ui.label(theme::faint_label("Elevation"));
                                if ui.add(egui::DragValue::new(&mut d).range(0..=64).speed(0.2).prefix("Level ")).changed() {
                                    view.grids[gi].depth = d;
                                    view.edited = true;
                                }
                            });
                        }
                    }
                }
                if let Some((err, msg)) = &view.note {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(msg).size(11.0).color(if *err { theme::WARN } else { theme::ACCENT }));
                }
            });
        }
        Tool2D::Objects => {}
    }
    egui::CollapsingHeader::new(egui::RichText::new("2D object").strong()).default_open(true).show(ui, |ui| {
        let Some(o) = &picked else {
            ui.label(theme::faint_label("Objects tool: click an actor, chest, pot, door, trigger or point in the 2D view."));
            return;
        };
        let sprite = o.entity_id.and_then(|id| view.sprite_name(region, id)).map(str::to_owned);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(describe(o, None)).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Deselect  (Esc)").clicked() {
                    view.selected = None;
                    view.follow.clear();
                }
            });
        });
        if let (Some(i), true) = (picked_index, View2D::editable(o)) {
            let mut working = o.clone();
            ui.horizontal_wrapped(|ui| {
                for (name, _) in &o.fields {
                    // Loot fields have their own user-friendly editor below
                    if matches!(name.as_str(), "drop_row" | "glitter_row" | "book_item" | "sign_word" | "destination_map") {
                        continue;
                    }
                    // NPCs: the character picker below (party members keep the raw id)
                    if name == "entity_id" && o.party_member.is_none() && o.array == "+0xD8" {
                        continue;
                    }
                    let label = match name.as_str() {
                        "entity_id" => "entity id",
                        other => other,
                    };
                    ui.label(theme::faint_label(label));
                    let mut v = working.get(name);
                    if ui.add(egui::DragValue::new(&mut v).range(0..=0xFFFF).speed(0.2)).changed() {
                        working.set(name, v);
                    }
                }
            });
            if o.kind == "actor" && o.party_member.is_none() && o.array == "+0xD8" && o.fields.iter().any(|(n, _)| n == "entity_id") {
                let mut id = working.get("entity_id");
                if crate::ui::panels::editor::character_picker(&root, ui, &mut id, "2d") {
                    working.set("entity_id", id);
                }
            }
            if o.kind == "exit" && o.fields.iter().any(|(n, _)| n == "destination_map") {
                egui::CollapsingHeader::new(egui::RichText::new("Destination").strong()).id_salt("dest2d").default_open(true).show(ui, |ui| {
                    let dest = working.get("destination_map");
                    match crate::ui::panels::editor::map_name(dest) {
                        Some(name) => {
                            ui.label(egui::RichText::new(crate::ui::panels::level_kind::readable_level(&name, false)).color(theme::TEXT).strong())
                                .on_hover_text(format!("{name}  (map id {dest})"));
                        }
                        None => {
                            ui.label(theme::faint_label(format!("Map id {dest} has no level in syscmn/level_map.")));
                        }
                    }
                    ui.label(theme::faint_label("Same word as a 3D exit (+0x10: locator << 16 | map). The trigger in front of the door starts it."));
                    let mut d = dest;
                    if crate::ui::panels::editor::destination_picker(ui, &mut d, "2d") {
                        working.set("destination_map", d);
                    }
                });
            }
            if o.kind == "effect" {
                effect_inspector(ui, &root, view, &mut working);
            }
            let mut loot_note: Option<String> = None;
            if o.kind == "gimmick" && (o.drop_row.is_some() || o.glitter_row.is_some() || o.book_item.is_some()) {
                egui::CollapsingHeader::new(egui::RichText::new("Loot / Contents").strong())
                    .default_open(true)
                    .show(ui, |ui| {
                        let salt = format!("2d_{}_{}_{}", level, o.array, o.record_offset);
                        if let Some(ref mut row) = working.drop_row {
                            let res = crate::ui::panels::loot_ui::fixed_drop_editor(ui, &root, row, &salt, &level);
                            if res.record_changed {
                                *row = (*row).clamp(0, 0xFFFF);
                            }
                            if let Some(msg) = res.message {
                                loot_note = Some(msg);
                            }
                        } else if let Some(ref mut row) = working.glitter_row {
                            let res = crate::ui::panels::loot_ui::glitter_drop_editor(ui, &root, row, &salt);
                            if res.record_changed {
                                *row = (*row).clamp(0, 0xFFFF);
                            }
                            if let Some(msg) = res.message {
                                loot_note = Some(msg);
                            }
                        } else if let Some(ref mut item) = working.book_item {
                            let res = crate::ui::panels::loot_ui::book_item_editor(ui, &root, item, &salt);
                            if res.record_changed {
                                *item = (*item).clamp(0, 0xFFFF);
                            }
                            if let Some(msg) = res.message {
                                loot_note = Some(msg);
                            }
                        }
                    });
            }
            if let Some(msg) = loot_note {
                ui.label(egui::RichText::new(msg).color(theme::INFO).small());
            }
            if o.kind == "actor" && o.party_member.is_none() {
                let spot = [working.x * 8.0, working.y * 8.0, 0.0];
                let original = view.original_of(o).and_then(|r| r.npc_path.clone());
                crate::ui::panels::npc_walk::path_editor(ui, &o.record_offset, &mut working.npc_path, original.as_ref(), dqxi_formats::npc_path::Dim::D2, spot);
            }
            if working.fields.iter().any(|(n, _)| working.get(n) != o.get(n)) || working.npc_path != o.npc_path {
                let (dx, dy) = (working.x - o.x, working.y - o.y);
                let follow = view.follow.clone();
                view.snapshot();
                if let Some(objs) = view.objects_mut() {
                    if let Some(slot) = objs.get_mut(i) {
                        *slot = working;
                    }
                    for j in follow.into_iter().filter(|j| *j != i) {
                        if let Some(f) = objs.get_mut(j) {
                            f.x = (f.x + dx).max(0.0);
                            f.y = (f.y + dy).max(0.0);
                        }
                    }
                }
            }
            // All other story-phase copies of this character on this 2D map (both same-spot and elsewhere)
            let copies: Vec<(usize, i64, bool)> = view
                .doc
                .as_ref()
                .map(|d| {
                    d.objects
                        .iter()
                        .enumerate()
                        .filter(|(j, c)| {
                            *j != i && !c.deleted && c.kind == "actor" && o.kind == "actor" && c.entity_id == o.entity_id && c.party_member == o.party_member
                        })
                        .map(|(j, c)| (j, c.group, (c.x - o.x).abs() <= 1.0 && (c.y - o.y).abs() <= 1.0))
                        .collect()
                })
                .unwrap_or_default();
            if !copies.is_empty() {
                let near_only: Vec<usize> = copies.iter().filter(|(_, _, near)| *near).map(|(j, _, _)| *j).collect();
                let follow_targets: Vec<usize> = if !near_only.is_empty() { near_only.clone() } else { copies.iter().map(|(j, _, _)| *j).collect() };
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(0x2b, 0x26, 0x1a))
                    .stroke(egui::Stroke::new(1.0, theme::ACCENT_DIM))
                    .inner_margin(egui::Margin::same(6))
                    .corner_radius(4.0)
                    .show(ui, |ui| {
                        let mut groups: Vec<String> = Vec::new();
                        for (_, g, _) in &copies {
                            let s = g.to_string();
                            if !groups.contains(&s) {
                                groups.push(s);
                            }
                        }
                        ui.label(egui::RichText::new(format!(
                            "Story phase: Group {}  ({} copies of this NPC on this map)",
                            o.group,
                            copies.len() + 1
                        )).color(theme::WARN).strong());
                        ui.label(theme::faint_label(format!(
                            "Edits here only affect Group {}. In other story phases, the game uses the copies in Group {} instead.",
                            o.group,
                            groups.join(", ")
                        )));
                        ui.horizontal_wrapped(|ui| {
                            for (j, g, is_near) in &copies {
                                let lbl = if *is_near { format!("Group {g} (here)") } else { format!("Group {g}") };
                                if crate::ui::widgets::btn_small(ui, &lbl).on_hover_text("Switch to and select this story phase's copy").clicked() {
                                    if view.group.is_some() {
                                        view.group = Some(*g);
                                    }
                                    view.selected = Some(*j);
                                    view.follow.clear();
                                }
                            }
                            let mut together = follow_targets.iter().all(|j| view.follow.contains(j));
                            let cb_label = if !near_only.is_empty() { "Move same-spot copies together" } else { "Move all story copies together" };
                            if ui.checkbox(&mut together, cb_label).on_hover_text("Dragging or editing x / y moves the other story copies together").changed() {
                                view.follow = if together { follow_targets.clone() } else { Vec::new() };
                            }
                        });
                    });
            }
            ui.horizontal(|ui| {
                if crate::ui::widgets::btn(ui, "Duplicate").on_hover_text("Ctrl+D: a copy in the same array, 2 cells down-right").clicked() {
                    view.duplicate_selected();
                }
                if crate::ui::widgets::btn_danger(ui, "Delete").on_hover_text("Delete key").clicked() {
                    view.delete_selected();
                }
                let changed = view.is_changed(o);
                if ui.add_enabled(changed && o.new_from.is_none(), egui::Button::new("Revert")).clicked() {
                    view.revert(i);
                }
            });
            if let Some(src) = &o.new_from {
                ui.label(theme::faint_label(format!("New record, a copy of {src}; Save to mod appends it to the same array.")));
            }
        }
        egui::Grid::new("obj2d").num_columns(2).striped(true).show(ui, |ui| {
            let mut row = |k: &str, v: String| {
                ui.label(theme::faint_label(k));
                ui.label(theme::mono(v));
                ui.end_row();
            };
            row("position", format!("{}, {}  (x8 px = {}, {})", o.x, o.y, o.x * 8.0, o.y * 8.0));
            if o.kind == "trigger" {
                row("size", format!("{} x {} cells", o.w, o.h));
            }
            if let Some(id) = o.entity_id {
                row("entity id", format!("{id}  (row of region {} npc_list)", region + 1));
            }
            if let Some(f) = o.facing {
                row("word +0x26", format!("{f:#06x}"));
            }
            if let Some(s) = &sprite {
                row("sprite", s.clone());
            }
            if o.kind == "gimmick" {
                row("kind", o.label.clone());
                if let Some(s) = &o.sprite {
                    row("sprite", s.clone());
                }
                let text = gimmick_text(o);
                if !text.is_empty() {
                    row("holds", text);
                }
            }
            row("group", o.group.to_string());
            row("record", format!("{} [{}] at {}", o.array, o.index, o.record_offset));
        });
        if let Some(s) = &sprite
            && let Some(tex) = view.sprite(&ctx, &root, s) {
                let [w, h] = tex.size();
                let scale = (300.0 / w as f32).min(3.0);
                ui.add(egui::Image::new((tex.id(), egui::vec2(w as f32, h as f32) * scale)));
                ui.label(theme::faint_label("Whole sprite sheet (all frames). Also in Assets \u{203a} Textures, pack 2d_sprites."));
            }
        if o.kind == "gimmick" {
            if o.drop_row.is_some() {
                ui.label(theme::faint_label("Editing this row in Loot / Contents updates fieldcmn/fixed_drop_param for both 2D and 3D; Save to mod stages fieldcmn.pack."));
            }
            if o.glitter_row.is_some() {
                ui.label(theme::faint_label("Editing this sparkly spot updates fieldcmn/glitter_drop_param for both 2D and 3D; Save to mod stages fieldcmn.pack."));
            }
            if o.label == "Bookshelf" || o.label == "Book" {
                ui.label(theme::faint_label("Recipe books / items on a bookshelf are stored directly in the level record. Reading text comes from the region's book_ie text bank."));
            }
        }
        if o.kind == "actor" {
            actor = o.entity_id;
        }
    });
    if !exits.is_empty() {
        egui::CollapsingHeader::new(egui::RichText::new(format!("2D exits ({})", exits.len()))).default_open(false).show(ui, |ui| {
            ui.label(theme::faint_label("Exit records of level2d (no position of their own; the trigger in front of the door starts them)."));
            for e in &exits {
                let dest = e.destination_map.unwrap_or(-1);
                let name = crate::ui::panels::editor::map_name(dest).unwrap_or_default();
                ui.label(theme::mono(format!("group {} \u{b7} map {dest} {name} \u{b7} locator {}", e.group, e.locator.unwrap_or(0))));
            }
        });
    }
    let _ = level;
    if let Some(i) = picked_index.filter(|_| picked.as_ref().is_some_and(|o| o.kind == "gimmick" && o.sign_word.is_some())) {
        let sign_obj = picked.clone().unwrap_or_default();
        let word = sign_obj.sign_word.unwrap_or(0xFF04);
        let mut sign_id = (word >> 8) & 0xFF;
        if crate::ui::panels::editor::sign_text_section(app, ui, &level, &sign_obj.record_offset, region, &mut sign_id, true) {
            let new_word = (word & 0xFF) | ((sign_id & 0xFF) << 8);
            app.panels.editor.view2d.snapshot();
            if let Some(o) = app.panels.editor.view2d.objects_mut().and_then(|v| v.get_mut(i)) {
                o.sign_word = Some(new_word);
            }
        }
    }
    if let Some(i) = picked_index.filter(|_| picked.as_ref().is_some_and(|o| o.kind == "monster_zone")) {
        let zone = picked.clone().unwrap_or_default();
        let original = app.panels.editor.view2d.original_of(&zone).map(|r| r.props.clone()).unwrap_or_else(|| zone.props.clone());
        let mut props = zone.props.clone();
        if crate::ui::panels::encounters_ui::section(app, ui, "monster_zone", &mut props, &original) {
            let view = &mut app.panels.editor.view2d;
            view.snapshot();
            if let Some(o) = view.objects_mut().and_then(|objs| objs.get_mut(i)) {
                o.props = props;
            }
        }
    }
    actor
}

/// Left-hand Scene tree when 2D mode is active: lists the 2D level's own objects
/// (actors, interactables/gimmicks, triggers, exits, points) and selects/focuses on click.
pub fn scene_tree(
    view: &mut View2D,
    ui: &mut egui::Ui,
    filter: &mut String,
    collapsed: &mut std::collections::HashSet<String>,
) {
    let Some(doc) = view.doc.as_ref() else {
        ui.label(theme::faint_label("No 2D objects loaded for this level."));
        return;
    };
    if let Some(g) = view.group {
        let mut all_groups: Vec<i64> = doc.objects.iter().map(|o| o.group).collect();
        all_groups.sort();
        all_groups.dedup();
        let pos = all_groups.iter().position(|id| *id == g).map(|i| i + 1).unwrap_or(1);
        let total = all_groups.len().max(1);
        let mut clear_group = false;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("Story phase: Group {g} ({pos}/{total})")).color(theme::WARN).small())
                .on_hover_text(format!("In-game, only one story group is active at a time. Edits to NPCs here only affect Group {g} unless you also edit their copies in other groups."));
            if ui.link("Show all").clicked() {
                clear_group = true;
            }
        });
        if clear_group {
            view.group = None;
        }
    }
    let Some(doc) = view.doc.as_ref() else { return };

    let needle = filter.trim().to_lowercase();
    enum Row2D {
        Group(&'static str, &'static str, usize),
        Obj(usize),
    }

    let obj_row_label = |i: usize, o: &Obj2D| -> String {
        let base = match o.kind.as_str() {
            "gimmick" => {
                let contents = gimmick_text(o);
                if contents.is_empty() {
                    format!("{} {:02}", o.label, i)
                } else {
                    format!("{} {:02}  \u{b7}  {contents}", o.label, i)
                }
            }
            "actor" if o.party_member.is_some() => format!("{} {:02}  [party, work {}]", o.label, i, o.work),
            "monster_zone" => {
                let what = crate::ui::panels::encounters_ui::node_summary(&o.props).unwrap_or_default();
                format!("Monster zone {:02}  \u{b7}  {what}", i)
            }
            "actor" => {
                // the same readable name as the 3D scene tree; ids and story group live in the inspector
                let named = o.entity_id.and_then(|n| crate::ui::panels::editor::open_level_actor_name(n as u32));
                named.unwrap_or_else(|| {
                    match o.entity_id.and_then(|n| crate::ui::panels::editor::open_level_actor_kind(n as u32)) {
                        Some(kind) => format!("{kind} {i:02}"),
                        None => format!("Unnamed actor {i:02}"),
                    }
                })
            }
            "trigger" => format!("Trigger {:02}  ({}x{})", i, o.w as i32, o.h as i32),
            "exit" => {
                let dest = o.destination_map.unwrap_or(-1);
                let name = crate::ui::panels::editor::map_name(dest).unwrap_or_default();
                format!("Exit {:02}  >  {name}", i)
            }
            "point" => format!("Point {:02}  ({}, {})", i, o.x as i32, o.y as i32),
            other => format!("{other} {:02}", i),
        };
        if o.deleted {
            format!("{base}  (deleted)")
        } else if o.new_from.is_some() {
            format!("{base}  (new)")
        } else {
            base
        }
    };

    let mut rows: Vec<Row2D> = Vec::new();
    for (kind, title, key) in [
        ("gimmick", "Interactables (2D)", "2d_gimmick"),
        ("actor", "Actors (2D)", "2d_actor"),
        ("monster_zone", "Monster zones (2D)", "2d_monster_zone"),
        ("trigger", "Triggers (2D)", "2d_trigger"),
        ("exit", "Exits (2D)", "2d_exit"),
        ("point", "Points (2D)", "2d_point"),
    ] {
        let members: Vec<usize> = doc
            .objects
            .iter()
            .enumerate()
            .filter(|(i, o)| {
                o.kind == kind
                    && view.group.map_or(true, |g| o.group == g)
                    && !view.hidden_layout(o)
                    && (needle.is_empty() || obj_row_label(*i, o).to_lowercase().contains(&needle))
            })
            .map(|(i, _)| i)
            .collect();
        if members.is_empty() {
            continue;
        }
        rows.push(Row2D::Group(title, key, members.len()));
        if !collapsed.contains(key) || !needle.is_empty() {
            rows.extend(members.into_iter().map(Row2D::Obj));
        }
    }

    let visible_objects: Vec<usize> = rows
        .iter()
        .filter_map(|r| match r {
            Row2D::Obj(i) => Some(*i),
            Row2D::Group(..) => None,
        })
        .collect();
    let selected = view.selected;
    let mut pick: Option<usize> = None;
    let mut focus: Option<usize> = None;
    let mut ctx_dup: Option<usize> = None;
    let mut ctx_del: Option<usize> = None;
    let mut clear_sel = false;
    let mut toggle: Option<&'static str> = None;
    let mut scroll_row: Option<usize> = None;
    if let Some((i, _)) = crate::ui::list_nav(ui.ctx(), &visible_objects, selected.as_ref()) {
        pick = Some(i);
        scroll_row = rows.iter().position(|r| matches!(r, Row2D::Obj(o) if *o == i));
    }

    crate::ui::show_rows_scrolled(
        ui,
        "editor_scene_tree_2d",
        19.0,
        2.0,
        rows.len(),
        scroll_row,
        |ui, range| {
            for at in range {
                let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 19.0), egui::Sense::click());
                let painter = ui.painter_at(rect);
                let mid = rect.center().y;
                match &rows[at] {
                    Row2D::Group(title, key, count) => {
                        let open = !collapsed.contains(*key) || !needle.is_empty();
                        let x = rect.left() + 8.0;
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
                            count.to_string(),
                            egui::FontId::proportional(10.5),
                            theme::TEXT_FAINT,
                        );
                        if response.clicked() {
                            toggle = Some(*key);
                        }
                    }
                    Row2D::Obj(i) => {
                        let o = &doc.objects[*i];
                        let is_sel = selected == Some(*i);
                        if is_sel {
                            painter.rect_filled(rect, 3.0, theme::ACCENT.linear_multiply(0.25));
                        } else if response.hovered() {
                            painter.rect_filled(rect, 3.0, theme::BG_RAISED);
                        }
                        let dot_color = match o.kind.as_str() {
                            "gimmick" if o.glitter_row.is_some() => egui::Color32::from_rgb(255, 232, 70),
                            "gimmick" => egui::Color32::from_rgb(230, 170, 80),
                            "actor" => egui::Color32::from_rgb(90, 190, 255),
                            "trigger" => egui::Color32::from_rgb(160, 120, 255),
                            "monster_zone" => egui::Color32::from_rgb(255, 90, 80),
                            "exit" => egui::Color32::from_rgb(100, 220, 140),
                            _ => theme::TEXT_FAINT,
                        };
                        painter.circle_filled(egui::pos2(rect.left() + 18.0, mid), 3.0, dot_color);
                        let text_color = if o.deleted {
                            theme::TEXT_FAINT
                        } else if is_sel {
                            theme::TEXT
                        } else {
                            theme::TEXT_DIM
                        };
                        let label = obj_row_label(*i, o);
                        painter.text(
                            egui::pos2(rect.left() + 26.0, mid),
                            egui::Align2::LEFT_CENTER,
                            label,
                            egui::FontId::proportional(11.5),
                            text_color,
                        );
                        if response.clicked() {
                            pick = Some(*i);
                        }
                        if response.double_clicked() {
                            pick = Some(*i);
                            if o.has_position {
                                focus = Some(*i);
                            }
                        }
                        response.context_menu(|ui| {
                            if o.has_position && crate::ui::widgets::btn(ui, "Focus   F").clicked() {
                                pick = Some(*i);
                                focus = Some(*i);
                                ui.close();
                            }
                            if crate::ui::widgets::btn(ui, "Duplicate   Ctrl+D").clicked() {
                                ctx_dup = Some(*i);
                                ui.close();
                            }
                            if crate::ui::widgets::btn_danger(ui, "Delete   Del").clicked() {
                                ctx_del = Some(*i);
                                ui.close();
                            }
                            if selected.is_some() && crate::ui::widgets::btn(ui, "Deselect   Esc").clicked() {
                                clear_sel = true;
                                ui.close();
                            }
                        });
                    }
                }
            }
        },
    );

    if let Some(key) = toggle
        && !collapsed.remove(key) {
            collapsed.insert(key.to_string());
        }
    if clear_sel {
        view.selected = None;
        view.follow.clear();
    }
    if let Some(i) = pick {
        view.selected = Some(i);
        view.follow.clear();
        view.tool = Tool2D::Objects;
        // Make sure the picked object's category is visible
        if let Some(doc) = view.doc.as_ref()
            && let Some(o) = doc.objects.get(i) {
                match o.kind.as_str() {
                    "gimmick" => view.show_gimmicks = true,
                    "actor" => view.show_actors = true,
                    "trigger" => view.show_triggers = true,
                    "monster_zone" => view.show_monsters = true,
                    "point" => view.show_points = true,
                    "effect" => view.show_effects = true,
                    _ => {}
                }
            }
    }
    if let Some(i) = focus {
        view.pending_focus = Some(i);
    }
    if let Some(i) = ctx_dup {
        view.selected = Some(i);
        view.duplicate_selected();
    }
    if let Some(i) = ctx_del {
        view.selected = Some(i);
        view.delete_selected();
    }
}

/// Levels that exist only in 2D mode (game_assets/maps/only2d.json, `dqxi map2d only2d`): no 3D room.
pub fn is_only_2d(root: &Path, level: &str) -> bool {
    static CACHE: crate::data::reload_cell::ReloadCell<std::collections::HashSet<String>> = crate::data::reload_cell::ReloadCell::new();
    CACHE
        .get_or_init(|| {
            std::fs::read_to_string(root.join("game_assets/maps/only2d.json"))
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .and_then(|v| v["levels"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()))
                .unwrap_or_default()
        })
        .contains(level)
}

/// Inspector part of a +0x178 effect: kind and sheet (from the effect types the game uses), time of day, draw level.
fn effect_inspector(ui: &mut egui::Ui, root: &Path, view: &mut View2D, working: &mut Obj2D) {
    egui::CollapsingHeader::new(egui::RichText::new("Light & effect").strong()).default_open(true).show(ui, |ui| {
        let sheet = working.sprite.clone().unwrap_or_default();
        // every sheet of an effect kind the game uses (g0850a, g0850b ...), named like the Add menu
        let mut kinds: Vec<(String, String)> = Vec::new();
        for d in effect_donors(root) {
            let st = d.object["sprite_type"].as_str().unwrap_or("").to_string();
            if !kinds.iter().any(|(s, _)| *s == st) {
                kinds.push((st, d.title.split(" (").next().unwrap_or("").to_string()));
            }
        }
        let stem = anim2d::stem(&sheet).to_string();
        let mut pick: Option<String> = None;
        egui::Grid::new("effect2d").num_columns(2).show(ui, |ui| {
            ui.label(theme::faint_label("kind"));
            let current = kinds.iter().find(|(s, _)| *s == stem).map(|(_, n)| format!("{n}  ({stem})")).unwrap_or(stem.clone());
            egui::ComboBox::from_id_salt("effect2d_kind").selected_text(current).height(360.0).show_ui(ui, |ui| {
                for (st, name) in &kinds {
                    if ui.selectable_label(*st == stem, format!("{name}  ({st})")).clicked() {
                        pick = Some(format!("{st}a"));
                    }
                }
            });
            ui.end_row();
            ui.label(theme::faint_label("sheet"));
            let dir = root.join("game_assets/textures/2d_sprites");
            egui::ComboBox::from_id_salt("effect2d_sheet").selected_text(sheet.clone()).show_ui(ui, |ui| {
                for v in 'a'..='z' {
                    let name = format!("{stem}{v}");
                    if !dir.join(format!("{name}.png")).is_file() {
                        break;
                    }
                    if ui.selectable_label(name == sheet, &name).clicked() {
                        pick = Some(name);
                    }
                }
            });
            ui.end_row();
            ui.label(theme::faint_label("shown"));
            let mut mask = (working.time.unwrap_or(0) >> 8) & 3;
            let before = mask;
            ui.horizontal(|ui| {
                ui.selectable_value(&mut mask, 1, "Day");
                ui.selectable_value(&mut mask, 2, "Night");
                ui.selectable_value(&mut mask, 3, "Always");
            });
            if mask != before {
                working.time = Some((working.time.unwrap_or(0) & 0xFF) | (mask << 8));
            }
            ui.end_row();
            ui.label(theme::faint_label("level"));
            let mut level = working.level.unwrap_or(0);
            if ui.add(egui::DragValue::new(&mut level).range(0..=30)).on_hover_text("Draw level (+0x0A); 1 or 2 in the church. Meaning not proven").changed() {
                working.level = Some(level);
            }
            ui.end_row();
        });
        if let Some(name) = pick {
            let st = anim2d::stem(&name).to_string();
            if let Some(id) = view.sprite_names.iter().position(|n| *n == st) {
                working.sprite_id = Some(id as i64);
                working.variant = name.chars().last().map(|c| c as i64 - 'a' as i64);
                if let Some(k) = kinds.iter().find(|(s, _)| *s == st) {
                    working.label = format!("{} (x)", k.1);
                }
                working.sprite = Some(name);
            }
        }
        working.label = effect_label(working);
        let cur = working.sprite.clone().unwrap_or_default();
        let anim = view.sprite_anims.get(&cur).or_else(|| view.sprite_anims.get(anim2d::stem(&cur)));
        if let Some(a) = anim.and_then(|a| a.first()) {
            let adds = a.layers.iter().filter(|l| l.add).count();
            ui.label(theme::faint_label(format!(
                "{} layer(s), {} additive (light), loop {} frames ({:.2} s). The game picks the animation from the sheet's .bspa.",
                a.layers.len(),
                adds,
                a.len,
                a.len as f64 / anim2d::FPS
            )));
        }
        ui.separator();
        ui.label(egui::RichText::new("Your own picture").strong());
        ui.label(theme::faint_label(
            "Makes a new sheet of this kind from a PNG: same size, frame layout and animation as the current sheet \
             (draw over Assets \u{203a} Textures \u{203a} 2d_sprites \u{203a} the sheet). Saved with the mod as a new 2d/model pack.",
        ));
        crate::ui::file_pick::path_field(ui, "effect2d_png", &mut view.fx_png, "your picture (.png)", "Choose the effect picture", crate::ui::file_pick::Pick::File(crate::ui::file_pick::PNG), 240.0);
        ui.horizontal(|ui| {
            ui.label(theme::faint_label("speed"));
            ui.add(egui::DragValue::new(&mut view.fx_speed).range(0.25..=4.0).speed(0.05).suffix("\u{d7}")).on_hover_text("Plays the animation faster (> 1) or slower (< 1)");
            ui.label(theme::faint_label("brightness"));
            ui.add(egui::DragValue::new(&mut view.fx_alpha).range(0.1..=1.0).speed(0.02)).on_hover_text("Scales every fade value of the animation");
        });
        let ready = !view.fx_png.trim().is_empty() && !stem.is_empty();
        if ui.add_enabled(ready, egui::Button::new("Make sheet from picture")).clicked() {
            let base = if root.join("game_data/romfs/2d/model").join(format!("{cur}.pack")).is_file() { cur.clone() } else { format!("{stem}a") };
            let (speed, alpha) = (format!("{}", view.fx_speed), format!("{}", view.fx_alpha));
            let png = view.fx_png.trim().to_string();
            let out = dqxi_formats::tools::run_args(root, "effect2d", &["new", "--stem", &stem, "--png", &png, "--from", &base, "--speed", &speed, "--alpha", &alpha]);
            let answer = serde_json::from_str::<serde_json::Value>(out.stdout.trim()).ok().filter(|_| out.code == 0);
            match answer.as_ref().and_then(|v| Some((v["sheet"].as_str()?.to_string(), v["variant"].as_i64()?))) {
                Some((sheet, variant)) => {
                    view.sprite_anims = anim2d::load_sprite_anims(root);
                    view.sprites.remove(&sheet);
                    working.sprite = Some(sheet.clone());
                    working.variant = Some(variant);
                    if let Some(id) = view.sprite_names.iter().position(|n| *n == stem) {
                        working.sprite_id = Some(id as i64);
                    }
                    view.fx_note = Some((false, format!("New sheet {sheet}: this effect uses it now. Save to mod writes 2d/model/{sheet}.pack.")));
                }
                None => view.fx_note = Some((true, out.stderr.lines().last().unwrap_or("effect2d failed").trim().to_string())),
            }
        }
        if let Some((err, text)) = &view.fx_note {
            ui.label(egui::RichText::new(text).color(if *err { theme::WARN } else { theme::INFO }).small());
        }
    });
}

/// Tiles tool, Inspector: give the brush tile an animation of the map (the braziers' flicker, water) or a new one made
/// of sheet tiles; the brush then paints that animated chip.
fn animated_tile_section(ui: &mut egui::Ui, view: &mut View2D) {
    egui::CollapsingHeader::new(egui::RichText::new("Animated tile").strong()).default_open(true).show(ui, |ui| {
        let base = view.stamp_base;
        let chip = view.stamp.1.first().copied().unwrap_or(EMPTY);
        let Some(map) = view.tiles.as_mut() else { return };
        if base || chip == EMPTY || (chip as usize) >= map.chips.len() {
            ui.label(theme::faint_label("Pick an overlay (8 px) tile as the brush: animations play overlay tiles (frames from the see-through sheet)."));
            return;
        }
        let e = map.chips[chip as usize];
        let cur = e[3];
        ui.label(theme::faint_label(format!(
            "Brush: sheet tile {}, {}  \u{b7}  {}",
            e[0],
            e[1],
            if cur == 0 { "not animated".to_string() } else { format!("animation {cur}") }
        )));
        if map.anims.is_empty() {
            ui.label(theme::faint_label("This map's file has no animation table, so it cannot hold animated tiles (85 of 485 maps)."));
            return;
        }
        let mut pick: Option<u8> = None;
        let size = 20.0;
        let t = anim2d::now_frames(ui.ctx());
        for (k, a) in map.anims.iter().enumerate() {
            let id = (k + 1) as u8;
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
                if let Some((c, r)) = a.tile_at(t) {
                    crate::ui::panels::editor2d_map::paint_tile(ui.painter(), map, c, r, (e[4] & 0x0E) >> 1, false, rect, egui::Color32::WHITE);
                }
                let new = k >= map.retail_anims;
                let text = format!("{}{} frames, {:.2} s{}", if cur == id { "\u{2713} " } else { "" }, a.frames.len(), a.frames.iter().map(|f| f.2).sum::<u32>() as f64 / anim2d::FPS, if new { "  (new)" } else { "" });
                if ui.selectable_label(cur == id, text).on_hover_text(format!("Animation {id}: paint the brush tile with it")).clicked() {
                    pick = Some(id);
                }
            });
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        if cur != 0 && crate::ui::widgets::btn(ui, "No animation").clicked() {
            pick = Some(0);
        }
        ui.separator();
        ui.label(theme::faint_label("New animation: the brush tile and the next tiles to its right in the sheet, one after another (draw them with Add tiles first)."));
        ui.horizontal(|ui| {
            let id = egui::Id::unique("anim2d_new");
            let (mut count, mut dur) = ui.data(|d| d.get_temp::<(usize, u32)>(id)).unwrap_or((4, 9));
            ui.label(theme::faint_label("frames"));
            ui.add(egui::DragValue::new(&mut count).range(2..=16));
            ui.label(theme::faint_label("each"));
            ui.add(egui::DragValue::new(&mut dur).range(1..=255).suffix(" / 60 s"));
            ui.data_mut(|d| d.insert_temp(id, (count, dur)));
            if crate::ui::widgets::btn(ui, "Make").clicked() {
                pick = map.add_anim(e[0], e[1], count, dur);
            }
        });
        if let Some(id) = pick
            && let Some(new_chip) = map.chip_with_anim(chip, id) {
                view.stamp = (1, vec![new_chip]);
            }
    });
}
