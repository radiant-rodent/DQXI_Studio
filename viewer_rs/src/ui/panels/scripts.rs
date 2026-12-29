//! DQXI Studio - Squirrel script editor.
//!
//! Shows the 769 script packs as a tree (category -> area/event), opens either
//! the readable `.nut` source or the annotated disassembly listing, and builds
//! the edited text back into `script.cnut` with `dqxi_formats::script_build` (the port of `tools/script_build.py`).
//!
//! The right side lists the script's functions/events, the native engine calls
//! it makes (name + summary), and who calls the selected function.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};

use eframe::egui;
use serde::Deserialize;

use crate::app::ViewerApp;
use crate::data::scripts::{local_callers, AreaMeta, FuncMeta};
use crate::theme;
use crate::ui::code_symbols::NutSymbols;
use crate::ui::code_view::{self, CodeView, Marker, Nav, Target};
use crate::ui::Lang;
use crate::utils::{human_count, human_size};

const LIST_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::left("script_list", "Scripts", crate::ui::icons::Icon::Tree);
const OUTLINE_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::right("script_side", "Outline", crate::ui::icons::Icon::Tree);

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum Mode {
    #[default]
    Source,
    Assembly,
}

impl Mode {
    fn tier(self) -> &'static str {
        match self {
            Mode::Source => "source",
            Mode::Assembly => "asm",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum SideTab {
    #[default]
    Functions,
    Natives,
}

#[derive(Default)]
struct Buffer {
    text: String,
    loaded: String,
    path: Option<PathBuf>,
    /// Set when the readable source does not exist for this pack.
    unavailable: Option<String>,
}

impl Buffer {
    fn open(&mut self, path: Option<PathBuf>, text: Option<String>, missing: Option<String>) {
        self.path = path;
        self.text = text.unwrap_or_default();
        self.loaded = self.text.clone();
        self.unavailable = missing;
    }

    fn dirty(&self) -> bool {
        self.text != self.loaded
    }

    fn revert(&mut self) {
        self.text = self.loaded.clone();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Compile,
    Save,
}

#[derive(Default, Deserialize)]
struct ToolResult {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    errors: Vec<String>,
    #[serde(default)]
    tier: String,
    #[serde(default)]
    bytes: usize,
    #[serde(default)]
    reused: usize,
    #[serde(default)]
    compiled: usize,
    #[serde(default)]
    functions: usize,
    #[serde(default)]
    pack: String,
    #[serde(default)]
    member: String,
    #[serde(default)]
    mod_file: String,
    #[serde(default)]
    size: usize,
    #[serde(default)]
    #[allow(dead_code)]
    sha256: String,
}

enum Job {
    Built(ToolResult, JobKind),
    Failed(String),
}

#[derive(Default)]
pub struct ScriptsPanel {
    pub query: String,
    dirty: bool,
    list: Vec<usize>,
    selected: Option<usize>,
    /// Index whose files are currently in the buffers.
    loaded_index: Option<usize>,
    mode: Mode,
    source: Buffer,
    asm: Buffer,
    errors: Vec<String>,
    status: String,
    status_bad: bool,
    job: Option<Receiver<Job>>,
    side_tab: SideTab,
    func_index: Option<usize>,
    native_index: Option<usize>,
    find: String,
    /// 1-based line the editor caret should move to.
    jump_to: Option<usize>,
    /// Scroll the editor to this 1-based line on the next frame.
    scroll_to: Option<usize>,
    /// Area/line requested by a cross-reference click.
    pending_open: Option<(String, usize)>,
    /// Area requested by global search / `DQXI_START_QUERY`.
    pending_select: Option<String>,
    pub request: Option<String>,
    group_meta_missing: bool,
    /// (area, mode, line) visited before, for Back / Forward
    back: Vec<(String, Mode, usize)>,
    forward: Vec<(String, Mode, usize)>,
    caret: Option<(usize, usize)>,
    /// open the find bar with this text on the next frame
    pending_find: Option<String>,
    /// Alt+F7 in the editor: show this function/native in the Callers tab
    pending_callers: Option<String>,
    /// Explicit symbol being inspected in Callers (works for natives & cross-pack fns too)
    callers_symbol: Option<String>,
    /// Expanded category folders in the left Scripts sidebar
    expanded_cats: std::collections::HashSet<String>,
    cats_initialized: bool,
}

impl ScriptsPanel {
    pub fn new() -> Self {
        Self {
            dirty: true,
            ..Default::default()
        }
    }

    pub fn request(&mut self, query: &str) {
        self.request = Some(query.to_string());
        self.dirty = true;
    }

    pub fn open_at(&mut self, area: &str, line: usize, symbol: &str) {
        self.query = area.to_string();
        self.pending_select = Some(area.to_string());
        self.pending_open = (line > 0).then(|| (area.to_string(), line));
        if !symbol.is_empty() {
            self.find = symbol.to_string();
            self.pending_find = Some(symbol.to_string());
        }
        self.loaded_index = None;
        self.dirty = true;
    }

    pub fn reset(&mut self) {
        self.query.clear();
        self.dirty = true;
    }

    fn buffer(&self) -> &Buffer {
        match self.mode {
            Mode::Source => &self.source,
            Mode::Assembly => &self.asm,
        }
    }

    fn buffer_mut(&mut self) -> &mut Buffer {
        match self.mode {
            Mode::Source => &mut self.source,
            Mode::Assembly => &mut self.asm,
        }
    }

    fn area(&self, app: &ViewerApp) -> Option<String> {
        let index = self.selected?;
        app.data()?.scripts.items.get(index).map(|s| s.area.clone())
    }
}

// ---------------------------------------------------------------------------
// loading
// ---------------------------------------------------------------------------

fn load_selection(app: &mut ViewerApp) {
    let Some(index) = app.panels.scripts.selected else { return };
    let Some(script) = app.data().and_then(|d| d.scripts.items.get(index)).cloned() else {
        return;
    };
    let source_path = script.source_path();
    let asm_path = Some(script.path.clone());
    let (source_text, source_missing) = match &source_path {
        Some(path) => (
            app.data.as_deref_mut().map(|d| d.scripts.text(path)),
            None,
        ),
        None => (
            None,
            Some("no script.decompiled.nut - run: dqxi decompile-scripts --all".to_string()),
        ),
    };
    let asm_text = app
        .data
        .as_deref_mut()
        .map(|d| d.scripts.text(&script.path));

    let panel = &mut app.panels.scripts;
    panel.source.open(source_path, source_text, source_missing);
    panel.asm.open(asm_path, asm_text, None);
    panel.loaded_index = Some(index);
    panel.errors.clear();
    panel.status.clear();
    panel.status_bad = false;
    panel.func_index = None;
    panel.native_index = None;
    panel.callers_symbol = None;
    panel.jump_to = None;
    panel.scroll_to = None;
    if let Some((area, line)) = panel.pending_open.take()
        && area == script.area {
            panel.jump_to = Some(line);
            panel.scroll_to = Some(line);
        }
}

// ---------------------------------------------------------------------------
// background build
// ---------------------------------------------------------------------------

fn start_job(app: &mut ViewerApp, kind: JobKind) {
    if app.panels.scripts.job.is_some() {
        return;
    }
    let Some(area) = app.panels.scripts.area(app) else { return };
    let tier = app.panels.scripts.mode.tier();
    let text = app.panels.scripts.buffer().text.clone();
    if text.is_empty() {
        app.panels.scripts.status = "nothing to build".into();
        app.panels.scripts.status_bad = true;
        return;
    }
    let root = app.dirs.root.clone();
    let edit_dir = root.join("build").join("script_edits").join(&area);
    if let Err(err) = std::fs::create_dir_all(&edit_dir) {
        app.panels.scripts.status = format!("cannot create {}: {err}", edit_dir.display());
        app.panels.scripts.status_bad = true;
        return;
    }
    let src = edit_dir.join("edit.nut");
    if let Err(err) = std::fs::write(&src, &text) {
        app.panels.scripts.status = format!("cannot write {}: {err}", src.display());
        app.panels.scripts.status_bad = true;
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    app.panels.scripts.job = Some(rx);
    app.panels.scripts.status = match kind {
        JobKind::Compile => "compiling\u{2026}".to_string(),
        JobKind::Save => "compiling and staging the pack\u{2026}".to_string(),
    };
    app.panels.scripts.status_bad = false;
    app.panels.scripts.errors.clear();

    std::thread::spawn(move || {
        // in-process `script_build compile|pack --json` (RP3e), same JSON line as the Python tool printed
        let stdout = dqxi_formats::script_build::editor_build(&root, &src, &area, tier, kind == JobKind::Save);
        let parsed: Option<ToolResult> = stdout
            .lines()
            .rev()
            .find(|line| line.trim_start().starts_with('{'))
            .and_then(|line| serde_json::from_str(line).ok());
        let job = match parsed {
            Some(result) => Job::Built(result, kind),
            None => Job::Failed(format!("the build produced no result.
{}", stdout.trim())),
        };
        let _ = tx.send(job);
    });
}

pub(crate) fn poll_job(app: &mut ViewerApp, ctx: &egui::Context) {
    let Some(rx) = &app.panels.scripts.job else { return };
    match rx.try_recv() {
        Ok(Job::Built(result, kind)) => {
            let panel = &mut app.panels.scripts;
            panel.job = None;
            if result.ok {
                panel.errors.clear();
                panel.status_bad = false;
                panel.status = if kind == JobKind::Save {
                    let size = if result.size > 0 { result.size } else { result.bytes };
                    format!(
                        "staged {}:{} -> {} ({} bytes)",
                        result.pack, result.member, result.mod_file, size
                    )
                } else if result.tier == "source" {
                    format!(
                        "compiled {} bytes: {} function(s) reused, {} recompiled",
                        result.bytes, result.reused, result.compiled
                    )
                } else {
                    format!("assembled {} bytes ({} functions)", result.bytes, result.functions)
                };
            } else {
                panel.status = if kind == JobKind::Save {
                    "save failed".to_string()
                } else {
                    "compile failed".to_string()
                };
                panel.status_bad = true;
                panel.errors = if result.errors.is_empty() {
                    vec!["the build tool reported a failure without a message".to_string()]
                } else {
                    result.errors
                };
            }
        }
        Ok(Job::Failed(message)) => {
            app.panels.scripts.job = None;
            app.panels.scripts.status_bad = true;
            app.panels.scripts.status = message;
        }
        Err(TryRecvError::Empty) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        Err(TryRecvError::Disconnected) => {
            app.panels.scripts.job = None;
            app.panels.scripts.status_bad = true;
            app.panels.scripts.status = "the build job stopped without a result".into();
        }
    }
}

// ---------------------------------------------------------------------------
// syntax highlighting
// ---------------------------------------------------------------------------

#[cfg(test)]
fn line_offset(text: &str, line: usize) -> usize {
    let mut offset = 0;
    for (index, part) in text.split_inclusive('\n').enumerate() {
        if index + 1 >= line {
            return offset;
        }
        offset += part.len();
    }
    text.len()
}

fn error_line(message: &str) -> Option<usize> {
    message
        .strip_prefix("line ")
        .and_then(|rest| rest.split(':').next())
        .and_then(|value| value.trim().parse().ok())
}

// ---------------------------------------------------------------------------
// function list (falls back to scanning the text when the index is missing)
// ---------------------------------------------------------------------------

fn functions_from_text(text: &str, assembly: bool) -> Vec<FuncMeta> {
    let mut out = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        // source: `function Name(args) {`
        // listing: `function 'Name'('this', ...) /* ... */ {`
        let (name, params) = if let Some(rest) = trimmed.strip_prefix("function '") {
            let Some((name, tail)) = rest.split_once('\'') else { continue };
            let params = tail
                .trim_start_matches('(')
                .split_once(')')
                .map(|(p, _)| p.trim().to_string())
                .unwrap_or_default();
            (name.trim().to_string(), params)
        } else if let Some(rest) = trimmed.strip_prefix("function ") {
            let Some((name, tail)) = rest.split_once('(') else { continue };
            let params = tail
                .split_once(')')
                .map(|(p, _)| p.trim().to_string())
                .unwrap_or_default();
            (name.trim().to_string(), params)
        } else {
            continue;
        };
        if name.is_empty() || (assembly && name == "main") {
            continue;
        }
        out.push(FuncMeta {
            name,
            params,
            line: index + 1,
        });
    }
    out
}

fn side_functions(meta: Option<&AreaMeta>, text: &str, assembly: bool) -> Vec<FuncMeta> {
    // The index stores line numbers into script.decompiled.nut. In Assembly
    // mode the listing has its own line numbering, so parse the open text.
    if assembly {
        return functions_from_text(text, true);
    }
    match meta {
        Some(meta) if !meta.functions.is_empty() => meta.functions.clone(),
        _ => functions_from_text(text, false),
    }
}

// ---------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    if !app.data().is_some_and(|d| d.scripts.ready) {
        ui.label(theme::dim_label("indexing scripts\u{2026}"));
        return;
    }
    if let Some(query) = app.panels.scripts.request.take() {
        app.panels.scripts.query = query.clone();
        app.panels.scripts.pending_select = Some(query);
        app.panels.scripts.dirty = true;
    }
    if app.panels.scripts.dirty
        && let Some(data) = app.data.as_deref() {
            let panel = &mut app.panels.scripts;
            panel.list = data.scripts.search(&panel.query);
            // the list shows readable titles ("Altar of Fate · scenes"): find those words too
            let q = panel.query.trim().to_lowercase();
            if !q.is_empty() {
                let place = |c: &str| data.areas.display_name(c).map(str::to_string);
                let have: std::collections::HashSet<usize> = panel.list.iter().copied().collect();
                for (i, s) in data.scripts.items.iter().enumerate() {
                    if have.contains(&i) {
                        continue;
                    }
                    let raw = data.scripts.area_meta(&s.area).map(|m| m.title.clone()).unwrap_or_default();
                    if !raw.is_empty() && crate::data::scripts::readable_title(&raw, &place).to_lowercase().contains(&q) {
                        panel.list.push(i);
                    }
                }
                panel.list.sort_unstable();
            }
            panel.group_meta_missing = data.scripts.meta.is_none();
            panel.dirty = false;
            if let Some(name) = panel.pending_select.take()
                && let Some(index) = panel
                    .list
                    .iter()
                    .copied()
                    .find(|i| data.scripts.items[*i].area == name)
                    .or_else(|| data.scripts.items.iter().position(|s| s.area == name))
                {
                    panel.selected = Some(index);
                }
        }
    // natives link to their C bindings: the code index gives signatures and Ctrl+click targets
    if let Some(data) = app.data.as_mut()
        && !data.code.ready {
            data.code.ensure(&app.dirs);
        }
    if app.panels.scripts.selected != app.panels.scripts.loaded_index {
        load_selection(app);
    }
    poll_job(app, ui.ctx());

    // Ctrl+B compile (Ctrl+S is the shell's, as on every page)
    if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::B)) {
        start_job(app, JobKind::Compile);
    }

    list_panel(app, ui);

    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(8)))
        .show(ui, |ui| {
            let Some(index) = app.panels.scripts.selected else {
                crate::ui::widgets::empty_state(ui, crate::ui::icons::Icon::Tree, "No script open", "Pick a script pack on the left. Scenarios are the story chapters, Cutscenes the scenes between them, Fields and Dungeons the map scripts.");
                return;
            };
            let Some(script) = app.data().and_then(|d| d.scripts.items.get(index)).cloned() else {
                return;
            };
            let meta = app
                .data()
                .and_then(|d| d.scripts.area_meta(&script.area))
                .cloned();
            let area = script.area.clone();

            header(app, ui, &script, meta.as_ref());
            toolbar(app, ui);
            if app.panels.scripts.group_meta_missing && app.panels.scripts.mode == Mode::Source {
                ui.label(theme::faint_label(
                    "script_index.json is missing: run `dqxi tool tools.script_build index` \
                     for native summaries and cross-references.",
                ));
            }
            side_panel(app, ui, meta.as_ref(), &area);
            footer(app, ui);
            editor(app, ui, &area);

            // Panel-wide Mouse Back/Forward (works even when cursor is over Outline/Scripts sidebar)
            let nav_already = ui.ctx().data(|d| d.get_temp::<bool>(egui::Id::NULL.with("code_view_nav_consumed")).unwrap_or(false));
            if !nav_already {
                let text_focus = ui.ctx().egui_wants_keyboard_input();
                let (want_back, want_fwd) = ui.ctx().input(|i| {
                    (
                        i.pointer.button_pressed(egui::PointerButton::Extra1)
                            || (!text_focus && i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft)),
                        i.pointer.button_pressed(egui::PointerButton::Extra2)
                            || (!text_focus && i.modifiers.alt && i.key_pressed(egui::Key::ArrowRight)),
                    )
                });
                if want_back && !app.panels.scripts.back.is_empty() {
                    step(app, Nav::Back);
                    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL.with("code_view_nav_consumed"), true));
                } else if want_fwd && !app.panels.scripts.forward.is_empty() {
                    step(app, Nav::Forward);
                    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL.with("code_view_nav_consumed"), true));
                }
            }
        });
}

fn list_panel(app: &mut ViewerApp, ui: &mut egui::Ui) {
    use eframe::egui::{Color32, Pos2, Rect, Stroke, Vec2};
    if !app.panels.scripts.cats_initialized {
        app.panels.scripts.cats_initialized = true;
        app.panels.scripts.expanded_cats.insert("Scenarios".into());
        app.panels.scripts.expanded_cats.insert("General".into());
    }
    let panel = egui::Panel::left("script_list")
        .resizable(true)
        .default_size(270.0)
        .size_range(190.0..=500.0)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(8)));
    LIST_DOCK.show(ui, panel, |ui| {
        LIST_DOCK.header(ui, |_| {});
        if crate::ui::panels::asset_chrome::search_bar(ui, &mut app.panels.scripts.query, "Search scripts\u{2026}") {
            app.panels.scripts.dirty = true;
        }
        let total = app.panels.scripts.list.len();
        let areas = app.data().map(|d| d.scripts.items.len()).unwrap_or(0);
        ui.add_space(3.0);
        ui.label(theme::faint_label(format!(
            "{} of {} packs",
            human_count(total),
            human_count(areas)
        )));
        ui.add_space(2.0);
        ui.separator();

        // category -> area rows. Categories come from the generated index
        // (organize_scripts.py names); without it, use the PACK prefix.
        let mut categories: Vec<(String, Vec<usize>)> = Vec::new();
        let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        if let Some(data) = app.data.as_deref() {
            for &index in &app.panels.scripts.list {
                let Some(script) = data.scripts.items.get(index) else { continue };
                let category = data
                    .scripts
                    .area_meta(&script.area)
                    .map(|m| m.category.clone())
                    .filter(|c| !c.is_empty())
                    .unwrap_or_else(|| {
                        if script.area.contains("_cs_") {
                            "Cutscenes".into()
                        } else {
                            "General".into()
                        }
                    });
                match seen.get(&category) {
                    Some(&at) => categories[at].1.push(index),
                    None => {
                        seen.insert(category.clone(), categories.len());
                        categories.push((category, vec![index]));
                    }
                }
            }
        }
        categories.sort_by(|a, b| category_key(&a.0).cmp(&category_key(&b.0)));

        let filtering = !app.panels.scripts.query.trim().is_empty();
        let selected = app.panels.scripts.selected;
        let mut clicked = None;
        let mut toggle_cat: Option<String> = None;

        egui::ScrollArea::vertical()
            .id_salt("script_tree")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (category, indices) in &categories {
                    let is_open = filtering || app.panels.scripts.expanded_cats.contains(category);
                    let cat_color = category_color(category);
                    let display_cat = category.replace('_', " ");

                    // Custom-painted category folder row
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), egui::Sense::click());
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if ui.is_rect_visible(rect) {
                        let p = ui.painter();
                        p.rect_filled(rect, 5.0, if resp.hovered() { theme::BG_HOVER } else { theme::BG_RAISED });
                        let bar = Rect::from_min_max(
                            Pos2::new(rect.left(), rect.top() + 4.0),
                            Pos2::new(rect.left() + 3.0, rect.bottom() - 4.0),
                        );
                        p.rect_filled(bar, 1.5, cat_color);

                        let mid = rect.center().y;
                        let x = rect.left() + 10.0;
                        if is_open {
                            p.add(egui::Shape::convex_polygon(
                                vec![Pos2::new(x, mid - 2.0), Pos2::new(x + 7.0, mid - 2.0), Pos2::new(x + 3.5, mid + 3.0)],
                                theme::TEXT_DIM,
                                Stroke::NONE,
                            ));
                        } else {
                            p.add(egui::Shape::convex_polygon(
                                vec![Pos2::new(x + 1.0, mid - 3.5), Pos2::new(x + 1.0, mid + 3.5), Pos2::new(x + 5.5, mid)],
                                theme::TEXT_DIM,
                                Stroke::NONE,
                            ));
                        }

                        let count_txt = human_count(indices.len());
                        let cg = p.layout_no_wrap(count_txt, egui::FontId::monospace(10.5), theme::TEXT_FAINT);
                        let cw = cg.size().x;
                        p.galley(Pos2::new(rect.right() - cw - 8.0, mid - cg.size().y * 0.5), cg, theme::TEXT_FAINT);

                        let clip = Rect::from_min_max(
                            Pos2::new(x + 13.0, rect.top()),
                            Pos2::new((rect.right() - cw - 14.0).max(x + 20.0), rect.bottom()),
                        );
                        let lg = p.layout_no_wrap(display_cat, egui::FontId::proportional(12.0), theme::TEXT);
                        p.with_clip_rect(clip).galley(Pos2::new(x + 13.0, mid - lg.size().y * 0.5), lg, theme::TEXT);
                    }
                    if resp.clicked() && !filtering {
                        toggle_cat = Some(category.clone());
                    }

                    if !is_open {
                        continue;
                    }

                    for &index in indices {
                        let Some(data) = app.data.as_deref() else { continue };
                        let Some(script) = data.scripts.items.get(index) else { continue };
                        let meta = data.scripts.area_meta(&script.area);
                        let raw_title = meta
                            .filter(|m| !m.title.is_empty())
                            .map(|m| m.title.as_str())
                            .unwrap_or(script.area.as_str());
                        let title = crate::data::scripts::readable_title(raw_title, &|c| data.areas.display_name(c).map(str::to_string));
                        let is_sel = selected == Some(index);

                        let (r, row_resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 23.0), egui::Sense::click());
                        if row_resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if ui.is_rect_visible(r) {
                            let p = ui.painter();
                            let bg = if is_sel {
                                theme::BG_SELECT
                            } else if row_resp.hovered() {
                                theme::BG_HOVER
                            } else {
                                Color32::TRANSPARENT
                            };
                            if bg != Color32::TRANSPARENT {
                                p.rect_filled(r, 5.0, bg);
                            }
                            if is_sel {
                                let bar = Rect::from_min_max(
                                    Pos2::new(r.left() + 6.0, r.top() + 3.0),
                                    Pos2::new(r.left() + 8.5, r.bottom() - 3.0),
                                );
                                p.rect_filled(bar, 1.5, theme::ACCENT);
                            }
                            let mid = r.center().y;
                            let show_code = r.width() > 210.0 && title != script.area;
                            let mut right_res = 8.0;
                            if show_code {
                                let cg = p.layout_no_wrap(script.area.clone(), egui::FontId::monospace(10.0), theme::TEXT_FAINT);
                                let cw = cg.size().x;
                                p.galley(Pos2::new(r.right() - cw - 8.0, mid - cg.size().y * 0.5), cg, theme::TEXT_FAINT);
                                right_res = cw + 14.0;
                            }
                            let tx = r.left() + 16.0;
                            let clip = Rect::from_min_max(
                                Pos2::new(tx, r.top()),
                                Pos2::new((r.right() - right_res).max(tx + 20.0), r.bottom()),
                            );
                            let ink = if is_sel {
                                theme::ACCENT
                            } else if row_resp.hovered() {
                                theme::TEXT
                            } else {
                                theme::TEXT_DIM
                            };
                            let lg = p.layout_no_wrap(title.to_string(), egui::FontId::proportional(12.0), ink);
                            p.with_clip_rect(clip).galley(Pos2::new(tx, mid - lg.size().y * 0.5), lg, ink);
                        }

                        let events = meta.map(|m| m.functions.len()).unwrap_or(0);
                        let tip = format!(
                            "{}\n{}\n{} events \u{b7} {}",
                            script.area,
                            meta.map(|m| m.description.as_str()).unwrap_or(""),
                            human_count(events),
                            human_size(script.size)
                        );
                        if row_resp.on_hover_text(tip).clicked() {
                            clicked = Some(index);
                        }
                    }
                }
            });
        if let Some(cat) = toggle_cat {
            if !app.panels.scripts.expanded_cats.remove(&cat) {
                app.panels.scripts.expanded_cats.insert(cat);
            }
        }
        if let Some(index) = clicked {
            if app.panels.scripts.selected != Some(index) {
                remember(app);
            }
            app.panels.scripts.selected = Some(index);
        }
    });
}

fn category_color(category: &str) -> egui::Color32 {
    match category {
        "Scenarios" => theme::ACCENT,
        "Cutscenes" => egui::Color32::from_rgb(196, 134, 240),
        "Boss_Battles" | "Battles" => theme::ERR,
        "Dungeons" => egui::Color32::from_rgb(238, 152, 92),
        "Overworld_Fields" | "Fields" => theme::OK,
        _ => theme::INFO,
    }
}

fn category_key(category: &str) -> (u8, String) {
    let order = [
        "Scenarios",
        "Cutscenes",
        "Boss_Battles",
        "Dungeons",
        "Overworld_Fields",
        "Fields",
        "Battles",
        "Tickington_Past_Worlds",
        "StreetPass_Yocchi_Quests",
        "General",
    ];
    let rank = order.iter().position(|c| *c == category).unwrap_or(order.len()) as u8;
    (rank, category.to_string())
}

fn header(app: &mut ViewerApp, ui: &mut egui::Ui, script: &crate::data::scripts::Script,
          meta: Option<&AreaMeta>) {
    let lines = app.panels.scripts.buffer().text.lines().count();
    let function_count = meta.map(|m| m.functions.len()).unwrap_or(0);
    let native_count = meta.map(|m| m.natives.len()).unwrap_or(0);
    ui.horizontal(|ui| {
        let raw_title = meta.filter(|m| !m.title.is_empty()).map(|m| m.title.clone()).unwrap_or_else(|| script.area.clone());
        let title = app
            .data
            .as_deref()
            .map(|d| crate::data::scripts::readable_title(&raw_title, &|c| d.areas.display_name(c).map(str::to_string)))
            .unwrap_or_else(|| raw_title.clone());
        ui.label(theme::heading(title)).on_hover_text(format!("{raw_title}\n{}", script.area));
        crate::ui::panels::asset_chrome::pill_badge(ui, &script.area, theme::INFO);
        ui.label(theme::faint_label(format!(
            "{} lines  \u{b7}  {} fns  \u{b7}  {} natives  \u{b7}  {}",
            human_count(lines),
            human_count(function_count),
            human_count(native_count),
            human_size(script.size),
        )));
    });
    if let Some(meta) = meta
        && !meta.description.is_empty()
    {
        ui.label(theme::faint_label(meta.description.clone()));
    }
    if app.dirs.root.join("build").join("level_events").join(format!("{}.nut", script.area)).is_file() {
        ui.add_space(4.0);
        egui::Frame::NONE
            .fill(egui::Color32::from_rgba_unmultiplied(245, 180, 60, 22))
            .stroke(egui::Stroke::new(1.0, theme::WARN))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Level Events also manages script/{}.pack — saving here in Scripts will overwrite Level Events' hooks until Events is saved again.",
                        script.area
                    ))
                    .color(theme::WARN)
                    .size(11.5),
                );
            });
    }
    ui.add_space(3.0);
}

impl ScriptsPanel {
    /// Unsaved edits in either view of the open script.
    /// Why the last build did not work.
    pub fn save_error(&self) -> Option<String> {
        self.status_bad.then(|| self.errors.first().map_or_else(|| self.status.clone(), |e| format!("{}: {e}", self.status)))
    }

    pub fn saving(&self) -> bool {
        self.job.is_some()
    }

    pub fn is_dirty(&self) -> bool {
        self.source.dirty() || self.asm.dirty()
    }
}

/// The open script when it has unsaved edits, for the recovery file.
pub(crate) fn rescue(app: &ViewerApp) -> Option<crate::ui::recovery::Script> {
    let panel = &app.panels.scripts;
    let index = panel.loaded_index.filter(|_| panel.is_dirty())?;
    let text = |b: &Buffer| b.dirty().then(|| b.text.clone());
    Some(crate::ui::recovery::Script { area: app.data()?.scripts.items.get(index)?.area.clone(), source: text(&panel.source), asm: text(&panel.asm) })
}

/// Opens that script with its edits; false without such a script.
pub(crate) fn put_back(app: &mut ViewerApp, script: crate::ui::recovery::Script) -> bool {
    let Some(index) = app.data().and_then(|d| d.scripts.items.iter().position(|s| s.area == script.area)) else { return false };
    app.panels.scripts.selected = Some(index);
    load_selection(app);
    let panel = &mut app.panels.scripts;
    panel.mode = if script.source.is_some() { Mode::Source } else { Mode::Assembly };
    for (buffer, text) in [(&mut panel.source, script.source), (&mut panel.asm, script.asm)] {
        if let Some(text) = text {
            buffer.text = text;
        }
    }
    true
}

/// File > Save All: compile and stage the open script.
pub fn save_active(app: &mut ViewerApp) {
    if app.panels.scripts.job.is_none() && !app.panels.scripts.buffer().text.is_empty() {
        start_job(app, JobKind::Save);
    }
}

fn toolbar(app: &mut ViewerApp, ui: &mut egui::Ui) {
    use crate::ui::icons::{self, Icon};
    use crate::ui::widgets;
    let busy = app.panels.scripts.job.is_some();
    let dirty = app.panels.scripts.buffer().dirty();
    let has_text = !app.panels.scripts.buffer().text.is_empty();
    ui.horizontal(|ui| {
        let mode = app.panels.scripts.mode;
        if let Some(idx) = icons::segmented(
            ui,
            &[
                ("Squirrel source", mode == Mode::Source, true, "Readable decompiled Squirrel source"),
                ("Assembly listing", mode == Mode::Assembly, true, "Bit-exact annotated bytecode listing"),
            ],
        ) {
            let next = if idx == 0 { Mode::Source } else { Mode::Assembly };
            if next != app.panels.scripts.mode {
                app.panels.scripts.mode = next;
                app.panels.scripts.errors.clear();
                app.panels.scripts.status.clear();
                app.panels.scripts.status_bad = false;
                app.panels.scripts.func_index = None;
            }
        }
        icons::vsep(ui);
        let (fwd, back) = (!app.panels.scripts.forward.is_empty(), !app.panels.scripts.back.is_empty());
        if icons::icon_button(ui, Icon::ArrowLeft, false, back, "Back (Alt+Left)").clicked() {
            step(app, Nav::Back);
        }
        if icons::icon_button(ui, Icon::ArrowRight, false, fwd, "Forward (Alt+Right)").clicked() {
            step(app, Nav::Forward);
        }
        if icons::icon_button(ui, Icon::Search, false, has_text, "Find in script (Ctrl+F, F3 next)").clicked() {
            let text = app.panels.scripts.find.clone();
            app.panels.scripts.pending_find = Some(text);
        }
        if app.panels.scripts.buffer().unavailable.is_some() {
            ui.label(theme::faint_label("source unavailable"));
        }
        if dirty {
            crate::ui::panels::asset_chrome::pill_badge(ui, "Modified", theme::WARN);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let save_resp = if dirty {
                widgets::btn_primary(ui, "Save to mod", None, None, !busy && has_text)
            } else {
                widgets::btn_secondary(ui, "Save to mod", None, !busy && has_text)
            };
            if save_resp
                .on_hover_text("Compile and pack into mod/romfs/script/<area>.pack (Ctrl+S)")
                .clicked()
            {
                start_job(app, JobKind::Save);
            }
            if widgets::btn_secondary(ui, "Check", None, !busy && has_text)
                .on_hover_text("Dry-run compile to check for syntax/bytecode errors without writing to mod/ (Ctrl+B)")
                .clicked()
            {
                start_job(app, JobKind::Compile);
            }
            if dirty
                && widgets::btn_destructive(ui, "Revert", None, !busy)
                    .on_hover_text("Discard edits in this view")
                    .clicked()
            {
                let panel = &mut app.panels.scripts;
                panel.buffer_mut().revert();
                panel.errors.clear();
                panel.status = "reverted to the file on disk".into();
                panel.status_bad = false;
            }
            let path_opt = app.panels.scripts.buffer().path.clone();
            icons::icon_menu_button(ui, "script_more_menu", Icon::More, None, "More actions", |ui| {
                if let Some(path) = &path_opt {
                    if widgets::menu_row(ui, "Copy file path", "", None, false, true) {
                        ui.ctx().copy_text(path.display().to_string());
                        ui.close();
                    }
                    if let Some(parent) = path.parent()
                        && widgets::menu_row(ui, "Reveal in Explorer", "", None, false, true)
                    {
                        let _ = std::process::Command::new("explorer").arg(parent).spawn();
                        ui.close();
                    }
                }
            });
            if busy {
                ui.spinner();
            }
        });
    });
    ui.add_space(2.0);
    ui.separator();
}

fn side_panel(app: &mut ViewerApp, ui: &mut egui::Ui, meta: Option<&AreaMeta>, area: &str) {
    let panel = egui::Panel::right("script_side")
        .default_size(310.0)
        .resizable(true)
        .size_range(220.0..=620.0)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(6)));
    OUTLINE_DOCK.show(ui, panel, |ui| {
        OUTLINE_DOCK.header(ui, |_| {});

        // Alt+F7 / right-click "Find Usages" opens a focused, dismissible Usages view
        if let Some(name) = app.panels.scripts.pending_callers.take() {
            app.panels.scripts.callers_symbol = Some(name);
        }
        if let Some(sym) = app.panels.scripts.callers_symbol.clone() {
            let mut close = false;
            ui.horizontal(|ui| {
                ui.label(theme::accent(format!("Usages: {sym}")));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Back to Outline").clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(2.0);
            ui.separator();
            callers_list(app, ui, area, &sym);
            if close {
                app.panels.scripts.callers_symbol = None;
            }
            return;
        }

        let fn_lbl = format!("Functions ({})", meta.map(|m| m.functions.len()).unwrap_or(0));
        let nat_lbl = format!("Natives ({})", meta.map(|m| m.natives.len()).unwrap_or(0));
        let cur = app.panels.scripts.side_tab;
        if let Some(idx) = crate::ui::icons::segmented(
            ui,
            &[
                (&fn_lbl, cur == SideTab::Functions, true, "Functions and events defined in this script"),
                (&nat_lbl, cur == SideTab::Natives, true, "Native engine functions called by this script"),
            ],
        ) {
            app.panels.scripts.side_tab = if idx == 0 { SideTab::Functions } else { SideTab::Natives };
        }
        ui.add_space(4.0);
        ui.separator();
        match app.panels.scripts.side_tab {
            SideTab::Functions => functions_tab(app, ui, meta, area),
            SideTab::Natives => natives_tab(app, ui, meta),
        }
    });
}

fn functions_tab(app: &mut ViewerApp, ui: &mut egui::Ui, meta: Option<&AreaMeta>, area: &str) {
    let assembly = app.panels.scripts.mode == Mode::Assembly;
    let text = app.panels.scripts.buffer().text.clone();
    let functions = side_functions(meta, &text, assembly);
    let selected = app.panels.scripts.func_index;

    // Check if the selected function actually has any callers; only reserve bottom space if it does
    let sel_fn_name = selected.and_then(|i| functions.get(i)).map(|f| f.name.clone());
    let has_callers = sel_fn_name.as_deref().is_some_and(|name| {
        let local_any = !app.panels.scripts.source.text.is_empty() && !local_callers(&app.panels.scripts.source.text, name).is_empty();
        let xref_any = app.data().and_then(|d| d.scripts.xrefs(name)).is_some_and(|x| x.callers.iter().any(|r| r.script != area));
        local_any || xref_any
    });

    let mut clicked = None;
    let rows: Vec<usize> = (0..functions.len()).collect();
    let mut scroll_row = None;
    if let Some((row, nav_row)) = crate::ui::list_nav(ui.ctx(), &rows, selected.as_ref()) {
        clicked = Some(row);
        scroll_row = Some(nav_row);
    }

    let list_h = if has_callers {
        (ui.available_height() - 170.0).max(120.0)
    } else {
        ui.available_height()
    };
    ui.allocate_ui(egui::vec2(ui.available_width(), list_h), |ui| {
        crate::ui::show_rows_scrolled(
            ui,
            ("script_functions", area, assembly),
            22.0,
            1.0,
            functions.len(),
            scroll_row,
            |ui, range| {
                for row in range {
                    let f = &functions[row];
                    let is_sel = selected == Some(row);
                    let xcount = app.data().and_then(|d| d.scripts.xrefs(&f.name)).map(|x| x.count).unwrap_or(0);
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::click());
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if ui.is_rect_visible(rect) {
                        let p = ui.painter();
                        if is_sel {
                            p.rect_filled(rect, 4.0, theme::BG_SELECT);
                            p.rect_filled(
                                egui::Rect::from_min_max(rect.left_top(), egui::pos2(rect.left() + 2.5, rect.bottom())),
                                1.0,
                                theme::ACCENT,
                            );
                        } else if resp.hovered() {
                            p.rect_filled(rect, 4.0, theme::BG_HOVER);
                        }
                        let mut right_res = 6.0;
                        if xcount > 0 {
                            let badge = format!("{xcount}");
                            let bg = p.layout_no_wrap(badge, egui::FontId::monospace(10.0), theme::TEXT_FAINT);
                            let bw = bg.size().x + 8.0;
                            let brect = egui::Rect::from_center_size(
                                egui::pos2(rect.right() - 6.0 - bw * 0.5, rect.center().y),
                                egui::vec2(bw, 15.0),
                            );
                            p.rect_filled(brect, 4.0, theme::BG_INPUT);
                            p.galley(
                                egui::pos2(brect.center().x - bg.size().x * 0.5, brect.center().y - bg.size().y * 0.5),
                                bg,
                                theme::TEXT_FAINT,
                            );
                            right_res = bw + 12.0;
                        }
                        let ink = if is_sel {
                            theme::ACCENT
                        } else if resp.hovered() {
                            theme::TEXT
                        } else {
                            theme::MONO
                        };
                        let clip = egui::Rect::from_min_max(
                            egui::pos2(rect.left() + 8.0, rect.top()),
                            egui::pos2((rect.right() - right_res).max(rect.left() + 20.0), rect.bottom()),
                        );
                        let g = p.layout_no_wrap(format!("{}({})", f.name, f.params), egui::FontId::monospace(11.5), ink);
                        p.with_clip_rect(clip).galley(
                            egui::pos2(rect.left() + 8.0, rect.center().y - g.size().y * 0.5),
                            g,
                            ink,
                        );
                    }
                    if resp.clicked() {
                        clicked = Some(row);
                    }
                }
            },
        );
    });

    if let Some(row) = clicked {
        let f = &functions[row];
        app.panels.scripts.func_index = Some(row);
        app.panels.scripts.jump_to = Some(f.line);
        app.panels.scripts.scroll_to = Some(f.line);
    }

    if has_callers && let Some(name) = sel_fn_name {
        ui.separator();
        callers_list(app, ui, area, &name);
    }
}

fn natives_tab(app: &mut ViewerApp, ui: &mut egui::Ui, meta: Option<&AreaMeta>) {
    let Some(meta) = meta else {
        ui.label(theme::faint_label("No script_index.json entry for this pack."));
        return;
    };
    if meta.natives.is_empty() {
        ui.label(theme::faint_label("This script calls no native engine functions."));
        return;
    }
    ui.label(theme::faint_label("Native engine calls used by this script"));
    let selected = app.panels.scripts.native_index;
    let mut clicked = None;
    egui::ScrollArea::vertical()
        .id_salt(("script_natives", meta.title.clone()))
        .auto_shrink([false, false])
        .max_height(ui.available_height() - 150.0)
        .show(ui, |ui| {
            for (row, name) in meta.natives.iter().enumerate() {
                let info = app.data().and_then(|d| d.scripts.native(name));
                let summary = info.map(|i| i.summary.as_str()).unwrap_or("");
                let address = info.map(|i| i.address.as_str()).unwrap_or("");
                let text = egui::RichText::new(format!(
                    "{name}  {}",
                    crate::utils::elide(summary, 40)
                ))
                .size(11.0);
                let response = ui.selectable_label(selected == Some(row), text);
                response.clone().on_hover_text(format!("{name}\n{address}\n{summary}"));
                if response.clicked() {
                    clicked = Some(row);
                }
            }
        });
    if let Some(row) = clicked {
        app.panels.scripts.native_index = Some(row);
    }
    ui.separator();
    if let Some(row) = app.panels.scripts.native_index
        && let Some(name) = meta.natives.get(row)
            && let Some(info) = app.data().and_then(|d| d.scripts.native(name)) {
                ui.label(theme::accent(name.clone()));
                ui.label(theme::faint_label(info.address.clone()));
                ui.label(theme::dim_label(info.summary.clone()));
                if !info.documented_as.is_empty() {
                    ui.label(theme::faint_label(format!("native implementation: {}", info.documented_as)));
                }
            }
}

fn callers_list(app: &mut ViewerApp, ui: &mut egui::Ui, area: &str, target_name: &str) {
    let assembly = app.panels.scripts.mode == Mode::Assembly;
    let local = if app.panels.scripts.source.text.is_empty() {
        Vec::new()
    } else {
        local_callers(&app.panels.scripts.source.text, target_name)
    };
    let xref = app.data().and_then(|d| d.scripts.xrefs(target_name)).cloned();
    let other_callers: Vec<_> = xref
        .as_ref()
        .map(|info| info.callers.iter().filter(|r| r.script != area).cloned().collect())
        .unwrap_or_default();

    if local.is_empty() && other_callers.is_empty() {
        ui.label(theme::faint_label("No script callers found."));
        return;
    }

    let mut jump_line = None;
    let mut open_script = None;
    egui::ScrollArea::vertical()
        .id_salt(("script_callers", target_name))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if !local.is_empty() {
                ui.label(theme::section_label(format!("CALLED HERE ({})", local.len())));
                for (line, caller) in &local {
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::click());
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        ui.painter().rect_filled(rect, 4.0, theme::BG_HOVER);
                    }
                    ui.painter().text(
                        egui::pos2(rect.left() + 6.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        format!("L{line:<4}  {caller}"),
                        egui::FontId::monospace(11.5),
                        if resp.hovered() { theme::TEXT } else { theme::MONO },
                    );
                    if resp.on_hover_text("Jump to call site").clicked() {
                        jump_line = Some(*line);
                    }
                }
                if !other_callers.is_empty() {
                    ui.add_space(6.0);
                }
            }
            if !other_callers.is_empty() {
                ui.label(theme::section_label(format!("OTHER PACKS ({})", other_callers.len())));
                for row in &other_callers {
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::click());
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        ui.painter().rect_filled(rect, 4.0, theme::BG_HOVER);
                    }
                    ui.painter().text(
                        egui::pos2(rect.left() + 6.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        format!("{}  \u{203a}  {}", row.script, row.caller),
                        egui::FontId::monospace(11.5),
                        if resp.hovered() { theme::TEXT } else { theme::MONO },
                    );
                    if resp.on_hover_text(format!("Open script {}", row.script)).clicked() {
                        open_script = Some((row.script.clone(), row.caller.clone()));
                    }
                }
                if let Some(info) = &xref
                    && info.count > info.callers.len()
                {
                    ui.label(theme::faint_label(format!(
                        "\u{2026} {} more",
                        info.count - info.callers.len()
                    )));
                }
            }
        });

    if let Some(line) = jump_line {
        remember(app);
        if assembly {
            app.panels.scripts.mode = Mode::Source;
        }
        app.panels.scripts.jump_to = Some(line);
        app.panels.scripts.scroll_to = Some(line);
    }
    if let Some((script, caller_fn)) = open_script {
        remember(app);
        app.panels.scripts.open_at(&script, 0, &caller_fn);
    }
}

fn footer(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let has_errors = !app.panels.scripts.errors.is_empty();
    let status = app.panels.scripts.status.clone();
    let bad = app.panels.scripts.status_bad;
    if !status.is_empty() || has_errors {
        egui::Panel::bottom("script_status")
            .resizable(false)
            .show(ui, |ui| {
                if !status.is_empty() {
                    ui.label(
                        egui::RichText::new(status)
                            .color(if bad { theme::ERR } else { theme::TEXT_DIM })
                            .size(11.5),
                    );
                }
                if has_errors {
                    let errors = app.panels.scripts.errors.clone();
                    let mut jump = None;
                    egui::ScrollArea::vertical()
                        .id_salt("script_errors")
                        .max_height(110.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for error in &errors {
                                let text = egui::RichText::new(error).color(theme::ERR).monospace().size(11.0);
                                if ui
                                    .add(egui::Label::new(text).sense(egui::Sense::click()))
                                    .on_hover_text("jump to the reported line")
                                    .clicked()
                                {
                                    jump = error_line(error);
                                }
                            }
                        });
                    if let Some(line) = jump {
                        app.panels.scripts.jump_to = Some(line);
                        app.panels.scripts.scroll_to = Some(line);
                    }
                }
            });
    }
}

fn editor_id(area: &str, mode: Mode) -> egui::Id {
    egui::Id::unique(("script_editor", area.to_string(), mode.tier()))
}

fn here(app: &ViewerApp) -> Option<(String, Mode, usize)> {
    let panel = &app.panels.scripts;
    let area = panel.area(app)?;
    Some((area, panel.mode, panel.caret.map(|c| c.0).unwrap_or(1)))
}

/// Remember the current place before a jump.
fn remember(app: &mut ViewerApp) {
    if let Some(h) = here(app) {
        let panel = &mut app.panels.scripts;
        if panel.back.last() != Some(&h) {
            panel.back.push(h);
            if panel.back.len() > 100 {
                panel.back.remove(0);
            }
        }
        panel.forward.clear();
    }
}

fn go(app: &mut ViewerApp, area: &str, mode: Mode, line: usize) {
    let same = app.panels.scripts.area(app).as_deref() == Some(area);
    let panel = &mut app.panels.scripts;
    panel.mode = mode;
    if same {
        panel.jump_to = Some(line);
    } else {
        panel.open_at(area, line, "");
    }
}

fn step(app: &mut ViewerApp, nav: Nav) {
    let h = here(app);
    let panel = &mut app.panels.scripts;
    let target = match nav {
        Nav::Back => panel.back.pop(),
        Nav::Forward => panel.forward.pop(),
    };
    let Some((area, mode, line)) = target else { return };
    if let Some(h) = h {
        match nav {
            Nav::Back => panel.forward.push(h),
            Nav::Forward => panel.back.push(h),
        }
    }
    go(app, &area, mode, line);
}

fn editor(app: &mut ViewerApp, ui: &mut egui::Ui, area: &str) {
    if let Some(missing) = app.panels.scripts.buffer().unavailable.clone() {
        ui.add_space(20.0);
        ui.label(egui::RichText::new(missing).color(theme::WARN));
        return;
    }
    let mode = app.panels.scripts.mode;
    let id = editor_id(area, mode);
    let listing = mode == Mode::Assembly;
    let lang = if listing { Lang::NutAsm } else { Lang::Nut };
    let jump = app.panels.scripts.jump_to.take().or(app.panels.scripts.scroll_to.take());
    app.panels.scripts.scroll_to = None;
    if let Some(line) = jump {
        code_view::reveal_line(ui.ctx(), id, &app.panels.scripts.buffer().text, line);
    }
    if let Some(query) = app.panels.scripts.pending_find.take() {
        code_view::find(ui.ctx(), id, &query);
    }
    let markers: Vec<Marker> = app
        .panels
        .scripts
        .errors
        .iter()
        .filter_map(|e| error_line(e).map(|line| Marker { line, color: theme::ERR, text: e.clone() }))
        .collect();

    // status strip
    let caret = app.panels.scripts.caret;
    egui::Panel::bottom(egui::Id::unique(("script_caret_bar", area.to_string())))
        .resizable(false)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::symmetric(6, 2)))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some((l, c)) = caret {
                    ui.label(theme::faint_label(format!("Ln {l}, Col {c}")));
                }
                ui.label(theme::faint_label(if listing { "Squirrel bytecode listing" } else { "Squirrel 2.2" }));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(theme::faint_label(
                        "Tab/Shift+Tab indent \u{b7} Ctrl+Click / F12 def \u{b7} Ctrl+F find \u{b7} Ctrl+G line \u{b7} Ctrl+/ comment \u{b7} Alt+\u{2190} back",
                    ));
                });
            });
        });

    let mut text = std::mem::take(&mut app.panels.scripts.buffer_mut().text);
    let local = functions_from_text(&text, listing);
    let out = {
        let data = app.data.as_deref();
        let empty = crate::data::scripts::ScriptIndex::default();
        let scripts = data.map(|d| &d.scripts).unwrap_or(&empty);
        let code = data.map(|d| &d.code).filter(|c| c.ready);
        let symbols = NutSymbols { scripts, code, area, local: &local, listing };
        CodeView::new(id, lang, &symbols).markers(&markers).show_editable(ui, &mut text)
    };
    app.panels.scripts.buffer_mut().text = text;
    if out.caret.is_some() {
        app.panels.scripts.caret = out.caret;
    }
    if let Some(nav) = out.nav {
        step(app, nav);
    }
    match out.goto {
        Some(Target::Line(line)) => {
            remember(app);
            app.panels.scripts.jump_to = Some(line);
        }
        Some(Target::Script { area: other, line }) => {
            remember(app);
            // definitions from the index point into the readable source
            go(app, &other, Mode::Source, line);
        }
        Some(Target::Function(addr)) => {
            app.open_code(&format!("0x{addr:08X}"));
        }
        Some(Target::FunctionLine(addr, _)) => {
            app.open_code(&format!("0x{addr:08X}"));
        }
        Some(Target::File { .. }) | Some(Target::Range(..)) | None => {}
    }
    if let Some(word) = out.find_usages {
        app.panels.scripts.pending_callers = Some(word);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_functions_are_listed_with_lines() {
        let text = "// header\nfunction StartEvent(func) {\n}\nfunction OnBeginScene() {}\n";
        let funcs = functions_from_text(text, false);
        assert_eq!(funcs.len(), 2);
        assert_eq!(funcs[0].name, "StartEvent");
        assert_eq!(funcs[0].params, "func");
        assert_eq!(funcs[0].line, 2);
        assert_eq!(funcs[1].line, 4);
    }

    #[test]
    fn assembly_functions_use_the_quoted_name() {
        let text = "function 'main'('this') /* stack=5 */ {\n  [   0] RETURN 255 0 0 0\n}\n\
                    function 'StartEvent'('this', 'func') {\n}\n";
        let funcs = functions_from_text(text, true);
        assert_eq!(funcs.len(), 1, "main is the script body, not an event");
        assert_eq!(funcs[0].name, "StartEvent");
        assert_eq!(funcs[0].params, "'this', 'func'");
        assert_eq!(funcs[0].line, 4);
    }

    #[test]
    fn line_and_error_helpers() {
        let text = "one\ntwo\nthree";
        assert_eq!(line_offset(text, 1), 0);
        assert_eq!(line_offset(text, 2), 4);
        assert_eq!(line_offset(text, 99), text.len());
        assert_eq!(error_line("line 42: unexpected '}'"), Some(42));
        assert_eq!(error_line("assembly failed: boom"), None);
    }

    #[test]
    fn buffer_dirty_tracks_edits() {
        let mut buffer = Buffer::default();
        buffer.open(None, Some("a <- 1;\n".into()), None);
        assert!(!buffer.dirty());
        buffer.text.push_str("b <- 2;\n");
        assert!(buffer.dirty());
        buffer.revert();
        assert!(!buffer.dirty());
    }

    #[test]
    fn categories_are_ordered_with_scenarios_first() {
        let mut names = vec!["General", "Cutscenes", "Scenarios", "Battles"];
        names.sort_by_key(|name| category_key(name));
        assert_eq!(names[0], "Scenarios");
        assert_eq!(names[1], "Cutscenes");
        assert_eq!(names[3], "General");
    }

    #[test]
    fn build_tool_json_parses() {
        // Exact shape printed by `python tools/script_build.py pack ... --json`.
        let json = r#"{"ok": true, "bytes": 5337, "tier": "source", "functions": 12,
            "reused": 12, "compiled": 0, "pack": "/script/a_000.pack",
            "member": "script.cnut", "mod_file": "mod\\romfs\\script\\a_000.pack",
            "size": 5416, "original_size": 5416, "sha256": "abc",
            "compiled_file": "build/script_edits/a_000/script.cnut"}"#;
        let result: ToolResult = serde_json::from_str(json).expect("panel must parse the tool");
        assert!(result.ok);
        assert_eq!(result.reused, 12);
        assert_eq!(result.compiled, 0);
        assert_eq!(result.member, "script.cnut");
    }

    #[test]
    fn build_tool_error_json_parses() {
        let json = r#"{"ok": false, "errors": ["line 12: expected '}'"], "tier": "source"}"#;
        let result: ToolResult = serde_json::from_str(json).expect("error result");
        assert!(!result.ok);
        assert_eq!(result.errors.len(), 1);
        assert_eq!(error_line(&result.errors[0]), Some(12));
    }
}
