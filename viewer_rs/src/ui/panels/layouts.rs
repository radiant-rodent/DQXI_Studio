//! Asset browser, live canvas editor, animation player, inspector, and usage
//! reference panel for BFLYT UI layouts and BFLAN animations.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use serde_json::Value;

use crate::app::{Data, ViewerApp};
use crate::data::game_font::GameFont;
use crate::data::layout_anim::{self, AnimClip};
use crate::data::layout_edit;
use crate::data::layout_scene::{self, PaneNode, Scene};
use crate::data::layouts::{Layout, GROUP_ORDER};
use crate::theme;
use crate::ui::asset_jobs::{load_preview, AssetTools};
use crate::ui::icons::{self, Icon};
use crate::ui::panels::layout_canvas::{
    self, CanvasBg, CanvasViewCfg, DragState, LayoutTexBank, LayoutTool,
};

const LIST_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::left("layouts_left_dock", "Layouts", crate::ui::icons::Icon::Tree);
const SIDE_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::right("layouts_right_dock", "Inspector", crate::ui::icons::Icon::Inspector);

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum LeftTab {
    #[default]
    Browser,
    Hierarchy,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum RightTab {
    #[default]
    Inspector,
    Info,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum CenterTab {
    #[default]
    Canvas,
    Table,
    RawJson,
    Replace,
}

#[derive(Clone, PartialEq, Eq, Default)]
struct FilterKey {
    query: String,
    group: Option<String>,
    category: Option<String>,
    kind: Option<String>,
    mode: Option<String>,
    screens_only: bool,
    total_items: usize,
}

pub struct LayoutsPanel {
    // Public fields used by app/shell/cross-panel links
    pub query: String,
    pub pack: Option<String>,
    pub selected: Option<usize>,

    // Filters & category navigation
    group_filter: Option<String>,
    cat_filter: Option<String>,
    kind_filter: Option<String>,
    mode_filter: Option<String>,
    screens_only: bool,
    pending_request: Option<String>,
    scroll_browser_to_selected: bool,
    filter_cache_key: FilterKey,
    filtered_indices: Vec<usize>,

    // Loaded layout & undo/redo state
    loaded_idx: Option<usize>,
    target_layout_idx: Option<usize>,
    loaded_rel: Option<String>,
    doc: Option<Value>,
    orig_doc: Option<Value>,
    anim_doc: Option<Value>,
    undo_stack: Vec<Value>,
    redo_stack: Vec<Value>,
    scene: Scene,
    scene_dirty: bool,
    part_cache: std::collections::HashMap<String, Option<(Value, String)>>,
    pending_mod_save: Option<String>,
    raw_json_cache: String,
    raw_json_dirty: bool,

    // Pane hierarchy & inline editor state
    selected_pane: Option<usize>,
    collapsed_panes: HashSet<usize>,
    pane_filter: String,
    pane_name_draft: String,
    pane_name_for: Option<usize>,
    pane_name_err: Option<String>,
    prop_dragging: bool,
    drag: Option<DragState>,

    // Tooling & viewport state
    tool: LayoutTool,
    snap: bool,
    snap_step: f32,
    show_textures: bool,
    show_labels: bool,
    show_hidden: bool,
    show_screen_frame: bool,
    show_grid: bool,
    show_gizmos: bool,
    fit_text: bool,
    clip: bool,
    dim_outside: bool,
    bg: CanvasBg,
    zoom: f32,
    offset: Vec2,
    fit: bool,
    fit_content_pending: bool,

    // Dock & tab layout
    left_tab: LeftTab,
    right_tab: RightTab,
    center_tab: CenterTab,

    // Caches & animation playback
    fonts: std::collections::HashMap<String, Option<Arc<GameFont>>>,
    tex_bank: LayoutTexBank,
    active_anim_rel: Option<String>,
    active_clip: Option<AnimClip>,
    anim_frame: f32,
    anim_playing: bool,
    anim_loop: bool,

    // Export / stage workflow
    tools: AssetTools,
    replace_preview: Option<egui::TextureHandle>,
    preview_seq: u64,
}

impl Default for LayoutsPanel {
    fn default() -> Self {
        Self {
            query: String::new(),
            pack: None,
            selected: None,
            group_filter: None,
            cat_filter: None,
            kind_filter: None,
            mode_filter: None,
            screens_only: false,
            pending_request: None,
            scroll_browser_to_selected: false,
            filter_cache_key: FilterKey::default(),
            filtered_indices: Vec::new(),
            loaded_idx: None,
            target_layout_idx: None,
            loaded_rel: None,
            doc: None,
            orig_doc: None,
            anim_doc: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            scene: Scene::default(),
            scene_dirty: false,
            part_cache: std::collections::HashMap::new(),
            pending_mod_save: None,
            raw_json_cache: String::new(),
            raw_json_dirty: false,
            selected_pane: None,
            collapsed_panes: HashSet::new(),
            pane_filter: String::new(),
            pane_name_draft: String::new(),
            pane_name_for: None,
            pane_name_err: None,
            prop_dragging: false,
            drag: None,
            tool: LayoutTool::Move,
            snap: false,
            snap_step: 4.0,
            show_textures: true,
            show_labels: false,
            show_hidden: false,
            show_screen_frame: true,
            show_grid: false,
            show_gizmos: true,
            fit_text: true,
            clip: true,
            dim_outside: false,
            bg: CanvasBg::Black,
            zoom: 1.0,
            offset: Vec2::ZERO,
            fit: true,
            fit_content_pending: false,
            left_tab: LeftTab::Browser,
            right_tab: RightTab::Info,
            center_tab: CenterTab::Canvas,
            fonts: std::collections::HashMap::new(),
            tex_bank: LayoutTexBank::default(),
            active_anim_rel: None,
            active_clip: None,
            anim_frame: 0.0,
            anim_playing: false,
            anim_loop: true,
            tools: AssetTools::default(),
            replace_preview: None,
            preview_seq: 0,
        }
    }
}

impl LayoutsPanel {
    pub fn edited_panes(&self) -> usize {
        match (&self.doc, &self.orig_doc) {
            (Some(cur), Some(orig)) if self.is_target_editable() => {
                layout_edit::total_change_count(cur, orig)
            }
            _ => 0,
        }
    }

    pub fn name_of_selected_layout(&self, app_data: Option<&Data>) -> String {
        let Some(data) = app_data else {
            return String::new();
        };
        let Some(idx) = self.selected.or(self.loaded_idx) else {
            return String::new();
        };
        data.layouts
            .items
            .get(idx)
            .map(|l| l.display_name.clone())
            .unwrap_or_default()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty() && self.is_target_editable()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty() && self.is_target_editable()
    }

    pub fn undo_action(&mut self) {
        if !self.is_target_editable() {
            return;
        }
        let Some(prev) = self.undo_stack.pop() else { return };
        if let Some(cur) = self.doc.replace(prev) {
            self.redo_stack.push(cur);
        }
        self.mark_doc_dirty();
    }

    pub fn redo_action(&mut self) {
        if !self.is_target_editable() {
            return;
        }
        let Some(next) = self.redo_stack.pop() else { return };
        if let Some(cur) = self.doc.replace(next) {
            self.undo_stack.push(cur);
        }
        self.mark_doc_dirty();
    }

    pub fn request(&mut self, query: &str) {
        self.pending_request = Some(query.to_string());
    }

    pub fn reset(&mut self) {
        self.query.clear();
        self.pack = None;
        self.selected = None;
        self.group_filter = None;
        self.cat_filter = None;
        self.kind_filter = None;
        self.mode_filter = None;
        self.screens_only = false;
        self.pending_request = None;
        self.filter_cache_key = FilterKey::default();
        self.filtered_indices.clear();
        self.loaded_idx = None;
        self.target_layout_idx = None;
        self.loaded_rel = None;
        self.doc = None;
        self.orig_doc = None;
        self.anim_doc = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.scene = Scene::default();
        self.scene_dirty = false;
        self.part_cache.clear();
        self.selected_pane = None;
        self.collapsed_panes.clear();
        self.active_anim_rel = None;
        self.active_clip = None;
        self.anim_playing = false;
        self.anim_frame = 0.0;
        self.raw_json_cache.clear();
        self.raw_json_dirty = false;
        self.replace_preview = None;
    }

    /// Why the last save did not work.
    pub fn save_error(&self) -> String {
        self.tools.job.error.clone().unwrap_or_else(|| "not written to the mod".into())
    }

    pub fn saving(&self) -> bool {
        self.tools.job.running
    }

    pub fn save_layout(app: &mut ViewerApp) {
        let Some(idx) = app.panels.layouts.target_layout_idx.or(app.panels.layouts.selected) else {
            return;
        };
        let Some(data) = app.data.as_deref() else { return };
        let Some(l) = data.layouts.items.get(idx) else { return };
        let rel = l.rel.clone();
        let display = l.display_name.clone();
        let kind = l.kind.clone();
        let Some(doc) = app.panels.layouts.doc.as_ref().or(app.panels.layouts.anim_doc.as_ref()) else {
            return;
        };

        let proj_path = project_file_path(&app.dirs.root, &rel);
        if let Some(parent) = proj_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match serde_json::to_string_pretty(doc) {
            Ok(pretty) => {
                if let Err(err) = std::fs::write(&proj_path, pretty) {
                    app.status = format!("Could not write project file: {err}");
                    app.panels.layouts.tools.job.error = Some(app.status.clone());
                    return;
                }
            }
            Err(err) => {
                app.status = format!("Could not serialize {kind}: {err}");
                app.panels.layouts.tools.job.error = Some(app.status.clone());
                return;
            }
        }

        app.panels.layouts.tools.import_path = proj_path.to_string_lossy().into_owned();
        app.panels.layouts.pending_mod_save = Some(rel.clone());
        app.panels.layouts.tools.start_replace(&app.dirs.root, "layout", &rel, Vec::new(), true);
        app.status = format!("Saving & staging {display}…");
    }

    /// The open layout when it has unsaved edits, for the recovery file.
    pub(crate) fn rescue(&self) -> Option<(String, Value)> {
        (self.edited_panes() > 0).then_some(())?;
        Some((self.loaded_rel.clone()?, self.doc.clone()?))
    }

    fn is_target_editable(&self) -> bool {
        self.target_layout_idx.is_some() && self.doc.is_some()
    }

    fn mark_doc_dirty(&mut self) {
        self.scene_dirty = true;
        self.raw_json_dirty = true;
        self.pane_name_for = None;
    }

    fn snapshot_undo(&mut self) {
        if let Some(cur) = self.doc.as_ref() {
            if self.undo_stack.len() >= 80 {
                self.undo_stack.remove(0);
            }
            self.undo_stack.push(cur.clone());
            self.redo_stack.clear();
        }
    }

    fn apply_edit<F>(&mut self, snapshot: bool, f: F)
    where
        F: FnOnce(&mut Value) -> bool,
    {
        if !self.is_target_editable() {
            return;
        }
        let Some(cur) = self.doc.as_ref().cloned() else { return };
        let mut next = cur.clone();
        if f(&mut next) {
            if snapshot {
                if self.undo_stack.len() >= 80 {
                    self.undo_stack.remove(0);
                }
                self.undo_stack.push(cur);
                self.redo_stack.clear();
            }
            self.doc = Some(next);
            self.mark_doc_dirty();
        }
    }

    fn filtered<'a>(&'a mut self, data: &Data) -> &'a [usize] {
        let key = FilterKey {
            query: self.query.clone(),
            group: self.group_filter.clone(),
            category: self.cat_filter.clone(),
            kind: self.kind_filter.clone(),
            mode: self.mode_filter.clone(),
            screens_only: self.screens_only,
            total_items: data.layouts.items.len(),
        };
        if self.filter_cache_key != key {
            self.filtered_indices = data.layouts.search_filtered(
                &key.query,
                key.group.as_deref(),
                key.category.as_deref(),
                key.kind.as_deref(),
                key.mode.as_deref(),
                key.screens_only,
            );
            self.filter_cache_key = key;
        }
        &self.filtered_indices
    }
}

pub fn save_active(app: &mut ViewerApp) {
    LayoutsPanel::save_layout(app);
}

fn project_file_path(root: &std::path::Path, rel: &str) -> PathBuf {
    let sanitized = rel.replace(['/', '\\'], "__");
    root.join("editor_projects").join("layouts").join(sanitized)
}

fn group_color(group: &str) -> Color32 {
    match group {
        "Battle" => Color32::from_rgb(224, 108, 117),
        "Menus & HUD" => theme::ACCENT,
        "Records & Story" => theme::INFO,
        "Title & Cinematics" => Color32::from_rgb(198, 120, 221),
        "Minigames" => Color32::from_rgb(108, 196, 130),
        "Tickington" => Color32::from_rgb(86, 182, 194),
        "Maps" => Color32::from_rgb(209, 154, 102),
        _ => theme::TEXT_DIM,
    }
}

fn badge_style(screen: &str, kind: &str) -> (&'static str, Color32) {
    if kind == "anim" {
        ("ANM", Color32::from_rgb(186, 134, 230))
    } else {
        match screen {
            "top" => ("TOP", theme::INFO),
            "bottom" => ("BTM", theme::ACCENT),
            _ => ("PRT", Color32::from_rgb(108, 196, 130)),
        }
    }
}

fn pane_kind_color(kind: &str) -> Color32 {
    match kind {
        "pic1" => theme::INFO,
        "txt1" => Color32::from_rgb(112, 204, 136),
        "wnd1" => theme::ACCENT,
        "prt1" => Color32::from_rgb(198, 120, 221),
        "bnd1" => theme::TEXT_FAINT,
        _ => theme::TEXT_DIM,
    }
}

fn pane_kind_tag(kind: &str) -> &'static str {
    match kind {
        "pic1" => "pic",
        "txt1" => "txt",
        "wnd1" => "wnd",
        "prt1" => "prt",
        "bnd1" => "bnd",
        _ => "pan",
    }
}

fn pill_badge(ui: &mut egui::Ui, label: &str, color: Color32) {
    let text = egui::RichText::new(label).size(10.0).color(color).strong();
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 26))
        .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 85)))
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(4, 1))
        .show(ui, |ui| {
            ui.label(text);
        });
}

fn kv_grid(ui: &mut egui::Ui, id: &str, rows: &[(&str, String)]) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            for (k, v) in rows {
                ui.label(theme::faint_label(*k));
                ui.add(egui::Label::new(egui::RichText::new(v).size(12.0).color(theme::TEXT)).wrap());
                ui.end_row();
            }
        });
}

fn read_json_file(path: &std::path::Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn load_layout_with_project(root: &std::path::Path, layout: &Layout) -> (Option<Value>, Option<Value>) {
    let orig = read_json_file(&layout.path);
    let proj_path = project_file_path(root, &layout.rel);
    let active = if proj_path.exists() {
        read_json_file(&proj_path).or_else(|| orig.clone())
    } else {
        orig.clone()
    };
    (active, orig)
}

fn select_index(data: &Data, root: &std::path::Path, p: &mut LayoutsPanel, idx: usize) {
    let Some(item) = data.layouts.items.get(idx).cloned() else { return };

    p.selected = Some(idx);
    p.loaded_idx = Some(idx);
    p.loaded_rel = Some(item.rel.clone());
    p.undo_stack.clear();
    p.redo_stack.clear();
    p.selected_pane = None;
    p.collapsed_panes.clear();
    p.pane_name_for = None;
    p.pane_name_err = None;
    p.drag = None;
    p.replace_preview = None;
    p.raw_json_dirty = true;
    p.scene = Scene::default();

    if item.kind == "anim" {
        let anim_json = read_json_file(&item.path);
        p.active_clip = anim_json.as_ref().and_then(layout_anim::parse);
        p.active_anim_rel = Some(item.rel.clone());
        p.anim_doc = anim_json;
        p.anim_frame = 0.0;
        p.anim_playing = p.active_clip.is_some();

        let target_idx = item
            .info
            .target_layout
            .as_deref()
            .and_then(|rel| data.layouts.index_of_rel(rel));
        p.target_layout_idx = target_idx;
        if let Some(tidx) = target_idx {
            let target_item = &data.layouts.items[tidx];
            let (doc, orig) = load_layout_with_project(root, target_item);
            p.doc = doc;
            p.orig_doc = orig;
        } else {
            p.doc = None;
            p.orig_doc = None;
        }
        p.right_tab = RightTab::Info;
    } else {
        let (doc, orig) = load_layout_with_project(root, &item);
        p.doc = doc;
        p.orig_doc = orig;
        p.anim_doc = None;
        p.target_layout_idx = Some(idx);
        p.active_anim_rel = None;
        p.active_clip = None;
        p.anim_frame = 0.0;
        p.anim_playing = false;
    }

    p.scene_dirty = true;
    p.fit = true;
    p.fit_content_pending = item.screen == "part";
    p.offset = Vec2::ZERO;
    rebuild_scene(data, p);
}

fn load_anim_clip(data: &Data, p: &mut LayoutsPanel, anim_rel: Option<&str>) {
    match anim_rel {
        None => {
            p.active_anim_rel = None;
            p.active_clip = None;
            p.anim_playing = false;
            p.anim_frame = 0.0;
            p.scene_dirty = true;
        }
        Some(rel) => {
            if let Some(aidx) = data.layouts.index_of_rel(rel) {
                let path = &data.layouts.items[aidx].path;
                if let Some(json) = read_json_file(path) {
                    p.active_clip = layout_anim::parse(&json);
                    p.active_anim_rel = Some(rel.to_string());
                    p.anim_frame = 0.0;
                    p.anim_playing = p.active_clip.is_some();
                    p.scene_dirty = true;
                }
            }
        }
    }
}

fn rebuild_scene(data: &Data, p: &mut LayoutsPanel) {
    let Some(doc) = p.doc.clone() else {
        p.scene = Scene::default();
        p.scene_dirty = false;
        return;
    };

    let arc_rel = p
        .target_layout_idx
        .and_then(|i| data.layouts.items.get(i))
        .map(|l| l.arc_dir.clone())
        .unwrap_or_default();

    let anim_ov = p
        .active_clip
        .as_ref()
        .map(|clip| layout_anim::evaluate(clip, p.anim_frame));

    let part_cache = &mut p.part_cache;
    let mut loader = |part_name: &str| -> Option<(Value, String)> {
        let key = format!("{}::{}", arc_rel.to_lowercase(), part_name.to_lowercase());
        if let Some(cached) = part_cache.get(&key) {
            return cached.clone();
        }
        let resolved = data
            .layouts
            .find_part(&arc_rel, part_name)
            .and_then(|pidx| {
                let pl = &data.layouts.items[pidx];
                read_json_file(&pl.path).map(|v| (v, pl.arc_dir.clone()))
            });
        part_cache.insert(key, resolved.clone());
        resolved
    };

    p.scene = layout_scene::build_in_arc(&doc, &arc_rel, anim_ov.as_ref(), &mut loader);
    p.scene_dirty = false;
}

fn resolve_pending_request(data: &Data, root: &std::path::Path, p: &mut LayoutsPanel) {
    let Some(req) = p.pending_request.take() else { return };

    // Exact relative path first (Project dock, Quick Open, Cross-links)
    if let Some(idx) = data.layouts.index_of_rel(&req) {
        p.group_filter = None;
        p.cat_filter = None;
        p.kind_filter = None;
        p.mode_filter = None;
        p.screens_only = false;
        select_index(data, root, p, idx);
        p.scroll_browser_to_selected = true;
        return;
    }

    // Otherwise filter by query and select first strong stem/name hit
    p.query = req.clone();
    p.group_filter = None;
    p.cat_filter = None;
    p.kind_filter = None;
    p.mode_filter = None;
    p.screens_only = false;

    let req_low = req.trim().to_lowercase();
    let best = data
        .layouts
        .items
        .iter()
        .enumerate()
        .find(|(_, l)| l.stem.to_lowercase() == req_low || l.display_name.to_lowercase() == req_low)
        .map(|(i, _)| i)
        .or_else(|| {
            data.layouts
                .search_filtered(&req, None, None, None, None, false)
                .into_iter()
                .next()
        });
    if let Some(idx) = best {
        select_index(data, root, p, idx);
        p.scroll_browser_to_selected = true;
    }
}

/// Opens layout `rel` with the edits of the recovery file; false without such a layout.
pub(crate) fn put_back(app: &mut ViewerApp, rel: &str, doc: Value) -> bool {
    let Some(data) = app.data.as_deref() else { return false };
    let Some(index) = data.layouts.index_of_rel(rel) else { return false };
    let p = &mut app.panels.layouts;
    select_index(data, &app.dirs.root, p, index);
    p.apply_edit(true, |d| {
        *d = doc;
        true
    });
    p.mark_doc_dirty();
    true
}

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let Some(data) = app.data.as_deref() else {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("Indexing game assets…"));
        });
        return;
    };

    {
        let p = &mut app.panels.layouts;
        resolve_pending_request(data, &app.dirs.root, p);

        // Handle active selection synchronization & animation stepping
        if let Some(sel) = p.selected {
            if p.loaded_idx != Some(sel) {
                select_index(data, &app.dirs.root, p, sel);
            }
        } else if p.loaded_idx.is_none() {
            let first = data
                .layouts
                .items
                .iter()
                .position(|l| l.kind == "layout" && (l.screen == "top" || l.screen == "bottom"))
                .or_else(|| (!data.layouts.items.is_empty()).then_some(0));
            if let Some(idx) = first {
                select_index(data, &app.dirs.root, p, idx);
            }
        }
    }

    poll_save(app, ui.ctx());

    // Step active BFLAN animation playback (60 FPS)
    if app.panels.layouts.anim_playing
        && let Some(clip) = &app.panels.layouts.active_clip {
            let max_f = clip.frames.max(1.0);
            let dt = ui.input(|i| i.stable_dt).clamp(0.0, 0.1);
            app.panels.layouts.anim_frame += dt * 60.0;
            if app.panels.layouts.anim_frame >= max_f {
                if app.panels.layouts.anim_loop {
                    app.panels.layouts.anim_frame %= max_f;
                } else {
                    app.panels.layouts.anim_frame = max_f;
                    app.panels.layouts.anim_playing = false;
                }
            }
            app.panels.layouts.scene_dirty = true;
            ui.ctx().request_repaint();
        }

    if app.panels.layouts.scene_dirty
        && let Some(data) = app.data.as_deref() {
            rebuild_scene(data, &mut app.panels.layouts);
        }

    handle_shortcuts(app, ui);

    // Docked workspace matching Level Editor (`editor.rs`) structure:
    // Left dock (Browser / Panes), Right dock (Inspector / Usage Info), Center (Toolbar + Anim bar + Viewport)
    let panel = egui::Panel::left("layouts_left_dock")
        .resizable(true)
        .default_size(276.0)
        .size_range(220.0..=400.0)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(8)));
    LIST_DOCK.show(ui, panel, |ui| show_left_dock(app, ui));

    let panel = egui::Panel::right("layouts_right_dock")
        .resizable(true)
        .default_size(308.0)
        .size_range(240.0..=440.0)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(8)));
    SIDE_DOCK.show(ui, panel, |ui| show_right_dock(app, ui));

    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(theme::BG))
        .show(ui, |ui| show_center(app, ui));
}

/// Picks up a finished replace / export job; a layout that is in the mod now counts as saved.
pub(crate) fn poll_save(app: &mut ViewerApp, ctx: &egui::Context) {
    let job_done = app.panels.layouts.tools.job.poll();
    if job_done {
        app.panels.layouts.tools.message = app.panels.layouts.tools.job.message.clone();
        app.panels.layouts.tools.error = app.panels.layouts.tools.job.error.clone();
        if app.panels.layouts.tools.error.is_none() {
            if let Some(rel) = app.panels.layouts.pending_mod_save.take() {
                if app
                    .panels
                    .layouts
                    .target_layout_idx
                    .and_then(|i| app.data.as_deref()?.layouts.items.get(i))
                    .is_some_and(|l| l.rel == rel)
                {
                    app.panels.layouts.orig_doc = app.panels.layouts.doc.clone();
                }
                app.status = format!("Staged {rel} into mod/romfs");
            }
            if let Some(prev) = app.panels.layouts.tools.preview_path(&app.dirs.root) {
                app.panels.layouts.preview_seq += 1;
                app.panels.layouts.replace_preview = load_preview(
                    ctx,
                    &prev,
                    app.panels.layouts.preview_seq,
                    "layout",
                );
            }
        } else {
            app.panels.layouts.pending_mod_save = None;
            if let Some(err) = &app.panels.layouts.tools.error {
                app.status = format!("Layout save failed: {err}");
            }
        }
    }
}

fn handle_shortcuts(app: &mut ViewerApp, ui: &egui::Ui) {
    let wants_kbd = ui.ctx().egui_wants_keyboard_input();
    let p = &mut app.panels.layouts;
    if wants_kbd {
        return;
    }

    let (ctrl, shift) = ui.input(|i| (i.modifiers.ctrl || i.modifiers.mac_cmd, i.modifiers.shift));

    if ui.input(|i| i.key_pressed(egui::Key::Q)) {
        p.tool = LayoutTool::Select;
    } else if ui.input(|i| i.key_pressed(egui::Key::W)) {
        p.tool = LayoutTool::Move;
    } else if ui.input(|i| i.key_pressed(egui::Key::E)) {
        p.tool = LayoutTool::Rotate;
    } else if ui.input(|i| i.key_pressed(egui::Key::R)) {
        p.tool = LayoutTool::Resize;
    } else if ui.input(|i| i.key_pressed(egui::Key::S)) && !ctrl {
        p.snap = !p.snap;
    } else if ui.input(|i| i.key_pressed(egui::Key::G)) {
        p.show_grid = !p.show_grid;
    } else if ui.input(|i| i.key_pressed(egui::Key::H)) {
        p.show_hidden = !p.show_hidden;
    } else if ui.input(|i| i.key_pressed(egui::Key::F)) {
        let is_part = app
            .data
            .as_deref()
            .and_then(|d| p.selected.and_then(|i| d.layouts.items.get(i)))
            .is_some_and(|l| l.screen == "part");
        p.fit = true;
        p.fit_content_pending = !p.clip || is_part;
        p.offset = Vec2::ZERO;
    } else if ui.input(|i| i.key_pressed(egui::Key::Space)) && p.active_clip.is_some() {
        p.anim_playing = !p.anim_playing;
    }

    if let Some(pane_idx) = p.selected_pane {
        if ctrl && ui.input(|i| i.key_pressed(egui::Key::D)) && p.is_target_editable() {
            p.snapshot_undo();
            if let Some(doc) = p.doc.as_mut()
                && let Ok(new_idx) = layout_edit::duplicate_pane(doc, pane_idx) {
                    p.selected_pane = Some(new_idx);
                    p.mark_doc_dirty();
                }
            return;
        }
        if ui.input(|i| i.key_pressed(egui::Key::Delete)) && p.is_target_editable() {
            p.snapshot_undo();
            if let Some(doc) = p.doc.as_mut()
                && layout_edit::delete_pane(doc, pane_idx).is_ok() {
                    p.selected_pane = None;
                    p.mark_doc_dirty();
                }
            return;
        }

        // Arrow keys nudge selected pane cleanly (1px, or 10px with Shift)
        if p.center_tab == CenterTab::Canvas && p.is_target_editable() {
            let step = if shift { 10.0 } else { 1.0 };
            let mut dx = 0.0;
            let mut dy = 0.0;
            if ui.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                dx -= step;
            }
            if ui.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                dx += step;
            }
            if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                dy += step;
            }
            if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                dy -= step;
            }
            if (dx != 0.0 || dy != 0.0)
                && let Some(props) = p.doc.as_ref().and_then(|d| layout_edit::read_pane_props(d, pane_idx)) {
                    let mut t = props.translate;
                    t[0] += dx;
                    t[1] += dy;
                    p.apply_edit(true, |d| layout_edit::set_translate(d, pane_idx, t));
                }
        }
    }
}

// ============================================================================
// Left Dock: Category + Search Browser & Interactive Pane Hierarchy
// ============================================================================

fn show_left_dock(app: &mut ViewerApp, ui: &mut egui::Ui) {
    LIST_DOCK.header(ui, |_| {});
    let pane_count = app.panels.layouts.scene.panes.len();
    let pane_label = format!("Panes ({pane_count})");
    let choice = icons::segmented(
        ui,
        &[
            ("Browse", app.panels.layouts.left_tab == LeftTab::Browser, true, "Browse & filter all layouts and animations"),
            (&pane_label, app.panels.layouts.left_tab == LeftTab::Hierarchy, true, "Inspect & toggle the scene pane tree"),
        ],
    );
    if let Some(i) = choice {
        app.panels.layouts.left_tab = if i == 0 { LeftTab::Browser } else { LeftTab::Hierarchy };
    }
    ui.add_space(6.0);

    match app.panels.layouts.left_tab {
        LeftTab::Browser => show_browser(app, ui),
        LeftTab::Hierarchy => show_hierarchy(app, ui),
    }
}

fn show_browser(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let Some(data) = app.data.as_deref() else { return };
    let p = &mut app.panels.layouts;

    // 1. Search bar with inline clear button
    super::asset_chrome::search_bar(ui, &mut p.query, "Search name, stem, text, func…");
    ui.add_space(4.0);

    // 2. Compact Kind & Mode segmented pills
    ui.horizontal(|ui| {
        let k = p.kind_filter.as_deref();
        if let Some(c) = icons::segmented(
            ui,
            &[
                ("All", k.is_none(), true, "Show layouts and animations"),
                ("BFLYT", k == Some("layout"), true, "Layouts only"),
                ("BFLAN", k == Some("anim"), true, "Animations only"),
            ],
        ) {
            p.kind_filter = match c {
                1 => Some("layout".into()),
                2 => Some("anim".into()),
                _ => None,
            };
        }
        let m = p.mode_filter.as_deref();
        if let Some(c) = icons::segmented(
            ui,
            &[
                ("Any", m.is_none(), true, "Any UI mode"),
                ("3D", m == Some("3d"), true, "3D mode UI"),
                ("2D", m == Some("2d"), true, "2D mode UI"),
            ],
        ) {
            p.mode_filter = match c {
                1 => Some("3d".into()),
                2 => Some("2d".into()),
                _ => None,
            };
        }
    });
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.checkbox(&mut p.screens_only, "Full screens only (Top / Bottom)");
        let has_filters = p.group_filter.is_some()
            || p.cat_filter.is_some()
            || p.kind_filter.is_some()
            || p.mode_filter.is_some()
            || p.screens_only
            || !p.query.is_empty();
        if has_filters && ui.link("Reset").clicked() {
            p.query.clear();
            p.group_filter = None;
            p.cat_filter = None;
            p.kind_filter = None;
            p.mode_filter = None;
            p.screens_only = false;
        }
    });

    ui.add_space(4.0);

    // 3. Visual Group & Subcategory Selector
    let total = data.layouts.items.len();
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::same(6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Categories").size(11.5).strong().color(theme::TEXT_DIM));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if p.cat_filter.is_some() && ui.link("All subcategories").clicked() {
                        p.cat_filter = None;
                    }
                });
            });
            ui.add_space(3.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                let all_active = p.group_filter.is_none();
                if category_chip(ui, &format!("All ({total})"), theme::ACCENT, all_active).clicked() {
                    p.group_filter = None;
                    p.cat_filter = None;
                }
                for g in GROUP_ORDER {
                    let count = data
                        .layouts
                        .groups()
                        .iter()
                        .find(|(name, _)| name == g)
                        .map(|(_, c)| *c)
                        .unwrap_or(0);
                    if count == 0 {
                        continue;
                    }
                    let active = p.group_filter.as_deref() == Some(g);
                    if category_chip(ui, &format!("{g} ({count})"), group_color(g), active).clicked() {
                        if active {
                            p.group_filter = None;
                            p.cat_filter = None;
                        } else {
                            p.group_filter = Some(g.to_string());
                            p.cat_filter = None;
                        }
                    }
                }
            });

            // Subcategory drill-down chips whenever a Group is selected
            if let Some(active_grp) = p.group_filter.clone() {
                let prefix = format!("{active_grp} / ");
                let subcats: Vec<(&str, &str, usize)> = data
                    .layouts
                    .categories()
                    .iter()
                    .filter_map(|(cat, count)| {
                        cat.strip_prefix(&prefix).map(|short| (cat.as_str(), short, *count))
                    })
                    .collect();
                if subcats.len() > 1 {
                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(3.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(4.0, 3.0);
                        let gcol = group_color(&active_grp);
                        for (full_cat, short, count) in subcats {
                            let active = p.cat_filter.as_deref() == Some(full_cat);
                            if category_chip(ui, &format!("{short} ({count})"), gcol, active).clicked() {
                                p.cat_filter = if active {
                                    None
                                } else {
                                    Some(full_cat.to_string())
                                };
                            }
                        }
                    });
                }
            }
        });

    ui.add_space(4.0);

    // 4. Filtered count + keyboard navigation + Virtualized 2-line list
    let visible: Vec<usize> = p.filtered(data).to_vec();
    ui.label(theme::faint_label(format!(
        "Showing {} / {} assets",
        visible.len(),
        data.layouts.items.len()
    )));
    ui.add_space(2.0);

    // Keyboard step in list when no text input is active (and arrows aren't nudging a selected pane)
    let mut scroll_row: Option<usize> = std::mem::take(&mut p.scroll_browser_to_selected)
        .then(|| p.selected.and_then(|s| visible.iter().position(|&v| v == s)))
        .flatten();
    if p.selected_pane.is_none() {
        if let Some((next_idx, nav_row)) = crate::ui::list_nav(ui.ctx(), &visible, p.selected.as_ref()) {
            p.selected = Some(next_idx);
            select_index(data, &app.dirs.root, p, next_idx);
            scroll_row = Some(nav_row);
        }
    } else if !ui.ctx().egui_wants_keyboard_input() && !visible.is_empty() {
        let (pu, pd, home, end) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::PageUp),
                i.key_pressed(egui::Key::PageDown),
                i.key_pressed(egui::Key::Home),
                i.key_pressed(egui::Key::End),
            )
        });
        if pu || pd || home || end {
            let last = visible.len() - 1;
            let cur = p
                .selected
                .and_then(|s| visible.iter().position(|&v| v == s))
                .unwrap_or(0);
            let next_pos = if home {
                0
            } else if end {
                last
            } else if pd {
                (cur + 15).min(last)
            } else {
                cur.saturating_sub(15)
            };
            let next_idx = visible[next_pos];
            p.selected = Some(next_idx);
            select_index(data, &app.dirs.root, p, next_idx);
            scroll_row = Some(next_pos);
        }
    }

    let mut newly_clicked: Option<usize> = None;
    let selected = p.selected;
    let edited_rel = p
        .target_layout_idx
        .filter(|_| p.edited_panes() > 0)
        .and_then(|i| data.layouts.items.get(i))
        .map(|l| l.rel.clone());

    let row_h = 38.0;
    crate::ui::show_rows_scrolled(
        ui,
        "layout_browser_list",
        row_h,
        2.0,
        visible.len(),
        scroll_row,
        |ui, range| {
            for row in range {
                let idx = visible[row];
                let l = &data.layouts.items[idx];
                let is_sel = selected == Some(idx);
                let is_dirty = edited_rel.as_deref() == Some(l.rel.as_str());
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), row_h),
                    egui::Sense::click(),
                );
                if ui.is_rect_visible(rect) {
                    let fill = if is_sel {
                        theme::BG_SELECT
                    } else if resp.hovered() {
                        theme::BG_HOVER
                    } else {
                        Color32::TRANSPARENT
                    };
                    if fill != Color32::TRANSPARENT {
                        ui.painter().rect_filled(rect, 4.0, fill);
                    }
                    if is_sel {
                        let bar = Rect::from_min_max(rect.left_top(), Pos2::new(rect.left() + 3.0, rect.bottom()));
                        ui.painter().rect_filled(bar, 1.5, group_color(&l.group));
                    }

                    let (tag, tag_col) = badge_style(&l.screen, &l.kind);
                    let badge_rect = Rect::from_min_size(
                        Pos2::new(rect.left() + 7.0, rect.top() + 5.0),
                        Vec2::new(30.0, 14.0),
                    );
                    ui.painter().rect_filled(
                        badge_rect,
                        3.0,
                        Color32::from_rgba_unmultiplied(tag_col.r(), tag_col.g(), tag_col.b(), 34),
                    );
                    ui.painter().text(
                        badge_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        tag,
                        egui::FontId::proportional(9.5),
                        tag_col,
                    );

                    let title_x = badge_rect.right() + 6.0;
                    let text_clip = Rect::from_min_max(
                        Pos2::new(title_x, rect.top()),
                        Pos2::new(rect.right() - if is_dirty { 16.0 } else { 6.0 }, rect.bottom()),
                    );
                    let row_painter = ui.painter().with_clip_rect(text_clip);

                    let title_galley = row_painter.layout_no_wrap(
                        l.display_name.clone(),
                        egui::FontId::proportional(12.2),
                        if is_sel { theme::TEXT } else { Color32::from_rgb(224, 228, 236) },
                    );
                    row_painter.galley(
                        Pos2::new(title_x, rect.top() + 4.0),
                        title_galley,
                        theme::TEXT,
                    );

                    if is_dirty {
                        ui.painter().circle_filled(
                            Pos2::new(rect.right() - 8.0, rect.top() + 11.0),
                            3.0,
                            theme::ACCENT,
                        );
                    }

                    let sub_right = if l.mode != "shared" {
                        format!("{} · {}", l.stem, l.mode.to_uppercase())
                    } else {
                        l.stem.clone()
                    };
                    let sub_galley = row_painter.layout_no_wrap(
                        sub_right,
                        egui::FontId::monospace(10.5),
                        theme::TEXT_FAINT,
                    );
                    row_painter.galley(
                        Pos2::new(title_x, rect.top() + 21.0),
                        sub_galley,
                        theme::TEXT_FAINT,
                    );
                }
                if resp.clicked() {
                    newly_clicked = Some(idx);
                }
            }
        });

    if let Some(idx) = newly_clicked {
        select_index(data, &app.dirs.root, p, idx);
    }
}

fn category_chip(ui: &mut egui::Ui, label: &str, accent: Color32, active: bool) -> egui::Response {
    let fill = if active {
        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 54)
    } else {
        theme::BG_INPUT
    };
    let stroke = if active {
        Stroke::new(1.0, accent)
    } else {
        Stroke::new(1.0, theme::BORDER)
    };
    let text_col = if active { theme::TEXT } else { theme::TEXT_DIM };
    ui.add(
        egui::Button::new(egui::RichText::new(label).size(11.0).color(text_col))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(10.0)
            .min_size(Vec2::new(0.0, 20.0)),
    )
}

fn show_hierarchy(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let p = &mut app.panels.layouts;
    if p.scene.panes.is_empty() {
        ui.label(theme::dim_label("No panes in the active layout."));
        return;
    }

    ui.horizontal(|ui| {
        ui.add_sized(
            [(ui.available_width() - 24.0).max(60.0), 22.0],
            egui::TextEdit::singleline(&mut p.pane_filter).hint_text("Filter panes…"),
        );
        if !p.pane_filter.is_empty() && crate::ui::widgets::btn(ui, "×").clicked() {
            p.pane_filter.clear();
        }
    });
    ui.add_space(4.0);

    let changed_set: HashSet<usize> = match (&p.doc, &p.orig_doc) {
        (Some(cur), Some(orig)) => layout_edit::changed_pane_indices(cur, orig).into_iter().collect(),
        _ => HashSet::new(),
    };
    let editable = p.is_target_editable();
    let filter_low = p.pane_filter.trim().to_lowercase();
    let filtering = !filter_low.is_empty();

    let mut visible_nodes: Vec<PaneNode> = Vec::new();
    let mut skip_depth: Option<usize> = None;
    for node in &p.scene.panes {
        if filtering {
            let hit = node.name.to_lowercase().contains(&filter_low)
                || node.text_preview.to_lowercase().contains(&filter_low)
                || node.part_name.as_deref().is_some_and(|s| s.to_lowercase().contains(&filter_low));
            if hit {
                visible_nodes.push(node.clone());
            }
            continue;
        }
        if let Some(sd) = skip_depth {
            if node.tree_depth > sd {
                continue;
            }
            skip_depth = None;
        }
        visible_nodes.push(node.clone());
        if p.collapsed_panes.contains(&node.index) {
            skip_depth = Some(node.tree_depth);
        }
    }

    let mut select_req: Option<usize> = None;
    let mut toggle_collapse: Option<usize> = None;
    let mut toggle_vis: Option<(usize, u8)> = None;
    let mut dup_req: Option<usize> = None;
    let mut del_req: Option<usize> = None;

    let selected_pane = p.selected_pane;
    let collapsed = &p.collapsed_panes;

    egui::ScrollArea::vertical()
        .id_salt("pane_hierarchy_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for node in &visible_nodes {
                let is_sel = selected_pane == Some(node.index);
                let is_dirty = changed_set.contains(&node.index);
                let has_children = !node.children.is_empty();
                let is_collapsed = collapsed.contains(&node.index);
                let indent = if filtering { 0.0 } else { (node.tree_depth as f32) * 12.0 };

                let resp = ui.horizontal(|ui| {
                    ui.add_space(indent);
                    if has_children && !filtering {
                        let arrow = if is_collapsed { ">" } else { "v" };
                        if ui
                            .add(egui::Button::new(egui::RichText::new(arrow).monospace().size(10.0)).frame(false))
                            .clicked()
                        {
                            toggle_collapse = Some(node.index);
                        }
                    } else {
                        ui.add_space(13.0);
                    }

                    // Eye toggle (painted vector icon so zero font glyph fallbacks occur)
                    if editable {
                        let (er, eye_resp) = ui.allocate_exact_size(Vec2::new(18.0, 18.0), egui::Sense::click());
                        let eye_col = if node.visible {
                            if eye_resp.hovered() { theme::TEXT } else { theme::TEXT_DIM }
                        } else {
                            Color32::from_rgb(78, 82, 94)
                        };
                        icons::paint(ui.painter(), Rect::from_center_size(er.center(), Vec2::splat(13.0)), Icon::Eye, eye_col);
                        if !node.visible {
                            ui.painter().line_segment(
                                [Pos2::new(er.left() + 3.0, er.bottom() - 3.0), Pos2::new(er.right() - 3.0, er.top() + 3.0)],
                                Stroke::new(1.3, Color32::from_rgb(160, 90, 90)),
                            );
                        }
                        if eye_resp
                            .on_hover_text(if node.visible { "Hide pane" } else { "Show pane" })
                            .clicked()
                        {
                            toggle_vis = Some((node.index, node.flags ^ 1));
                        }
                    }

                    // Kind pill
                    ui.label(
                        egui::RichText::new(pane_kind_tag(&node.kind))
                            .monospace()
                            .size(10.5)
                            .color(pane_kind_color(&node.kind)),
                    );

                    let name_col = if is_sel {
                        theme::TEXT
                    } else if node.effective_visible {
                        Color32::from_rgb(212, 218, 228)
                    } else {
                        theme::TEXT_FAINT
                    };
                    let mut suffix = String::new();
                    if !node.text_preview.is_empty() {
                        let short: String = node.text_preview.chars().take(18).collect();
                        suffix = format!("  \"{short}\"");
                    } else if let Some(part) = &node.part_name {
                        suffix = format!("  -> {part}");
                    }
                    let label = egui::RichText::new(format!("{}{suffix}", node.name))
                        .size(11.5)
                        .color(name_col);
                    let row_btn = egui::Button::new(label)
                        .fill(if is_sel { theme::BG_SELECT } else { Color32::TRANSPARENT })
                        .stroke(Stroke::NONE)
                        .corner_radius(3.0);
                    let r = ui.add(row_btn);
                    if is_dirty {
                        ui.label(egui::RichText::new("●").size(9.0).color(theme::ACCENT));
                    }
                    r
                });

                let r = resp.inner;
                if r.clicked() {
                    select_req = Some(node.index);
                }
                if editable {
                    r.context_menu(|ui| {
                        if crate::ui::widgets::btn(ui, "Select & Inspect").clicked() {
                            select_req = Some(node.index);
                            ui.close();
                        }
                        if crate::ui::widgets::btn(ui, "Duplicate Pane (Ctrl+D)")
                            .on_hover_text("The copy loads in game but is not drawn: the game draws only panes its code looks up by name (emulator-tested).")
                            .clicked()
                        {
                            dup_req = Some(node.index);
                            ui.close();
                        }
                        if crate::ui::widgets::btn_danger(ui, "Delete Pane (Del)").clicked() {
                            del_req = Some(node.index);
                            ui.close();
                        }
                    });
                }
            }
        });

    if let Some(i) = toggle_collapse
        && !p.collapsed_panes.insert(i) {
            p.collapsed_panes.remove(&i);
        }
    if let Some(i) = select_req {
        p.selected_pane = Some(i);
        p.right_tab = RightTab::Inspector;
    }
    if let Some((i, new_flags)) = toggle_vis {
        p.apply_edit(true, |d| layout_edit::set_flags(d, i, new_flags));
    }
    if let Some(i) = dup_req {
        p.snapshot_undo();
        if let Some(doc) = p.doc.as_mut()
            && let Ok(new_idx) = layout_edit::duplicate_pane(doc, i) {
                p.selected_pane = Some(new_idx);
                p.right_tab = RightTab::Inspector;
                p.mark_doc_dirty();
            }
    }
    if let Some(i) = del_req {
        p.snapshot_undo();
        if let Some(doc) = p.doc.as_mut()
            && layout_edit::delete_pane(doc, i).is_ok() {
                if p.selected_pane == Some(i) {
                    p.selected_pane = None;
                }
                p.mark_doc_dirty();
            }
    }
}

// ============================================================================
// Center Workspace: Toolbar, Animation Bar, Canvas / Table / Raw / Export
// ============================================================================

fn show_center(app: &mut ViewerApp, ui: &mut egui::Ui) {
    show_toolbar(app, ui);

    let cur_item = app.data.as_deref().and_then(|d| {
        app.panels
            .layouts
            .selected
            .and_then(|i| d.layouts.items.get(i))
            .cloned()
    });

    let Some(item) = cur_item else {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("Choose a layout or animation from the browser."));
        });
        return;
    };

    // Info & Animation playback strip
    show_header_and_anim_bar(app, ui, &item);

    // Center view mode tabs
    egui::Frame::new()
        .fill(theme::BG_PANEL)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let pane_n = app.panels.layouts.scene.panes.len();
                let tabs = [
                    (CenterTab::Canvas, "Canvas"),
                    (CenterTab::Table, "Panes Table"),
                    (CenterTab::RawJson, "Raw JSON"),
                    (CenterTab::Replace, "Export / Stage"),
                ];
                for (t, label) in tabs {
                    let active = app.panels.layouts.center_tab == t;
                    let text = if t == CenterTab::Table {
                        format!("{label} ({pane_n})")
                    } else {
                        label.to_string()
                    };
                    if ui
                        .selectable_label(
                            active,
                            egui::RichText::new(text)
                                .size(12.0)
                                .color(if active { theme::ACCENT } else { theme::TEXT_DIM }),
                        )
                        .clicked()
                    {
                        app.panels.layouts.center_tab = t;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(theme::faint_label(format!(
                        "{:.0}%  ·  {}",
                        app.panels.layouts.zoom * 100.0,
                        app.panels.layouts.tool.hint()
                    )));
                });
            });
        });

    match app.panels.layouts.center_tab {
        CenterTab::Canvas => show_canvas_tab(app, ui),
        CenterTab::Table => show_panes_table_tab(app, ui),
        CenterTab::RawJson => show_raw_json_tab(app, ui),
        CenterTab::Replace => show_replace_tab(app, ui, &item),
    }
}

fn show_toolbar(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let editable = app.panels.layouts.is_target_editable();
    let has_sel_pane = app.panels.layouts.selected_pane.is_some();
    let changes = app.panels.layouts.edited_panes();
    let saving = app.panels.layouts.tools.job.running;

    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;

                // Tool buttons
                let tools = [
                    (LayoutTool::Select, Icon::Select),
                    (LayoutTool::Move, Icon::Move),
                    (LayoutTool::Rotate, Icon::Rotate),
                    (LayoutTool::Resize, Icon::Scale),
                ];
                for (tool, icon) in tools {
                    let active = app.panels.layouts.tool == tool;
                    let tip = format!("{} [{}]", tool.label(), tool.key());
                    if icons::icon_button(ui, icon, active, true, &tip).clicked() {
                        app.panels.layouts.tool = tool;
                    }
                }

                icons::vsep(ui);

                // Snap & Grid
                if icons::icon_button(ui, Icon::Snap, app.panels.layouts.snap, true, "Snap to step [S]").clicked() {
                    app.panels.layouts.snap = !app.panels.layouts.snap;
                }
                if app.panels.layouts.snap {
                    let step_lbl = format!("{}px", app.panels.layouts.snap_step as i32);
                    if ui
                        .add(egui::Button::new(egui::RichText::new(step_lbl).size(11.0).monospace()).min_size(Vec2::new(28.0, 22.0)))
                        .on_hover_text("Cycle snap step (1 / 2 / 4 / 8 / 16 px)")
                        .clicked()
                    {
                        app.panels.layouts.snap_step = match app.panels.layouts.snap_step as i32 {
                            1 => 2.0,
                            2 => 4.0,
                            4 => 8.0,
                            8 => 16.0,
                            _ => 1.0,
                        };
                    }
                }
                if icons::icon_button(ui, Icon::Grid, app.panels.layouts.show_grid, true, "Toggle grid [G]").clicked() {
                    app.panels.layouts.show_grid = !app.panels.layouts.show_grid;
                }

                icons::vsep(ui);

                // Pane actions & Focus
                if icons::icon_button(
                    ui,
                    Icon::Duplicate,
                    false,
                    editable && has_sel_pane,
                    "Duplicate selected pane [Ctrl+D]. Tested in game: the copy loads but is not drawn (the game draws only panes its code looks up by name), so it is for previews; move or edit existing panes for in-game changes.",
                )
                .clicked()
                    && let Some(idx) = app.panels.layouts.selected_pane {
                        app.panels.layouts.snapshot_undo();
                        if let Some(doc) = app.panels.layouts.doc.as_mut()
                            && let Ok(new_idx) = layout_edit::duplicate_pane(doc, idx) {
                                app.panels.layouts.selected_pane = Some(new_idx);
                                app.panels.layouts.mark_doc_dirty();
                            }
                    }
                if icons::icon_button(
                    ui,
                    Icon::Delete,
                    false,
                    editable && has_sel_pane,
                    "Delete selected pane [Del]",
                )
                .clicked()
                    && let Some(idx) = app.panels.layouts.selected_pane {
                        app.panels.layouts.snapshot_undo();
                        if let Some(doc) = app.panels.layouts.doc.as_mut()
                            && layout_edit::delete_pane(doc, idx).is_ok() {
                                app.panels.layouts.selected_pane = None;
                                app.panels.layouts.mark_doc_dirty();
                            }
                    }
                if icons::icon_button(ui, Icon::Focus, false, true, "Fit layout in view [F]").clicked() {
                    let is_part = app
                        .data
                        .as_deref()
                        .and_then(|d| app.panels.layouts.selected.and_then(|i| d.layouts.items.get(i)))
                        .is_some_and(|l| l.screen == "part");
                    app.panels.layouts.fit = true;
                    app.panels.layouts.fit_content_pending = !app.panels.layouts.clip || is_part;
                    app.panels.layouts.offset = Vec2::ZERO;
                }
                if ui
                    .add(egui::Button::new(egui::RichText::new("100%").size(11.0)).min_size(Vec2::new(36.0, 22.0)))
                    .on_hover_text("Reset zoom to 1:1")
                    .clicked()
                {
                    app.panels.layouts.fit = false;
                    app.panels.layouts.zoom = 1.0;
                    app.panels.layouts.offset = Vec2::ZERO;
                }

                icons::vsep(ui);

                // View options popup
                let mut open_view_left = LIST_DOCK.shown();
                let mut open_view_right = SIDE_DOCK.shown();
                icons::icon_menu_button(ui, "layout_view_menu", Icon::Eye, Some("View"), "Canvas display & docks", |ui| {
                    let engine = app.versions.text_engine;
                    let p = &mut app.panels.layouts;
                    ui.checkbox(&mut p.show_textures, "Render textures");
                    ui.checkbox(&mut p.show_gizmos, "Show selection & gizmos");
                    if engine != Default::default() {
                        ui.checkbox(&mut p.fit_text, "Fit long text like the patch does").on_hover_text(engine.note());
                    }
                    ui.checkbox(&mut p.show_hidden, "Show hidden panes [H]");
                    ui.checkbox(&mut p.show_labels, "Show pane name labels");
                    ui.checkbox(&mut p.show_screen_frame, "Show screen outline");
                    ui.checkbox(&mut p.clip, "Clip to screen bounds");
                    ui.checkbox(&mut p.dim_outside, "Dim outside screen");
                    ui.separator();
                    ui.label(theme::faint_label("Canvas Background"));
                    for bg in [CanvasBg::Black, CanvasBg::Slate, CanvasBg::Checker] {
                        if ui.radio_value(&mut p.bg, bg, bg.label()).clicked() {
                            ui.close();
                        }
                    }
                    ui.separator();
                    ui.checkbox(&mut open_view_left, "Show Browser / Panes dock");
                    ui.checkbox(&mut open_view_right, "Show Inspector / Info dock");
                });
                LIST_DOCK.set_shown(open_view_left);
                SIDE_DOCK.set_shown(open_view_right);

                // Right-aligned save / undo / status controls
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let save_lbl = if saving {
                        "Saving…"
                    } else if changes > 0 {
                        "Save to mod ●"
                    } else {
                        "Save to mod"
                    };
                    let save_fill = if changes > 0 { theme::ACCENT } else { theme::BG_INPUT };
                    let save_text = if changes > 0 { theme::ON_LIGHT } else { theme::TEXT };
                    let save_btn = egui::Button::new(egui::RichText::new(save_lbl).size(12.0).color(save_text).strong())
                        .fill(save_fill)
                        .stroke(Stroke::new(1.0, if changes > 0 { theme::ACCENT } else { theme::BORDER_LIGHT }))
                        .corner_radius(4.0)
                        .min_size(Vec2::new(88.0, 24.0));
                    if ui
                        .add_enabled(!saving && app.panels.layouts.loaded_rel.is_some(), save_btn)
                        .on_hover_text("Write edited JSON to editor_projects/layouts/ and stage rebuilt BFLYT into mod/romfs [Ctrl+S]")
                        .clicked()
                    {
                        LayoutsPanel::save_layout(app);
                    }

                    // More menu
                    let mut do_revert = false;
                    let mut do_export = false;
                    let mut do_copy = false;
                    let rel_copy = app.panels.layouts.loaded_rel.clone();
                    icons::icon_menu_button(ui, "layout_more_menu", Icon::More, None, "More actions", |ui| {
                        if ui.add_enabled(changes > 0, egui::Button::new("Revert All Edits")).clicked() {
                            do_revert = true;
                            ui.close();
                        }
                        if crate::ui::widgets::btn(ui, "Export Binary & JSON…").clicked() {
                            do_export = true;
                            ui.close();
                        }
                        if crate::ui::widgets::btn(ui, "Open Export / Stage Tab").clicked() {
                            app.panels.layouts.center_tab = CenterTab::Replace;
                            ui.close();
                        }
                        if rel_copy.is_some() && crate::ui::widgets::btn(ui, "Copy Asset Path").clicked() {
                            do_copy = true;
                            ui.close();
                        }
                    });
                    if do_revert
                        && let Some(orig) = app.panels.layouts.orig_doc.clone() {
                            app.panels.layouts.snapshot_undo();
                            app.panels.layouts.doc = Some(orig);
                            app.panels.layouts.mark_doc_dirty();
                        }
                    if do_export
                        && let Some(rel) = rel_copy.as_deref() {
                            app.panels.layouts.tools.start_export(&app.dirs.root, "layout", rel);
                            app.panels.layouts.center_tab = CenterTab::Replace;
                        }
                    if do_copy
                        && let Some(rel) = rel_copy {
                            ui.ctx().copy_text(rel);
                        }

                    icons::vsep(ui);

                    let can_undo = app.panels.layouts.can_undo();
                    let can_redo = app.panels.layouts.can_redo();
                    if icons::icon_button(ui, Icon::Redo, false, can_redo, "Redo [Ctrl+Y]").clicked() {
                        app.panels.layouts.redo_action();
                    }
                    if icons::icon_button(ui, Icon::Undo, false, can_undo, "Undo [Ctrl+Z]").clicked() {
                        app.panels.layouts.undo_action();
                    }

                    if changes > 0 {
                        pill_badge(ui, &format!("{changes} unsaved"), theme::ACCENT);
                    }
                });
            });
        });
}

fn show_header_and_anim_bar(app: &mut ViewerApp, ui: &mut egui::Ui, item: &Layout) {
    let mut jump_target_req: Option<String> = None;
    let mut jump_area_req: Option<String> = None;

    if let Some(data) = app.data.as_deref() {
        let p = &mut app.panels.layouts;
        let mut load_anim_req: Option<Option<String>> = None;

        egui::Frame::new()
            .fill(Color32::from_rgb(20, 22, 28))
            .stroke(Stroke::new(1.0, theme::BORDER))
            .inner_margin(egui::Margin::symmetric(10, 5))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&item.display_name).size(13.5).strong().color(theme::TEXT));
                    let (tag, col) = badge_style(&item.screen, &item.kind);
                    pill_badge(ui, tag, col);
                    if item.mode != "shared" {
                        pill_badge(ui, &item.mode.to_uppercase(), theme::TEXT_DIM);
                    }
                    pill_badge(ui, &item.category, group_color(&item.group));

                    if let Some(area) = &item.area
                        && ui
                            .add(egui::Button::new(egui::RichText::new(format!("Area {area} ->")).size(11.0).color(theme::INFO)).frame(false))
                            .on_hover_text("Open area in Level Editor")
                            .clicked()
                        {
                            jump_area_req = Some(area.clone());
                        }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if p.scene.width > 0.0 {
                            ui.label(theme::faint_label(format!(
                                "{:.0}×{:.0}",
                                p.scene.width, p.scene.height
                            )));
                        }
                        ui.label(egui::RichText::new(&item.stem).monospace().size(11.0).color(theme::TEXT_FAINT));
                    });
                });

                // Paired animations strip OR animation target notice
                let paired_anims: Vec<String> = if item.kind == "anim" {
                    vec![item.rel.clone()]
                } else {
                    item.info.animations.clone()
                };

                if item.kind == "anim" || !paired_anims.is_empty() {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if item.kind == "anim" {
                            if let Some(target_rel) = &item.info.target_layout {
                                let target_name = data
                                    .layouts
                                    .index_of_rel(target_rel)
                                    .map(|i| data.layouts.items[i].display_name.as_str())
                                    .unwrap_or(target_rel.as_str());
                                ui.label(theme::dim_label(format!("Animating: {target_name}")));
                                if ui.link("Edit target layout ->").clicked() {
                                    jump_target_req = Some(target_rel.clone());
                                }
                            } else {
                                ui.colored_label(theme::WARN, "No matching target BFLYT layout found for this animation.");
                            }
                            icons::vsep(ui);
                        } else {
                            let cur_label = p
                                .active_anim_rel
                                .as_deref()
                                .and_then(|rel| data.layouts.index_of_rel(rel))
                                .map(|i| data.layouts.items[i].display_name.clone())
                                .unwrap_or_else(|| "Static (no animation)".into());

                            ui.label(theme::faint_label("Anim:"));
                            egui::ComboBox::from_id_salt("layout_anim_combo")
                                .selected_text(cur_label)
                                .width(220.0)
                                .show_ui(ui, |ui| {
                                    if ui
                                        .selectable_label(p.active_anim_rel.is_none(), "Static (no animation)")
                                        .clicked()
                                    {
                                        load_anim_req = Some(None);
                                    }
                                    for anim_rel in &paired_anims {
                                        let lbl = data
                                            .layouts
                                            .index_of_rel(anim_rel)
                                            .map(|i| data.layouts.items[i].display_name.clone())
                                            .unwrap_or_else(|| anim_rel.clone());
                                        let sel = p.active_anim_rel.as_deref() == Some(anim_rel.as_str());
                                        if ui.selectable_label(sel, lbl).clicked() {
                                            load_anim_req = Some(Some(anim_rel.clone()));
                                        }
                                    }
                                });
                        }

                        if let Some(clip) = &p.active_clip {
                            let max_f = clip.frames.max(1.0);
                            if icons::icon_button(
                                ui,
                                if p.anim_playing { Icon::Pause } else { Icon::Play },
                                p.anim_playing,
                                true,
                                "Play / Pause animation [Space]",
                            )
                            .clicked()
                            {
                                p.anim_playing = !p.anim_playing;
                            }
                            if icons::icon_button(
                                ui,
                                Icon::SkipBack,
                                false,
                                true,
                                "Reset animation to frame 0",
                            )
                            .clicked()
                            {
                                p.anim_frame = 0.0;
                                p.scene_dirty = true;
                            }
                            let mut frame = p.anim_frame;
                            if ui
                                .add(egui::Slider::new(&mut frame, 0.0..=max_f).fixed_decimals(0).suffix(format!(" / {max_f:.0}f")))
                                .changed()
                            {
                                p.anim_frame = frame;
                                p.anim_playing = false;
                                p.scene_dirty = true;
                            }
                            ui.checkbox(&mut p.anim_loop, "Loop");
                            let tip = clip.target_names.join(", ");
                            ui.label(theme::faint_label(format!("{} targets", clip.target_names.len())))
                                .on_hover_text(tip);
                        }
                    });
                }
            });

        if let Some(req) = load_anim_req {
            load_anim_clip(data, p, req.as_deref());
            rebuild_scene(data, p);
        }
    }

    if let Some(rel) = jump_target_req {
        app.open_layout(&rel);
    }
    if let Some(area) = jump_area_req {
        app.panels.editor.request(&app.dirs.root, &area);
        app.go(crate::app::Section::Editor);
    }
}

fn show_canvas_tab(app: &mut ViewerApp, ui: &mut egui::Ui) {
    // Take `scene`, `doc`, `fonts`, `tex_bank`, `drag`, `undo` temporarily via std::mem::take / field split
    // so `show_canvas` can hold `&mut ViewerApp` without borrow conflicts.
    let scene = std::mem::take(&mut app.panels.layouts.scene);
    let mut doc = app.panels.layouts.doc.take();
    let mut selected_pane = app.panels.layouts.selected_pane;
    let mut drag = app.panels.layouts.drag.take();
    let mut fonts = std::mem::take(&mut app.panels.layouts.fonts);
    let mut tex_bank = std::mem::take(&mut app.panels.layouts.tex_bank);
    let mut zoom = app.panels.layouts.zoom;
    let mut offset = app.panels.layouts.offset;
    let mut fit = app.panels.layouts.fit;
    let mut fit_content_pending = app.panels.layouts.fit_content_pending;
    let editable = app.panels.layouts.target_layout_idx.is_some() && doc.is_some();
    let mut pending_undo: Option<Value> = None;

    let prev_sel = selected_pane;
    let mut cfg = CanvasViewCfg {
        tool: if editable { app.panels.layouts.tool } else { LayoutTool::Select },
        snap: app.panels.layouts.snap,
        snap_step: app.panels.layouts.snap_step,
        show_textures: app.panels.layouts.show_textures,
        show_labels: app.panels.layouts.show_labels,
        show_hidden: app.panels.layouts.show_hidden,
        show_screen_frame: app.panels.layouts.show_screen_frame,
        show_grid: app.panels.layouts.show_grid,
        show_gizmos: app.panels.layouts.show_gizmos,
        engine: if app.panels.layouts.fit_text { app.versions.text_engine } else { Default::default() },
        clip: app.panels.layouts.clip,
        dim_outside: app.panels.layouts.dim_outside,
        bg: app.panels.layouts.bg,
        zoom: &mut zoom,
        offset: &mut offset,
        fit: &mut fit,
        fit_content_pending: &mut fit_content_pending,
        selected_pane: &mut selected_pane,
        drag: &mut drag,
        fonts: &mut fonts,
        tex_bank: &mut tex_bank,
    };

    let edited = layout_canvas::show_canvas(app, ui, &scene, &mut doc, &mut cfg, |doc_opt| {
        if let Some(d) = doc_opt.as_ref() {
            pending_undo = Some(d.clone());
        }
    });

    // Restore taken fields
    let p = &mut app.panels.layouts;
    p.scene = scene;
    p.doc = doc;
    p.selected_pane = selected_pane;
    p.drag = drag;
    p.fonts = fonts;
    p.tex_bank = tex_bank;
    p.zoom = zoom;
    p.offset = offset;
    p.fit = fit;
    p.fit_content_pending = fit_content_pending;

    if let Some(snapshot) = pending_undo {
        if p.undo_stack.len() >= 80 {
            p.undo_stack.remove(0);
        }
        p.undo_stack.push(snapshot);
        p.redo_stack.clear();
    }
    if prev_sel != p.selected_pane && p.selected_pane.is_some() {
        p.right_tab = RightTab::Inspector;
    }
    if edited {
        p.mark_doc_dirty();
    }

    if !p.scene.warnings.is_empty() {
        egui::Frame::new()
            .fill(Color32::from_rgb(38, 28, 18))
            .inner_margin(egui::Margin::symmetric(8, 3))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(format!("⚠ {}", p.scene.warnings.join(" · ")))
                        .size(11.0)
                        .color(theme::WARN),
                );
            });
    }
}

fn show_panes_table_tab(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let p = &mut app.panels.layouts;
    if p.scene.panes.is_empty() {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("No decoded panes to display."));
        });
        return;
    }

    let doc_ref = p.doc.as_ref();
    let panes = p.scene.panes.clone();
    let mut picked: Option<usize> = None;

    egui::ScrollArea::both()
        .id_salt("panes_table_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("panes_summary_grid")
                .striped(true)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    for h in ["#", "Kind", "Name", "Pos (X, Y)", "Size (W×H)", "Alpha", "Vis", "Content / Part"] {
                        ui.label(egui::RichText::new(h).size(11.5).strong().color(theme::TEXT_DIM));
                    }
                    ui.end_row();

                    for node in &panes {
                        let sel = p.selected_pane == Some(node.index);
                        let props = doc_ref.and_then(|d| layout_edit::read_pane_props(d, node.index));
                        ui.label(theme::faint_label(node.index.to_string()));
                        ui.label(egui::RichText::new(pane_kind_tag(&node.kind)).monospace().color(pane_kind_color(&node.kind)));
                        if ui.selectable_label(sel, &node.name).clicked() {
                            picked = Some(node.index);
                        }
                        if let Some(pr) = props {
                            ui.label(theme::mono(format!("{:.1}, {:.1}", pr.translate[0], pr.translate[1])));
                            ui.label(theme::mono(format!("{:.0}×{:.0}", pr.size[0], pr.size[1])));
                        } else {
                            ui.label(theme::faint_label("—"));
                            ui.label(theme::mono(format!("{:.0}×{:.0}", node.size[0], node.size[1])));
                        }
                        ui.label(theme::mono(node.alpha.to_string()));
                        ui.label(if node.effective_visible { "yes" } else { "no" });
                        let detail = if !node.text_preview.is_empty() {
                            node.text_preview.clone()
                        } else {
                            node.part_name.clone().unwrap_or_default()
                        };
                        ui.label(theme::dim_label(detail));
                        ui.end_row();
                    }
                });
        });

    if let Some(i) = picked {
        p.selected_pane = Some(i);
        p.right_tab = RightTab::Inspector;
        p.center_tab = CenterTab::Canvas;
    }
}

fn show_raw_json_tab(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let p = &mut app.panels.layouts;
    if p.raw_json_dirty {
        let src = p.anim_doc.as_ref().or(p.doc.as_ref());
        p.raw_json_cache = src
            .and_then(|v| serde_json::to_string_pretty(v).ok())
            .unwrap_or_else(|| "{}".into());
        p.raw_json_dirty = false;
    }

    ui.horizontal(|ui| {
        if crate::ui::widgets::btn(ui, "Copy JSON").clicked() {
            ui.ctx().copy_text(p.raw_json_cache.clone());
        }
        ui.label(theme::faint_label(format!("{} lines", p.raw_json_cache.lines().count())));
    });
    ui.add_space(4.0);

    egui::ScrollArea::both()
        .id_salt("layout_raw_json_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut p.raw_json_cache.as_str())
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY),
            );
        });
}

fn show_replace_tab(app: &mut ViewerApp, ui: &mut egui::Ui, item: &Layout) {
    let root = app.dirs.root.clone();
    let proj_path = project_file_path(&root, &item.rel);
    let changes = app.panels.layouts.edited_panes();

    egui::ScrollArea::vertical()
        .id_salt("layout_replace_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::new()
                .fill(theme::BG_PANEL)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.label(egui::RichText::new("In-App Edits -> LayeredFS Mod").size(14.0).strong().color(theme::TEXT));
                    ui.add_space(4.0);
                    ui.label(theme::dim_label(format!(
                        "Edited project path: {}",
                        proj_path.to_string_lossy()
                    )));
                    ui.label(theme::dim_label(format!("Active modifications: {changes}")));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let save_btn = egui::Button::new(egui::RichText::new("Save & Stage to Mod").color(theme::ON_LIGHT).strong())
                            .fill(theme::ACCENT)
                            .corner_radius(4.0);
                        if ui
                            .add_enabled(!app.panels.layouts.tools.job.running, save_btn)
                            .clicked()
                        {
                            LayoutsPanel::save_layout(app);
                        }
                        if ui
                            .add_enabled(!app.panels.layouts.tools.job.running, egui::Button::new("Export Binary & JSON…"))
                            .clicked()
                        {
                            app.panels.layouts.tools.start_export(&root, "layout", &item.rel);
                        }
                    });
                });

            ui.add_space(10.0);

            egui::Frame::new()
                .fill(theme::BG_PANEL)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.label(egui::RichText::new("Replace From External JSON / Binary").size(14.0).strong().color(theme::TEXT));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(theme::dim_label("File:"));
                        ui.add(
                            egui::TextEdit::singleline(&mut app.panels.layouts.tools.import_path)
                                .desired_width(340.0)
                                .hint_text("Path to edited .bflyt.json / .bflyt"),
                        );
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!app.panels.layouts.tools.job.running, egui::Button::new("Preview Replace"))
                            .clicked()
                        {
                            app.panels.layouts.tools.start_replace(&root, "layout", &item.rel, Vec::new(), false);
                        }
                        if ui
                            .add_enabled(!app.panels.layouts.tools.job.running, egui::Button::new("Stage Replace to Mod"))
                            .clicked()
                        {
                            app.panels.layouts.tools.start_replace(&root, "layout", &item.rel, Vec::new(), true);
                        }
                    });
                    ui.add_space(6.0);
                    app.panels.layouts.tools.show_status(ui, &root);
                    if let Some(tex) = &app.panels.layouts.replace_preview {
                        ui.add_space(8.0);
                        let sz = tex.size_vec2();
                        let scale = (420.0 / sz.x.max(1.0)).min(1.0);
                        ui.image((tex.id(), sz * scale));
                    }
                });
        });
}

// ============================================================================
// Right Dock: Pane Inspector & Layout Usage Info
// ============================================================================

fn show_right_dock(app: &mut ViewerApp, ui: &mut egui::Ui) {
    SIDE_DOCK.header(ui, |_| {});
    let choice = icons::segmented(
        ui,
        &[
            ("Inspector", app.panels.layouts.right_tab == RightTab::Inspector, true, "Edit selected pane & material properties"),
            ("Usage & Info", app.panels.layouts.right_tab == RightTab::Info, true, "Where this layout is used, parts, animations & code refs"),
        ],
    );
    if let Some(i) = choice {
        app.panels.layouts.right_tab = if i == 0 { RightTab::Inspector } else { RightTab::Info };
    }
    ui.add_space(6.0);

    egui::ScrollArea::vertical()
        .id_salt("layout_right_dock_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| match app.panels.layouts.right_tab {
            RightTab::Inspector => show_inspector(app, ui),
            RightTab::Info => show_info(app, ui),
        });
}

fn show_inspector(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let arc_dir = app
        .data
        .as_deref()
        .and_then(|d| app.panels.layouts.target_layout_idx.and_then(|i| d.layouts.items.get(i)))
        .map(|l| l.arc_dir.clone())
        .unwrap_or_default();
    if app.data.is_none() {
        return;
    }
    let p = &mut app.panels.layouts;

    if !p.is_target_editable() {
        ui.label(theme::dim_label(
            "Animations play onto their paired target layout. Switch to the target layout via 'Edit target layout ->' to edit panes.",
        ));
        return;
    }

    let Some(pane_idx) = p.selected_pane else {
        ui.label(theme::dim_label("Click a pane on the canvas or in the Panes tree to edit its properties."));
        ui.add_space(8.0);
        show_unsaved_summary(p, ui);
        return;
    };

    let Some(mut props) = p.doc.as_ref().and_then(|d| layout_edit::read_pane_props(d, pane_idx)) else {
        ui.label(theme::dim_label("Pane properties unavailable."));
        return;
    };
    let node_meta = p.scene.panes.get(pane_idx).cloned();
    let tex_list: Vec<String> = p
        .doc
        .as_ref()
        .and_then(|d| d.get("textures")?.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let font_list: Vec<String> = p
        .doc
        .as_ref()
        .and_then(|d| d.get("fonts")?.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();

    // Sync inline name draft on selection switch
    if p.pane_name_for != Some(pane_idx) {
        p.pane_name_draft = props.name.clone();
        p.pane_name_for = Some(pane_idx);
        p.pane_name_err = None;
    }

    // Header: Name + Kind + Revert
    let mut select_parent_req: Option<usize> = None;
    let mut open_part_req: Option<String> = None;
    let mut open_tex_req: Option<String> = None;

    ui.horizontal(|ui| {
        pill_badge(ui, &props.kind, pane_kind_color(&props.kind));
        let name_resp = ui.add_sized(
            [(ui.available_width() - 62.0).max(80.0), 22.0],
            egui::TextEdit::singleline(&mut p.pane_name_draft),
        );
        if (name_resp.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter)))
            && p.pane_name_draft.trim() != props.name
        {
            p.snapshot_undo();
            if let Some(doc) = p.doc.as_mut() {
                match layout_edit::set_name(doc, pane_idx, &p.pane_name_draft) {
                    Ok(()) => {
                        p.pane_name_err = None;
                        p.mark_doc_dirty();
                    }
                    Err(e) => {
                        p.undo_stack.pop();
                        p.pane_name_err = Some(e);
                    }
                }
            }
        }
        let is_changed = p
            .orig_doc
            .as_ref()
            .zip(p.doc.as_ref())
            .is_some_and(|(o, c)| layout_edit::changed_pane_indices(c, o).contains(&pane_idx));
        if ui
            .add_enabled(is_changed, egui::Button::new("Revert").min_size(Vec2::new(50.0, 22.0)))
            .on_hover_text("Restore this pane from original")
            .clicked()
        {
            p.snapshot_undo();
            if let (Some(doc), Some(orig)) = (p.doc.as_mut(), p.orig_doc.as_ref())
                && layout_edit::revert_pane(doc, orig, pane_idx) {
                    p.pane_name_for = None;
                    p.mark_doc_dirty();
                }
        }
    });
    if let Some(err) = &p.pane_name_err {
        ui.colored_label(theme::ERR, err);
    }

    if let Some(parent_idx) = node_meta.as_ref().and_then(|n| n.parent)
        && let Some(parent_node) = p.scene.panes.get(parent_idx) {
            ui.horizontal(|ui| {
                ui.label(theme::faint_label("Parent:"));
                if ui.link(&parent_node.name).clicked() {
                    select_parent_req = Some(parent_idx);
                }
            });
        }

    ui.add_space(4.0);

    // Visibility & Alpha
    egui::CollapsingHeader::new("Visibility & Alpha")
        .default_open(true)
        .show(ui, |ui| {
            let mut vis = (props.flags & 1) != 0;
            let mut inherit_a = (props.flags & 2) != 0;
            if ui.checkbox(&mut vis, "Visible (flags bit 0)").changed() {
                let nf = if vis { props.flags | 1 } else { props.flags & !1 };
                p.apply_edit(true, |d| layout_edit::set_flags(d, pane_idx, nf));
            }
            if ui.checkbox(&mut inherit_a, "Pass Alpha to Children (flags bit 1)").changed() {
                let nf = if inherit_a { props.flags | 2 } else { props.flags & !2 };
                p.apply_edit(true, |d| layout_edit::set_flags(d, pane_idx, nf));
            }
            let mut alpha = props.alpha as i32;
            let r = ui.add(egui::Slider::new(&mut alpha, 0..=255).text("Alpha"));
            if r.drag_started() && !p.prop_dragging {
                p.snapshot_undo();
                p.prop_dragging = true;
            }
            if r.changed() {
                p.apply_edit(false, |d| layout_edit::set_alpha(d, pane_idx, alpha as u8));
            }
            if r.drag_stopped() {
                p.prop_dragging = false;
            }
        });

    // Transform & Anchors
    egui::CollapsingHeader::new("Transform & Anchors")
        .default_open(true)
        .show(ui, |ui| {
            egui::Grid::new("transform_grid")
                .num_columns(4)
                .spacing([6.0, 4.0])
                .show(ui, |ui| {
                    ui.label(theme::faint_label("Pos"));
                    let rx = ui.add(egui::DragValue::new(&mut props.translate[0]).speed(0.5).prefix("X "));
                    let ry = ui.add(egui::DragValue::new(&mut props.translate[1]).speed(0.5).prefix("Y "));
                    let rz = ui.add(egui::DragValue::new(&mut props.translate[2]).speed(0.5).prefix("Z "));
                    ui.end_row();
                    handle_drag_edit(p, &[&rx, &ry, &rz]);
                    if rx.changed() || ry.changed() || rz.changed() {
                        let t = props.translate;
                        let snap = !rx.dragged() && !ry.dragged() && !rz.dragged() && !p.prop_dragging;
                        p.apply_edit(snap, |d| layout_edit::set_translate(d, pane_idx, t));
                    }

                    ui.label(theme::faint_label("Size"));
                    let sw = ui.add(egui::DragValue::new(&mut props.size[0]).speed(0.5).range(0.0..=4096.0).prefix("W "));
                    let sh = ui.add(egui::DragValue::new(&mut props.size[1]).speed(0.5).range(0.0..=4096.0).prefix("H "));
                    ui.label("");
                    ui.end_row();
                    if sw.drag_started() || sh.drag_started() {
                        p.snapshot_undo();
                        p.prop_dragging = true;
                    }
                    if sw.changed() || sh.changed() {
                        let sz = props.size;
                        p.apply_edit(!p.prop_dragging, |d| layout_edit::set_size(d, pane_idx, sz));
                    }
                    if sw.drag_stopped() || sh.drag_stopped() {
                        p.prop_dragging = false;
                    }

                    ui.label(theme::faint_label("Rot"));
                    let rrx = ui.add(egui::DragValue::new(&mut props.rotate[0]).speed(0.5).suffix("°"));
                    let rry = ui.add(egui::DragValue::new(&mut props.rotate[1]).speed(0.5).suffix("°"));
                    let rrz = ui.add(egui::DragValue::new(&mut props.rotate[2]).speed(0.5).suffix("°"));
                    ui.end_row();
                    if rrx.drag_started() || rry.drag_started() || rrz.drag_started() {
                        p.snapshot_undo();
                        p.prop_dragging = true;
                    }
                    if rrx.changed() || rry.changed() || rrz.changed() {
                        let rot = props.rotate;
                        p.apply_edit(!p.prop_dragging, |d| layout_edit::set_rotate(d, pane_idx, rot));
                    }
                    if rrx.drag_stopped() || rry.drag_stopped() || rrz.drag_stopped() {
                        p.prop_dragging = false;
                    }

                    ui.label(theme::faint_label("Scale"));
                    let sx = ui.add(egui::DragValue::new(&mut props.scale[0]).speed(0.02).prefix("X "));
                    let sy = ui.add(egui::DragValue::new(&mut props.scale[1]).speed(0.02).prefix("Y "));
                    ui.horizontal(|ui| {
                        if icons::icon_button_sized(
                            ui,
                            Icon::FlipH,
                            Vec2::new(22.0, 20.0),
                            false,
                            true,
                            None,
                            "Flip Horizontal",
                        )
                        .clicked()
                        {
                            let s = [-props.scale[0], props.scale[1]];
                            p.apply_edit(true, |d| layout_edit::set_scale(d, pane_idx, s));
                        }
                        if icons::icon_button_sized(
                            ui,
                            Icon::FlipV,
                            Vec2::new(22.0, 20.0),
                            false,
                            true,
                            None,
                            "Flip Vertical",
                        )
                        .clicked()
                        {
                            let s = [props.scale[0], -props.scale[1]];
                            p.apply_edit(true, |d| layout_edit::set_scale(d, pane_idx, s));
                        }
                    });
                    ui.end_row();
                    if sx.drag_started() || sy.drag_started() {
                        p.snapshot_undo();
                        p.prop_dragging = true;
                    }
                    if sx.changed() || sy.changed() {
                        let sc = props.scale;
                        p.apply_edit(!p.prop_dragging, |d| layout_edit::set_scale(d, pane_idx, sc));
                    }
                    if sx.drag_stopped() || sy.drag_stopped() {
                        p.prop_dragging = false;
                    }
                });

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(theme::faint_label("Own Anchor"));
                    if let Some(new_low) = anchor_grid_3x3(ui, "own_anchor", props.base_pos & 0x0F) {
                        let bp = (props.base_pos & 0xF0) | new_low;
                        p.apply_edit(true, |d| layout_edit::set_base_pos(d, pane_idx, bp));
                    }
                });
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.label(theme::faint_label("Parent Anchor"));
                    if let Some(new_hi) = anchor_grid_3x3(ui, "parent_anchor", (props.base_pos >> 4) & 0x0F) {
                        let bp = (props.base_pos & 0x0F) | (new_hi << 4);
                        p.apply_edit(true, |d| layout_edit::set_base_pos(d, pane_idx, bp));
                    }
                });
            });
        });

    // Vertex Colors (pic1 / wnd1)
    if let Some(mut cols) = props.vtx_colors {
        egui::CollapsingHeader::new("Corner Vertex Colors")
            .default_open(true)
            .show(ui, |ui| {
                let mut changed = false;
                egui::Grid::new("vtx_colors_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(theme::faint_label("TL"));
                        changed |= ui.color_edit_button_srgba(&mut cols[0]).changed();
                    });
                    ui.horizontal(|ui| {
                        ui.label(theme::faint_label("TR"));
                        changed |= ui.color_edit_button_srgba(&mut cols[1]).changed();
                    });
                    ui.end_row();
                    ui.horizontal(|ui| {
                        ui.label(theme::faint_label("BL"));
                        changed |= ui.color_edit_button_srgba(&mut cols[2]).changed();
                    });
                    ui.horizontal(|ui| {
                        ui.label(theme::faint_label("BR"));
                        changed |= ui.color_edit_button_srgba(&mut cols[3]).changed();
                    });
                    ui.end_row();
                });
                if crate::ui::widgets::btn_small(ui, "Copy TL to All 4 Corners").clicked() {
                    cols = [cols[0]; 4];
                    changed = true;
                }
                if changed {
                    p.apply_edit(true, |d| layout_edit::set_vtx_colors(d, pane_idx, cols));
                }
            });
    }

    // Text properties (txt1)
    if let Some(mut text) = props.txt_text.clone() {
        egui::CollapsingHeader::new("Text Content & Style")
            .default_open(true)
            .show(ui, |ui| {
                let text_edit = egui::TextEdit::multiline(&mut text)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY);
                if ui.add(text_edit).changed() {
                    p.snapshot_undo();
                    if let Some(doc) = p.doc.as_mut() {
                        if layout_edit::set_txt_text(doc, pane_idx, &text).is_ok() {
                            p.mark_doc_dirty();
                        } else {
                            p.undo_stack.pop();
                        }
                    }
                }
                let font_name = font_list
                    .get(props.txt_font_idx as usize)
                    .map(String::as_str)
                    .unwrap_or("default");
                ui.label(theme::faint_label(format!(
                    "Font: {font_name}  ·  Buffer: {} chars{}",
                    props.txt_capacity_chars,
                    if props.txt_id.is_empty() { String::new() } else { format!(" · ID: {}", props.txt_id) }
                )));

                let mut fs = props.txt_font_size;
                let mut cs = props.txt_char_space;
                let mut ls = props.txt_line_space;
                let mut tc = props.txt_top;
                let mut bc = props.txt_bottom;
                let mut style_changed = false;

                ui.horizontal(|ui| {
                    ui.label(theme::faint_label("Size"));
                    style_changed |= ui.add(egui::DragValue::new(&mut fs[0]).speed(0.5).range(1.0..=256.0).prefix("W ")).changed();
                    style_changed |= ui.add(egui::DragValue::new(&mut fs[1]).speed(0.5).range(1.0..=256.0).prefix("H ")).changed();
                });
                ui.horizontal(|ui| {
                    ui.label(theme::faint_label("Spacing"));
                    style_changed |= ui.add(egui::DragValue::new(&mut cs).speed(0.25).prefix("Char ")).changed();
                    style_changed |= ui.add(egui::DragValue::new(&mut ls).speed(0.25).prefix("Line ")).changed();
                });
                ui.horizontal(|ui| {
                    ui.label(theme::faint_label("Top"));
                    style_changed |= ui.color_edit_button_srgba(&mut tc).changed();
                    ui.label(theme::faint_label("Bottom"));
                    style_changed |= ui.color_edit_button_srgba(&mut bc).changed();
                });

                let mut pa = props.txt_pos_align;
                let mut la = props.txt_line_align;
                let h_pos = pa & 3;
                let v_pos = (pa >> 2) & 3;
                ui.horizontal(|ui| {
                    ui.label(theme::faint_label("Align"));
                    if let Some(c) = icons::segmented_icons(
                        ui,
                        &[
                            (Some(Icon::AlignLeft), None, h_pos == 1, true, "Align left"),
                            (Some(Icon::AlignCenterH), None, h_pos == 0, true, "Center horizontally"),
                            (Some(Icon::AlignRight), None, h_pos == 2, true, "Align right"),
                        ],
                    ) {
                        let val = [1u8, 0, 2][c];
                        pa = (pa & !3) | val;
                        style_changed = true;
                    }
                    icons::vsep(ui);
                    if let Some(c) = icons::segmented_icons(
                        ui,
                        &[
                            (Some(Icon::AlignTop), None, v_pos == 1, true, "Align top"),
                            (Some(Icon::AlignCenterV), None, v_pos == 0, true, "Center vertically"),
                            (Some(Icon::AlignBottom), None, v_pos == 2, true, "Align bottom"),
                        ],
                    ) {
                        let val = [1u8, 0, 2][c];
                        pa = (pa & !12) | (val << 2);
                        style_changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(theme::faint_label("Line"));
                    if let Some(c) = icons::segmented_icons(
                        ui,
                        &[
                            (None, Some("Auto"), la == 0, true, "Follow horizontal alignment"),
                            (Some(Icon::TextAlignLeft), None, la == 1, true, "Align lines left"),
                            (Some(Icon::TextAlignCenter), None, la == 2, true, "Center lines"),
                            (Some(Icon::TextAlignRight), None, la == 3, true, "Align lines right"),
                        ],
                    ) {
                        la = c as u8;
                        style_changed = true;
                    }
                });
                if style_changed {
                    p.apply_edit(true, |d| layout_edit::set_txt_style(d, pane_idx, fs, cs, ls, tc, bc, pa, la));
                }

                ui.horizontal(|ui| {
                    ui.label(theme::faint_label("Autofit"));
                    let cur_tag = props.user_data.as_str();
                    let cur_label = match cur_tag {
                        "" => "None",
                        "fit" => "fit (1-line)",
                        "fim" => "fim (multi-line)",
                        "fl1" => "fl1 (narrow L1)",
                        "fl2" => "fl2 (narrow L2)",
                        "fl3" => "fl3 (narrow L3)",
                        "fl4" => "fl4 (narrow L4)",
                        other => other,
                    };
                    egui::ComboBox::from_id_salt("txt_autofit_combo")
                        .selected_text(cur_label)
                        .width(140.0)
                        .show_ui(ui, |ui| {
                            for (tag, label) in [
                                ("", "None"),
                                ("fit", "fit (1-line)"),
                                ("fim", "fim (multi-line)"),
                                ("fl1", "fl1 (narrow L1)"),
                                ("fl2", "fl2 (narrow L2)"),
                                ("fl3", "fl3 (narrow L3)"),
                                ("fl4", "fl4 (narrow L4)"),
                            ] {
                                if ui.selectable_label(cur_tag == tag, label).clicked() && cur_tag != tag {
                                    p.apply_edit(true, |d| layout_edit::set_user_data(d, pane_idx, tag));
                                }
                            }
                        });
                });
            });
    }

    // Window parameters (wnd1)
    if let (Some(mut inf), Some(mut fsz), Some(mut wf)) = (props.wnd_inflate, props.wnd_frame_size, props.wnd_flags) {
        egui::CollapsingHeader::new("Window & Frames")
            .default_open(true)
            .show(ui, |ui| {
                let mut changed = false;
                let mode_idx = (wf >> 2) & 3;
                let mode_names = ["Around (standard)", "Horizontal", "Horizontal (no content)"];
                ui.horizontal(|ui| {
                    ui.label(theme::faint_label("Mode"));
                    egui::ComboBox::from_id_salt("wnd_mode_combo")
                        .selected_text(*mode_names.get(mode_idx as usize).unwrap_or(&"Custom"))
                        .show_ui(ui, |ui| {
                            for (i, lbl) in mode_names.iter().enumerate() {
                                if ui.selectable_label(mode_idx as usize == i, *lbl).clicked() {
                                    wf = (wf & !0x0C) | ((i as u8) << 2);
                                    changed = true;
                                }
                            }
                        });
                });
                let mut skip_c = (wf & 0x10) != 0;
                if ui.checkbox(&mut skip_c, "Skip drawing center content").changed() {
                    wf = if skip_c { wf | 0x10 } else { wf & !0x10 };
                    changed = true;
                }
                let mut use_vtx = (wf & 0x02) != 0;
                if ui.checkbox(&mut use_vtx, "Apply vertex colors to frames").changed() {
                    wf = if use_vtx { wf | 0x02 } else { wf & !0x02 };
                    changed = true;
                }

                ui.label(theme::faint_label("Frame Sizes (L / R / T / B)"));
                ui.horizontal(|ui| {
                    for v in &mut fsz {
                        changed |= ui.add(egui::DragValue::new(v).speed(1)).changed();
                    }
                });
                ui.label(theme::faint_label("Content Inflate (L / R / T / B)"));
                ui.horizontal(|ui| {
                    for v in &mut inf {
                        changed |= ui.add(egui::DragValue::new(v).speed(1)).changed();
                    }
                });
                if changed {
                    p.apply_edit(true, |d| layout_edit::set_wnd_params(d, pane_idx, inf, fsz, wf));
                }
            });
    }

    // Part embedding (prt1)
    if let Some(mut mag) = props.prt_mag {
        egui::CollapsingHeader::new("Embedded Part (prt1)")
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(theme::faint_label("Part:"));
                    ui.label(theme::mono(&props.prt_name));
                    if !props.prt_name.is_empty() && ui.link("Open Part Layout ->").clicked() {
                        open_part_req = Some(props.prt_name.clone());
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(theme::faint_label("Magnification"));
                    let mx = ui.add(egui::DragValue::new(&mut mag[0]).speed(0.02).prefix("X "));
                    let my = ui.add(egui::DragValue::new(&mut mag[1]).speed(0.02).prefix("Y "));
                    if mx.changed() || my.changed() {
                        p.apply_edit(true, |d| layout_edit::set_prt_mag(d, pane_idx, mag));
                    }
                });
            });
    }

    // Material (pic1 / txt1 / wnd1)
    if let Some(mat_idx) = props.mat_index {
        egui::CollapsingHeader::new(format!("Material: {}", props.mat_name))
            .default_open(true)
            .show(ui, |ui| {
                let mut black = props.mat_black;
                let mut white = props.mat_white;
                let mut c_changed = false;
                ui.horizontal(|ui| {
                    ui.label(theme::faint_label("Black Ramp"));
                    c_changed |= ui.color_edit_button_srgba(&mut black).changed();
                    ui.label(theme::faint_label("White Ramp"));
                    c_changed |= ui.color_edit_button_srgba(&mut white).changed();
                });
                if c_changed {
                    p.apply_edit(true, |d| layout_edit::set_material_colors(d, mat_idx, black, white));
                }

                if props.mat_has_tex && !tex_list.is_empty() {
                    let cur_tex_idx = props.tex_index.unwrap_or(0) as usize;
                    let cur_name = tex_list.get(cur_tex_idx).map(String::as_str).unwrap_or("(none)");
                    ui.horizontal(|ui| {
                        ui.label(theme::faint_label("Texture"));
                        egui::ComboBox::from_id_salt("mat_tex_combo")
                            .selected_text(cur_name)
                            .width(150.0)
                            .show_ui(ui, |ui| {
                                for (ti, tname) in tex_list.iter().enumerate() {
                                    if ui.selectable_label(cur_tex_idx == ti, tname).clicked() {
                                        p.apply_edit(true, |d| layout_edit::set_material_texture(d, mat_idx, ti as u16));
                                    }
                                }
                            });
                        if ui.link("Inspect").on_hover_text("Open texture in Textures panel").clicked() {
                            open_tex_req = Some(cur_name.trim_end_matches(".bflim").to_string());
                        }
                    });
                }
            });
    }

    ui.add_space(6.0);
    show_unsaved_summary(p, ui);

    // Handle cross-links cleanly outside borrows
    if let Some(pi) = select_parent_req {
        p.selected_pane = Some(pi);
    }
    if let Some(part_name) = open_part_req
        && let Some(data) = app.data.as_deref()
            && let Some(target_idx) = data.layouts.find_part(&arc_dir, &part_name) {
                select_index(data, &app.dirs.root, &mut app.panels.layouts, target_idx);
            }
    if let Some(tex_stem) = open_tex_req {
        app.open_textures(&tex_stem, None);
    }
}

fn handle_drag_edit(p: &mut LayoutsPanel, resps: &[&egui::Response]) {
    if resps.iter().any(|r| r.drag_started()) && !p.prop_dragging {
        p.snapshot_undo();
        p.prop_dragging = true;
    }
    if resps.iter().any(|r| r.drag_stopped()) {
        p.prop_dragging = false;
    }
}

fn anchor_grid_3x3(ui: &mut egui::Ui, id: &str, current: u8) -> Option<u8> {
    let mut picked: Option<u8> = None;
    let h = current & 3;
    let v = (current >> 2) & 3;
    // NW4C: h (1=L, 0=C, 2=R), v (1=T, 0=C, 2=B)
    let h_vals = [1u8, 0u8, 2u8];
    let v_vals = [1u8, 0u8, 2u8];
    let names = [
        ["Top-Left", "Top-Center", "Top-Right"],
        ["Middle-Left", "Center", "Middle-Right"],
        ["Bottom-Left", "Bottom-Center", "Bottom-Right"],
    ];

    let (box_rect, _) = ui.allocate_exact_size(Vec2::splat(72.0), egui::Sense::hover());
    let inner = box_rect.shrink(13.0);
    if ui.is_rect_visible(box_rect) {
        let p = ui.painter();
        p.rect_filled(box_rect, 5.0, theme::BG_INPUT);
        p.rect_stroke(box_rect, 5.0, Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
        p.rect_stroke(inner, 2.0, Stroke::new(1.0, theme::BORDER_LIGHT), egui::StrokeKind::Inside);
        let guide = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 28));
        p.line_segment([inner.center_top(), inner.center_bottom()], guide);
        p.line_segment([inner.left_center(), inner.right_center()], guide);
    }

    let xs = [inner.left(), inner.center().x, inner.right()];
    let ys = [inner.top(), inner.center().y, inner.bottom()];
    let mut current_name = "Custom";

    for (ri, &vv) in v_vals.iter().enumerate() {
        for (ci, &hv) in h_vals.iter().enumerate() {
            let pt = Pos2::new(xs[ci], ys[ri]);
            let hit_rect = Rect::from_center_size(pt, Vec2::splat(22.0));
            let resp = ui.interact(hit_rect, ui.make_persistent_id((id, ri, ci)), egui::Sense::click());
            let active = h == hv && v == vv;
            if active {
                current_name = names[ri][ci];
            }
            if ui.is_rect_visible(hit_rect) {
                let p = ui.painter();
                if active {
                    let tick = Stroke::new(
                        1.5,
                        Color32::from_rgba_unmultiplied(theme::ACCENT.r(), theme::ACCENT.g(), theme::ACCENT.b(), 150),
                    );
                    p.line_segment([Pos2::new(pt.x - 7.0, pt.y), Pos2::new(pt.x + 7.0, pt.y)], tick);
                    p.line_segment([Pos2::new(pt.x, pt.y - 7.0), Pos2::new(pt.x, pt.y + 7.0)], tick);
                    p.rect_filled(
                        Rect::from_center_size(pt, Vec2::splat(13.0)),
                        3.5,
                        Color32::from_rgba_unmultiplied(theme::ACCENT.r(), theme::ACCENT.g(), theme::ACCENT.b(), 56),
                    );
                    p.rect_filled(Rect::from_center_size(pt, Vec2::splat(7.5)), 2.0, theme::ACCENT);
                } else {
                    if resp.hovered() {
                        p.rect_stroke(
                            Rect::from_center_size(pt, Vec2::splat(11.0)),
                            3.0,
                            Stroke::new(1.0, theme::TEXT_DIM),
                            egui::StrokeKind::Middle,
                        );
                    }
                    p.rect_filled(
                        Rect::from_center_size(pt, Vec2::splat(5.0)),
                        1.5,
                        if resp.hovered() { theme::TEXT } else { theme::TEXT_FAINT },
                    );
                }
            }
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.on_hover_text(names[ri][ci]).clicked() {
                picked = Some((vv << 2) | hv);
            }
        }
    }
    ui.label(egui::RichText::new(current_name).size(10.5).color(theme::TEXT_DIM));
    picked
}

fn show_unsaved_summary(p: &mut LayoutsPanel, ui: &mut egui::Ui) {
    let (changed_panes, mat_diff) = {
        let (Some(cur), Some(orig)) = (p.doc.as_ref(), p.orig_doc.as_ref()) else { return };
        (
            layout_edit::changed_pane_indices(cur, orig),
            layout_edit::materials_changed(cur, orig),
        )
    };
    if changed_panes.is_empty() && !mat_diff {
        return;
    }

    let mut jump: Option<usize> = None;
    let mut revert_all = false;
    let selected_pane = p.selected_pane;
    let pane_names: Vec<(usize, String)> = changed_panes
        .iter()
        .map(|&idx| {
            let name = p
                .scene
                .panes
                .get(idx)
                .map(|n| n.name.clone())
                .unwrap_or_else(|| "pane".into());
            (idx, name)
        })
        .collect();

    egui::CollapsingHeader::new(format!("Unsaved Changes ({})", changed_panes.len() + usize::from(mat_diff)))
        .default_open(true)
        .show(ui, |ui| {
            for (idx, name) in &pane_names {
                if ui.selectable_label(selected_pane == Some(*idx), format!("* {name} (#{idx})")).clicked() {
                    jump = Some(*idx);
                }
            }
            if mat_diff {
                ui.label(theme::dim_label("* Modified materials (colors / textures)"));
            }
            if crate::ui::widgets::btn_danger_small(ui, "Revert All Changes").clicked() {
                revert_all = true;
            }
        });

    if revert_all
        && let Some(orig) = p.orig_doc.clone() {
            p.snapshot_undo();
            p.doc = Some(orig);
            p.mark_doc_dirty();
        }
    if let Some(j) = jump {
        p.selected_pane = Some(j);
    }
}

fn show_info(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let mut jump_layout: Option<String> = None;
    let mut jump_part: Option<String> = None;
    let mut jump_code: Option<String> = None;
    let mut jump_tex: Option<String> = None;
    let mut jump_area: Option<String> = None;
    let mut item_arc_dir = String::new();

    if let Some(data) = app.data.as_deref() {
        let p = &mut app.panels.layouts;
        let Some(idx) = p.selected else { return };
        let Some(item) = data.layouts.items.get(idx).cloned() else { return };
        item_arc_dir = item.arc_dir.clone();
        let mut play_anim_req: Option<String> = None;

        egui::CollapsingHeader::new("Overview & RomFS Location")
            .default_open(true)
            .show(ui, |ui| {
                let mut rows = vec![
                    ("Name", item.display_name.clone()),
                    ("Stem", item.stem.clone()),
                    ("Group", item.group.clone()),
                    ("Category", item.category.clone()),
                    ("Kind / Mode", format!("{} / {}", item.kind, item.mode)),
                    ("Canvas", format!("{:.0} × {:.0}", item.info.width, item.info.height)),
                    ("Panes", item.info.pane_count.to_string()),
                ];
                if !item.info.pack_file.is_empty() {
                    rows.push(("Archive", item.info.pack_file.clone()));
                }
                if !item.info.arc_member.is_empty() {
                    rows.push(("Member", item.info.arc_member.clone()));
                }
                kv_grid(ui, "layout_overview_kv", &rows);
            });

        if let Some(area) = &item.area {
            egui::CollapsingHeader::new("Linked Game Area")
                .default_open(true)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(theme::mono(area));
                        if ui.link("Open in Level Editor ->").clicked() {
                            jump_area = Some(area.clone());
                        }
                    });
                });
        }

        if !item.info.used_by.is_empty() {
            egui::CollapsingHeader::new(format!("Used By Parent Layouts ({})", item.info.used_by.len()))
                .default_open(true)
                .show(ui, |ui| {
                    for parent_rel in &item.info.used_by {
                        let lbl = data
                            .layouts
                            .index_of_rel(parent_rel)
                            .map(|i| {
                                let pl = &data.layouts.items[i];
                                format!("{}  ({})", pl.display_name, pl.stem)
                            })
                            .unwrap_or_else(|| parent_rel.clone());
                        if ui.link(lbl).clicked() {
                            jump_layout = Some(parent_rel.clone());
                        }
                    }
                });
        }

        if !item.info.uses_parts.is_empty() {
            egui::CollapsingHeader::new(format!("Embedded Parts ({})", item.info.uses_parts.len()))
                .default_open(true)
                .show(ui, |ui| {
                    for part in &item.info.uses_parts {
                        if ui.link(part).clicked() {
                            jump_part = Some(part.clone());
                        }
                    }
                });
        }

        if !item.info.animations.is_empty() {
            egui::CollapsingHeader::new(format!("Paired Animations ({})", item.info.animations.len()))
                .default_open(true)
                .show(ui, |ui| {
                    for anim_rel in &item.info.animations {
                        let lbl = data
                            .layouts
                            .index_of_rel(anim_rel)
                            .map(|i| {
                                let al = &data.layouts.items[i];
                                format!("{}  ({})", al.display_name, al.stem)
                            })
                            .unwrap_or_else(|| anim_rel.clone());
                        ui.horizontal(|ui| {
                            if icons::icon_button_sized(
                                ui,
                                Icon::Play,
                                Vec2::new(22.0, 20.0),
                                false,
                                true,
                                None,
                                "Play on current canvas",
                            )
                            .clicked()
                            {
                                play_anim_req = Some(anim_rel.clone());
                            }
                            if ui.link(lbl).clicked() {
                                jump_layout = Some(anim_rel.clone());
                            }
                        });
                    }
                });
        }

        if !item.info.code_refs.is_empty() {
            egui::CollapsingHeader::new(format!("Code References ({})", item.info.code_refs.len()))
                .default_open(true)
                .show(ui, |ui| {
                    for cref in &item.info.code_refs {
                        if ui.link(&cref.func).clicked() {
                            jump_code = Some(cref.func.clone());
                        }
                        if !cref.summary.is_empty() {
                            ui.label(theme::faint_label(&cref.summary));
                        }
                    }
                });
        }

        if !item.info.also_in.is_empty() {
            egui::CollapsingHeader::new(format!("Also Present In ({})", item.info.also_in.len()))
                .default_open(false)
                .show(ui, |ui| {
                    for other_rel in &item.info.also_in {
                        if ui.link(other_rel).clicked() {
                            jump_layout = Some(other_rel.clone());
                        }
                    }
                });
        }

        // Textures & Fonts used inside the loaded doc
        if let Some(doc) = &p.doc {
            let texs: Vec<String> = doc
                .get("textures")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            if !texs.is_empty() {
                egui::CollapsingHeader::new(format!("Textures Referenced ({})", texs.len()))
                    .default_open(false)
                    .show(ui, |ui| {
                        for t in texs {
                            let clean = t.trim_end_matches(".bflim").to_string();
                            if ui.link(&t).clicked() {
                                jump_tex = Some(clean);
                            }
                        }
                    });
            }

            let fonts: Vec<String> = doc
                .get("fonts")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            if !fonts.is_empty() {
                egui::CollapsingHeader::new(format!("Fonts Referenced ({})", fonts.len()))
                    .default_open(false)
                    .show(ui, |ui| {
                        for f in fonts {
                            ui.label(theme::mono(f));
                        }
                    });
            }
        }

        if !item.info.sample_text.is_empty() {
            egui::CollapsingHeader::new("Embedded Sample Text")
                .default_open(false)
                .show(ui, |ui| {
                    let unique: BTreeMap<&str, ()> = item.info.sample_text.iter().map(|s| (s.as_str(), ())).collect();
                    for s in unique.keys() {
                        ui.label(theme::dim_label(*s));
                    }
                });
        }

        if let Some(arel) = play_anim_req {
            load_anim_clip(data, p, Some(&arel));
            rebuild_scene(data, p);
        }
    }

    if let Some(rel) = jump_layout {
        app.open_layout(&rel);
    } else if let Some(part) = jump_part {
        if let Some(data) = app.data.as_deref()
            && let Some(pidx) = data.layouts.find_part(&item_arc_dir, &part) {
                select_index(data, &app.dirs.root, &mut app.panels.layouts, pidx);
            }
    } else if let Some(func) = jump_code {
        app.open_code(&func);
    } else if let Some(tex) = jump_tex {
        app.open_textures(&tex, None);
    } else if let Some(area) = jump_area {
        app.panels.editor.request(&app.dirs.root, &area);
        app.go(crate::app::Section::Editor);
    }
}
