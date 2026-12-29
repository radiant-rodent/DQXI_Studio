//! The Skills page as it is drawn: the board from the game's own tiles, frame and symbols, the lower screen in the
//! game's font, and the settings of the selected tile next to it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2, pos2, vec2};

use super::asset_chrome;
use super::layout_canvas::{self, Fonts, LayoutTexBank};
use super::skills::{AMOUNT, WEAPON, all_texts, Give, PARTY, START_ICON, SkillsPanel, TOP_LEVEL, Tile, WEAPONS, MOMENTS, moment};
use super::layout_canvas::Fit;
use crate::app::ViewerApp;
use crate::data::layout_scene::{self, Quad};
use crate::theme;
use crate::ui::dock::Dock;
use crate::ui::history;
use crate::ui::icons::{Icon, small_icon_button};
use crate::ui::widgets;
use crate::ui::window::AppWindow;

const LIST_DOCK: Dock = Dock::left("skills_sidebar", "Characters", Icon::Tree);
const FORM_DOCK: Dock = Dock::right("skills_form", "Tile", Icon::Inspector);

/// Size of a tile picture, and how near its centre a click counts.
const TILE: f32 = 64.0;
const REACH: f32 = 23.0;
const CLEAR: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 0);

/// Cells of the game's tile sheet: a learned tile, one still closed, the outline of the cursor, a bright outline.
const OPEN: (u8, u8) = (0, 0);
const CLOSED: (u8, u8) = (1, 0);
const OUTLINE: (u8, u8) = (2, 0);
const HOVER: (u8, u8) = (4, 0);
const GLOW: (u8, u8) = (5, 0);

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Tab {
    #[default]
    Board,
    Levels,
}

/// What the window with everything a tile can give was opened for.
#[derive(Clone, Copy, PartialEq)]
enum Goal {
    Tile(usize),
    /// a line of the spells by level, or a new one
    Level(Option<usize>),
}

struct Choice {
    give: Give,
    name: String,
    about: String,
    owners: Vec<usize>,
    icon: Option<u8>,
}

struct Picker {
    goal: Goal,
    list: Vec<Choice>,
    search: String,
    /// skills, spells, bonuses
    kind: Option<usize>,
    /// only what this character has in the game
    own: bool,
}

/// The fixed pieces of the two screens.
struct Screens {
    top: Vec<Quad>,
    bottom: Vec<Quad>,
    /// where each symbol is on its picture
    icons: Vec<Rect>,
    /// "Learned", "Available", "Locked"… as the game version has them
    words: Vec<String>,
}

pub struct View {
    pub tab: Tab,
    zoom: f32,
    offset: Vec2,
    fit: bool,
    costs: bool,
    /// the tile being dragged
    drag: Option<usize>,
    search: String,
    picker: Option<Picker>,
    /// the symbols are shown under this button
    symbols: Option<Rect>,
    screens: Option<Screens>,
    bank: LayoutTexBank,
    fonts: Fonts,
    /// name and description in their places in the game's frame
    fits: [Fit; 2],
    /// flag, when it was looked up, levels with an event that turns it on
    on_in: Option<(u16, f64, Vec<String>)>,
    /// to the Events window, of this level if one is named
    to_events: Option<Option<String>>,
}

impl Default for View {
    fn default() -> Self {
        View {
            tab: Tab::Board,
            zoom: 1.0,
            offset: Vec2::ZERO,
            fit: true,
            costs: true,
            drag: None,
            search: String::new(),
            picker: None,
            symbols: None,
            screens: None,
            bank: Default::default(),
            fonts: Default::default(),
            fits: [Fit::Good; 2],
            on_in: None,
            to_events: None,
        }
    }
}

#[cfg(test)]
impl View {
    /// The words of the frame and where its description sits, as they were read last.
    pub fn shown(&self) -> (Vec<String>, Option<[egui::Pos2; 4]>) {
        let s = self.screens.as_ref();
        (s.map(|s| s.words.clone()).unwrap_or_default(), s.and_then(|s| s.bottom.iter().find(|q| q.pane == "txt_pane")).map(|q| q.corners))
    }
}

fn picture(root: &Path, quad: Option<&String>) -> Option<PathBuf> {
    let name = quad?.trim_end_matches(".bflim").trim_end_matches(".png");
    Some(root.join("game_assets/textures/arcs/ui/panel_3d/panel_3d/timg").join(format!("{name}.png")))
}

impl Screens {
    fn load(root: &Path) -> Screens {
        let quads = |name: &str| {
            let path = root.join("game_assets/layouts/arcs/ui/panel_3d/panel_3d/blyt").join(name);
            let mut json: serde_json::Value = std::fs::read(path).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
            // the screens fade in: at rest their pieces are see-through (third byte of each)
            for s in json["raw_sections"].as_array_mut().into_iter().flatten() {
                let piece = matches!(s["magic"].as_str(), Some("pan1" | "pic1" | "txt1"));
                if let Some(hex) = s["payload_hex"].as_str().filter(|h| piece && h.is_ascii() && h.len() > 6) {
                    s["payload_hex"] = format!("{}ff{}", &hex[..4], &hex[6..]).into();
                }
            }
            layout_scene::build_in_arc(&json, "", None, &mut |_| None).quads
        };
        let conv = std::fs::read(root.join("game_data/packs/ui/panel_3d/panel_icon_conv.bxon")).unwrap_or_default();
        let icons = (0..=usize::from(START_ICON))
            .filter_map(|i| conv.get(0x2C + i * 22 + 8..0x2C + i * 22 + 16))
            .map(|r| {
                let v = |i: usize| f32::from(u16::from_le_bytes([r[2 * i], r[2 * i + 1]]));
                Rect::from_min_size(pos2(v(0), v(1)), vec2(v(2), v(3)))
            })
            .collect();
        let words = std::fs::read(crate::data::new_ids::table_path(root, "ui/panel_3d/panel_text")).map(|b| all_texts(&b)).unwrap_or_default();
        Screens { words, top: quads("common_3d_up_skill.bflyt.json"), bottom: quads("common_3d_lw_skill.bflyt.json"), icons }
    }
}

impl SkillsPanel {
    pub fn open(&mut self, who: usize, tile: usize) {
        if self.who != who {
            self.view.fit = true;
        }
        (self.who, self.tile, self.view.tab) = (who, Some(tile), Tab::Board);
    }

    pub(crate) fn shot_pick(&mut self) {
        if let Some(panel) = self.tile.and_then(|t| self.tile_at(self.who, t)).and_then(|t| t.panel) {
            self.open_picker(Goal::Tile(panel));
        }
    }

    /// A few changes near the Hero's start, for a look at them in the game.
    pub(crate) fn shot_test(&mut self) {
        let Some(t) = self.tile_at(0, 26) else { return };
        let near: Vec<(usize, usize)> = t.near.iter().filter_map(|n| Some((*n, self.tile_at(0, *n)?.panel?))).collect();
        let Some((at, panel)) = near.iter().copied().find(|(_, p)| matches!(self.give(*p), Give::Bonus(_))) else { return };
        if let Give::Bonus(b) = self.give(panel) {
            self.set_amount(b, 77, None);
        }
        self.set_cost(panel, 1, None);
        self.set_points(panel, 10, None);
        if let Some(p) = t.panel {
            self.set_mp(self.give(p), 9, None);
        }
        if let Some((_, other)) = near.iter().copied().find(|(n, _)| *n != at && self.tile_at(0, *n).is_some_and(|t| !t.secret)) {
            self.set_give(other, Give::Skill(20));
            self.set_cost(other, 1, None);
        }
        if let Some((n, _)) = near.iter().copied().find(|(n, _)| *n != at && self.tile_at(0, *n).is_some_and(|t| !t.secret)) {
            self.swap(0, at, n);
        }
        let late: Vec<usize> = self.tiles(0).iter().filter_map(|t| t.panel).filter(|p| self.waits(*p)).collect();
        for p in late {
            self.set_opens(p, None);
        }
        let erik: Vec<usize> = self.tiles(1).iter().filter_map(|t| t.panel).filter(|p| self.waits(*p)).collect();
        for p in erik.into_iter().step_by(2) {
            self.set_opens(p, None);
        }
        self.tile = Some(at);
    }

    pub(crate) fn shot_levels(&mut self, who: usize) {
        (self.who, self.view.tab) = (who, Tab::Levels);
    }

    pub(crate) fn shot_moment(&mut self) {
        if let Some(panel) = self.tile.and_then(|t| self.tile_at(self.who, t)).and_then(|t| t.panel) {
            let flag = super::editor::level_events::new_flag(&self.root, "Dragon defeated");
            self.set_opens(panel, u16::try_from(flag).ok());
            self.set_points(panel, 5, None);
        }
    }

    /// Skills and spells the Hero cannot have, for a fight and a level-up.
    pub(crate) fn shot_fight(&mut self) {
        let named = |p: &Self, n: &str| p.choices().into_iter().find(|g| !matches!(g, Give::Bonus(_)) && p.name(*g) == n);
        for (at, name) in [(26, "Cobra Strike"), (30, "Vamp"), (27, "Hustle Dance")] {
            if let (Some(panel), Some(give)) = (self.tile_at(0, at).and_then(|t| t.panel), named(self, name)) {
                self.set_give(panel, give);
                self.set_cost(panel, 1, None);
            } else {
                eprintln!("no {name}");
            }
        }
        if let Some(cobra) = named(self, "Cobra Strike") {
            self.set_weapon(cobra, 0);
        }
        let mut list = self.learned(0);
        for (name, level) in [("Kazing", 7), ("Evac", 50), ("Crack", 7)] {
            let Some(Give::Spell(s)) = named(self, name) else { continue };
            list.retain(|l| l.1 != s);
            list.push((level, s));
        }
        self.set_learned(0, list, None);
    }

    fn open_picker(&mut self, goal: Goal) {
        let list = self
            .choices()
            .into_iter()
            .filter(|g| matches!(goal, Goal::Tile(_)) || matches!(g, Give::Spell(_)))
            .map(|give| {
                let icon = self.users(give).first().and_then(|(w, at)| self.tile_at(*w, *at)).map(|t| t.icon);
                Choice { give, name: self.name(give), about: self.about(give).replace('\n', " "), owners: self.owners(give), icon }
            })
            .collect();
        self.view.picker = Some(Picker { goal, list, search: String::new(), kind: None, own: false });
    }

    /// A character's tiles that differ from the unchanged game.
    fn changes(&self, who: usize) -> usize {
        let was = self.retail_tiles(who);
        self.tiles(who).iter().filter(|t| self.is_changed(who, t, &was)).count()
    }
}

/// A cell of the tile sheet, or a symbol.
fn sheet(ctx: &egui::Context, bank: &mut LayoutTexBank, painter: &egui::Painter, path: &Path, uv: Rect, at: Rect, tint: Color32) {
    if let Some(id) = bank.get(ctx, path, CLEAR, Color32::WHITE, (0, 0), true, None) {
        painter.image(id, at, uv, tint);
    }
}

fn cell(ctx: &egui::Context, bank: &mut LayoutTexBank, painter: &egui::Painter, root: &Path, c: (u8, u8), at: Pos2, k: f32, tint: Color32) {
    let Some(path) = picture(root, Some(&"skill_up_panel_3d".to_string())) else { return };
    let uv = Rect::from_min_size(pos2(f32::from(c.0) / 8.0, f32::from(c.1) / 2.0), vec2(1.0 / 8.0, 0.5));
    sheet(ctx, bank, painter, &path, uv, Rect::from_center_size(at, Vec2::splat(TILE * k)), tint);
}

fn symbol(ctx: &egui::Context, v: &mut View, painter: &egui::Painter, root: &Path, icon: u8, at: Pos2, k: f32, tint: Color32) {
    let Some(r) = v.screens.as_ref().and_then(|s| s.icons.get(usize::from(icon))).copied() else { return };
    let uv = Rect::from_min_max((r.min.to_vec2() / 256.0).to_pos2(), (r.max.to_vec2() / 256.0).to_pos2());
    let path = root.join("game_assets/textures/ui/panel_3d/panel_icon.png");
    sheet(ctx, &mut v.bank, painter, &path, uv, Rect::from_center_size(at, r.size() * k), tint);
}

/// A tile with its symbol on it, for lists and buttons.
fn small_tile(ui: &mut egui::Ui, v: &mut View, root: &Path, icon: Option<u8>, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let k = size / 48.0;
    let ctx = ui.ctx().clone();
    let painter = ui.painter_at(rect.expand(6.0));
    cell(&ctx, &mut v.bank, &painter, root, OPEN, rect.center(), k, Color32::WHITE);
    if resp.hovered() {
        cell(&ctx, &mut v.bank, &painter, root, HOVER, rect.center(), k, Color32::WHITE);
    }
    if let Some(i) = icon {
        symbol(&ctx, v, &painter, root, i, rect.center(), k, Color32::WHITE);
    }
    resp
}

pub fn page(app: &mut ViewerApp, p: &mut SkillsPanel, ui: &mut egui::Ui) {
    let dirs = app.dirs.clone();
    p.ensure_loaded(&dirs);
    p.reread(&dirs);
    p.settle(history::control(ui.ctx()));
    if p.saving() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
    }
    if !p.ready() {
        widgets::empty_state(ui, Icon::Grid, "No skill panels", "The skill tables could not be read. Run the setup wizard to unpack the game's tables.");
        return;
    }
    if p.view.screens.is_none() {
        p.view.screens = Some(Screens::load(&dirs.root));
    }
    top_bar(p, ui, &dirs.root);
    list(p, ui, &dirs.root);
    match p.view.tab {
        Tab::Board => {
            form(app, p, ui, &dirs.root);
            egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::BG)).show(ui, |ui| board(app, p, ui, &dirs.root));
        }
        Tab::Levels => {
            egui::CentralPanel::default().show(ui, |ui| levels(p, ui));
        }
    }
    picker(p, ui.ctx(), &dirs.root);
    if let Some(level) = p.view.to_events.take() {
        app.go(crate::app::Section::Editor);
        if let Some(level) = level {
            app.panels.editor.request(&dirs.root, &level);
        } else if !app.panels.editor.has_level() {
            app.shell.pick_level();
        }
        super::editor::level_events::open_window(app, None, 0);
    }
}

fn top_bar(p: &mut SkillsPanel, ui: &mut egui::Ui, root: &Path) {
    egui::Panel::top("skills_bar").frame(egui::Frame::new().fill(theme::BG_RAISED).inner_margin(egui::Margin::symmetric(12, 7))).show(ui, |ui| {
        ui.horizontal(|ui| {
            for (tab, name, tip) in [(Tab::Board, "Skill panel", "What can be bought with skill points"), (Tab::Levels, "Spells by level", "What is learned on reaching a level")] {
                if ui.selectable_label(p.view.tab == tab, name).on_hover_text(tip).clicked() {
                    p.view.tab = tab;
                }
            }
            ui.add_space(10.0);
            if !p.status.is_empty() {
                ui.label(egui::RichText::new(&p.status).color(if p.status_bad { theme::ERR } else { theme::OK }).size(11.5));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (busy, unsaved) = (p.saving(), p.has_unsaved());
                let save = ui.add_enabled(unsaved && !busy, theme::save_button(if unsaved { p.steps().max(1) } else { 0 }, busy));
                if save.on_hover_text("Write the skills into the mod (Ctrl+S)").clicked() {
                    p.start_save(root);
                }
            });
        });
    });
}

fn list(p: &mut SkillsPanel, ui: &mut egui::Ui, root: &Path) {
    let panel = egui::Panel::left("skills_sidebar").resizable(true).default_size(230.0).size_range(190.0..=380.0);
    LIST_DOCK.show(ui, panel, |ui| {
        LIST_DOCK.header(ui, |_| {});
        ui.add_space(6.0);
        asset_chrome::search_bar(ui, &mut p.view.search, "Find a skill\u{2026}");
        ui.add_space(6.0);
        egui::ScrollArea::vertical().id_salt("skills_list").auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let words = p.view.search.trim().to_lowercase();
            if !words.is_empty() {
                found(p, ui, root, &words);
                return;
            }
            for (i, w) in PARTY.iter().enumerate() {
                let on = p.who == i;
                let line = if p.view.tab == Tab::Board {
                    let n = p.changes(i);
                    let tiles = p.tiles(i).len().saturating_sub(1);
                    if n == 0 { format!("{tiles} tiles") } else { format!("{tiles} tiles \u{b7} {n} changed") }
                } else {
                    let n = p.learned(i).len();
                    format!("{n} spell{}{}", if n == 1 { "" } else { "s" }, if p.learned(i) != p.retail_learned(i) { " \u{b7} changed" } else { "" })
                };
                let edge = if on { Stroke::new(1.5, theme::ACCENT) } else { Stroke::new(1.0, theme::BORDER) };
                let card = egui::Frame::new().fill(if on { theme::BG_SELECT } else { theme::BG_PANEL }).stroke(edge).corner_radius(5.0).inner_margin(egui::Margin::symmetric(9, 7));
                let resp = card.show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(egui::Label::new(egui::RichText::new(w.name).strong().size(13.0).color(theme::TEXT)).selectable(false));
                    ui.add(egui::Label::new(theme::faint_label(line)).truncate().selectable(false));
                });
                let resp = resp.response.interact(Sense::click());
                let resp = if w.file == "ex_sena" { resp.on_hover_text("The board Serena has after the story changes her. It shares some tiles with the first one.") } else { resp };
                if resp.clicked() && !on {
                    let first = p.tiles(i).iter().find(|t| t.panel.is_some()).map(|t| t.at);
                    let tab = p.view.tab;
                    p.open(i, first.unwrap_or(1));
                    p.view.tab = tab;
                }
            }
        });
    });
}

fn found(p: &mut SkillsPanel, ui: &mut egui::Ui, root: &Path, words: &str) {
    let mut hits = Vec::new();
    for w in 0..PARTY.len() {
        for t in p.tiles(w) {
            let Some(name) = t.panel.map(|n| p.name(p.give(n))).filter(|n| n.to_lowercase().contains(words)) else { continue };
            hits.push((w, t, name));
        }
    }
    if hits.is_empty() {
        ui.label(theme::faint_label("On no skill panel"));
    }
    for (w, t, name) in hits {
        ui.horizontal(|ui| {
            let icon = small_tile(ui, &mut p.view, root, Some(t.icon), 30.0);
            let label = ui
                .vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    let a = ui.add(egui::Label::new(egui::RichText::new(&name).color(theme::TEXT)).truncate().sense(Sense::click()));
                    let b = ui.add(egui::Label::new(theme::faint_label(PARTY[w].name)).sense(Sense::click()));
                    a | b
                })
                .inner;
            if (icon | label).clicked() {
                p.open(w, t.at);
            }
        });
    }
}

// ----------------------------------------------------------------------------------------- the board

/// A point of the game's upper screen on a canvas of another size: the border keeps its width, the middle stretches.
fn stretched(v: f32, half: f32, size: f32, k: f32) -> f32 {
    const EDGE: f32 = 32.0;
    if v.abs() > half - EDGE { v.signum() * (size / 2.0 - (half - v.abs()) * k) } else { v / (half - EDGE) * (size / 2.0 - EDGE * k) }
}

/// Fills the canvas without changing the shape of the game's background.
fn background(p: &mut SkillsPanel, painter: &egui::Painter, ctx: &egui::Context, rect: Rect, root: &Path) {
    let v = &mut p.view;
    let Some(q) = v.screens.as_ref().and_then(|s| s.top.iter().find(|q| q.pane == "background")) else { return };
    let s = (rect.width() / 400.0).max(rect.height() / 240.0);
    let mid = pos2((q.corners[0].x + q.corners[3].x) / 2.0, (q.corners[0].y + q.corners[3].y) / 2.0);
    let pts = q.corners.map(|c| rect.center() + vec2(c.x - mid.x, mid.y - c.y) * s);
    layout_canvas::paint_picture(ctx, painter, &mut v.bank, q, &pts, 1.0, picture(root, q.texture.as_ref()).as_deref(), None);
}

/// Over the tiles, as in the game.
fn frame(app: &mut ViewerApp, p: &mut SkillsPanel, painter: &egui::Painter, ctx: &egui::Context, rect: Rect, root: &Path) {
    let Some(screens) = p.view.screens.take() else { return };
    let k = (rect.width() / 400.0).min(rect.height() / 240.0).clamp(1.0, 1.6);
    let v = &mut p.view;
    for q in screens.top.iter().filter(|q| q.pane.starts_with("frame_")) {
        let pts = q.corners.map(|c| rect.center() + vec2(stretched(c.x, 200.0, rect.width(), k), -stretched(c.y, 120.0, rect.height(), k)));
        layout_canvas::paint_picture(ctx, painter, &mut v.bank, q, &pts, 1.0, picture(root, q.texture.as_ref()).as_deref(), None);
    }
    // the name plate slides in from the left, this far from where the layout has it
    const SLIDE: f32 = 122.0;
    let corner = rect.left_top();
    for q in screens.top.iter().filter(|q| q.pane == "plate_left" || q.pane == "txt_left") {
        let pts = q.corners.map(|c| corner + vec2(c.x + 200.0 + SLIDE, 120.0 - c.y) * k);
        let mut q = q.clone();
        if let Some(t) = q.text.as_mut() {
            t.text = PARTY[p.who].name.into();
            layout_canvas::paint_text(app, ctx, painter, &mut v.bank, &mut v.fonts, app.versions.text_engine, &q, &pts, k, 1.0);
        } else {
            layout_canvas::paint_picture(ctx, painter, &mut v.bank, &q, &pts, 1.0, picture(root, q.texture.as_ref()).as_deref(), None);
        }
    }
    v.screens = Some(screens);
}

fn board(app: &mut ViewerApp, p: &mut SkillsPanel, ui: &mut egui::Ui, root: &Path) {
    legend(p, ui);
    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let ctx = ui.ctx().clone();
    let tiles = p.tiles(p.who);
    if tiles.is_empty() || rect.width() < 40.0 || rect.height() < 40.0 {
        return;
    }
    let was = p.retail_tiles(p.who);

    let mut span = Rect::NOTHING;
    tiles.iter().for_each(|t| span.extend_with(pos2(t.pos[0], -t.pos[1])));
    let span = span.expand2(vec2(30.0, 30.0));
    if resp.double_clicked() {
        p.view.fit = true;
    }
    if p.view.fit {
        // room for the frame and the name plate
        p.view.zoom = ((rect.width() - 50.0) / span.width()).min((rect.height() - 60.0) / span.height()).clamp(0.4, 3.0);
        p.view.offset = -span.center().to_vec2() * p.view.zoom;
    }
    if resp.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            crate::ui::wheel_zoom(&mut p.view.zoom, &mut p.view.offset, scroll, rect.center(), ui.input(|i| i.pointer.hover_pos()));
            p.view.zoom = p.view.zoom.clamp(0.4, 4.0);
            p.view.fit = false;
        }
    }
    let k = p.view.zoom;
    let on_screen = |p: &SkillsPanel, t: &Tile| rect.center() + p.view.offset + vec2(t.pos[0], -t.pos[1]) * k;
    let under = |p: &SkillsPanel, at: Option<Pos2>| at.and_then(|m| tiles.iter().filter(|t| t.panel.is_some()).find(|t| on_screen(p, t).distance(m) < REACH * k)).cloned();
    let over = under(p, resp.hover_pos());

    if resp.drag_started() {
        p.view.drag = under(p, ui.input(|i| i.pointer.press_origin())).map(|t| t.at);
        if let Some(at) = p.view.drag {
            p.tile = Some(at);
        }
    }
    if resp.dragged() && p.view.drag.is_none() {
        p.view.offset += resp.drag_delta();
        p.view.fit = false;
    }
    if resp.clicked() && let Some(t) = &over {
        p.tile = Some(t.at);
    }
    let pointer = resp.interact_pointer_pos();
    let target = p.view.drag.and_then(|from| under(p, pointer).filter(|t| t.at != from));
    if resp.drag_stopped() && let Some(from) = p.view.drag.take() {
        if let Some(t) = &target {
            p.swap(p.who, from, t.at);
            p.tile = Some(t.at);
        }
        ctx.request_repaint();
        return;
    }

    background(p, &painter, &ctx, rect, root);
    for t in &tiles {
        let at = on_screen(p, t);
        let Some(panel) = t.panel else {
            symbol(&ctx, &mut p.view, &painter, root, START_ICON, at, k, Color32::WHITE);
            continue;
        };
        let waits = p.late(p.who, panel);
        let lifted = p.view.drag == Some(t.at);
        let fade = if lifted { Color32::from_white_alpha(90) } else { Color32::WHITE };
        cell(&ctx, &mut p.view.bank, &painter, root, if t.secret || waits { CLOSED } else { OPEN }, at, k, fade);
        // the symbols are dark, made for the bright tile
        let tint = if t.secret || waits { Color32::from_rgb(0xd8, 0xc8, 0xa8) } else { fade };
        if t.secret || waits {
            light_symbol(&ctx, &mut p.view, &painter, root, t.icon, at, k, tint);
        } else {
            symbol(&ctx, &mut p.view, &painter, root, t.icon, at, k, tint);
        }
        let glow = if target.as_ref().is_some_and(|x| x.at == t.at) || p.tile == Some(t.at) {
            Some(GLOW)
        } else if over.as_ref().is_some_and(|x| x.at == t.at) {
            Some(HOVER)
        } else {
            None
        };
        if p.tile == Some(t.at) {
            cell(&ctx, &mut p.view.bank, &painter, root, OUTLINE, at, k, Color32::WHITE);
        }
        if let Some(g) = glow {
            cell(&ctx, &mut p.view.bank, &painter, root, g, at, k, Color32::WHITE);
        }
    }
    for t in &tiles {
        if let Some(panel) = t.panel {
            marks(p, &painter, t, panel, on_screen(p, t), k, p.is_changed(p.who, t, &was));
        }
    }
    if let (Some(from), Some(m)) = (p.view.drag, pointer)
        && let Some(t) = tiles.iter().find(|t| t.at == from) {
            cell(&ctx, &mut p.view.bank, &painter, root, OPEN, m, k, Color32::from_white_alpha(210));
            symbol(&ctx, &mut p.view, &painter, root, t.icon, m, k, Color32::WHITE);
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        }
    frame(app, p, &painter, &ctx, rect, root);

    if let Some(panel) = over.as_ref().filter(|_| p.view.drag.is_none()).and_then(|t| t.panel) {
        let give = p.give(panel);
        resp.on_hover_ui_at_pointer(|ui| {
            ui.set_max_width(260.0);
            ui.label(egui::RichText::new(p.name(give)).strong().color(theme::TEXT));
            ui.label(theme::dim_label(p.about(give).replace('\n', " ")));
            ui.label(theme::faint_label(format!("{} \u{b7} drag onto another tile to trade places", points(p.cost(panel)))));
        });
    }
}

fn unit(n: u8) -> &'static str {
    if n == 1 { " point" } else { " points" }
}

fn points(n: u8) -> String {
    format!("{n} skill point{}", if n == 1 { "" } else { "s" })
}

/// The symbols are black; on a closed tile they get a light copy so that they can be read.
#[allow(clippy::too_many_arguments)]
fn light_symbol(ctx: &egui::Context, v: &mut View, painter: &egui::Painter, root: &Path, icon: u8, at: Pos2, k: f32, tint: Color32) {
    let Some(r) = v.screens.as_ref().and_then(|s| s.icons.get(usize::from(icon))).copied() else { return };
    let uv = Rect::from_min_max((r.min.to_vec2() / 256.0).to_pos2(), (r.max.to_vec2() / 256.0).to_pos2());
    let path = root.join("game_assets/textures/ui/panel_3d/panel_icon.png");
    // black becomes the tint
    if let Some(id) = v.bank.get(ctx, &path, Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 0), Color32::WHITE, (0, 0), true, None) {
        painter.image(id, Rect::from_center_size(at, r.size() * k), uv, Color32::WHITE);
    }
}

fn badge(painter: &egui::Painter, at: Pos2, k: f32, text: &str, fill: Color32, ink: Color32) {
    let font = FontId::proportional((8.5 * k).clamp(8.0, 20.0));
    let g = painter.layout_no_wrap(text.into(), font, ink);
    let r = Rect::from_center_size(at, g.size() + vec2(5.0, 0.0) * k.min(1.6));
    painter.rect_filled(r, r.height() / 2.0, fill);
    painter.galley(r.center() - g.size() / 2.0, g, ink);
}

const DARK: Color32 = Color32::from_rgba_premultiplied(17, 10, 7, 215);

fn clock(painter: &egui::Painter, c: Pos2, k: f32) {
    let line = Stroke::new(1.2, theme::INFO);
    painter.circle(c, 5.0 * k, DARK, line);
    painter.line_segment([c, c + vec2(0.0, -3.2) * k], line);
    painter.line_segment([c, c + vec2(2.4, 0.0) * k], line);
}

fn marks(p: &SkillsPanel, painter: &egui::Painter, t: &Tile, panel: usize, at: Pos2, k: f32, changed: bool) {
    let dark = DARK;
    if p.view.costs {
        badge(painter, at + vec2(0.0, 16.0) * k, k, &p.cost(panel).to_string(), dark, Color32::from_rgb(0xff, 0xe9, 0xc0));
    }
    if t.secret {
        badge(painter, at + vec2(-13.0, -13.0) * k, k, "?", Color32::from_rgb(0x4f, 0xc9, 0xb0), dark);
    }
    if p.late(p.who, panel) {
        clock(painter, at + vec2(13.0, -13.0) * k, k);
    }
    if p.points(panel) > 0 {
        badge(painter, at + vec2(12.0, -15.0) * k, k, &format!("+{}", p.points(panel)), theme::OK, dark);
    }
    if changed {
        painter.circle(at + vec2(0.0, -19.0) * k, (2.6 * k).max(3.0), theme::ACCENT, Stroke::new(1.0, dark));
    }
}

fn legend(p: &mut SkillsPanel, ui: &mut egui::Ui) {
    egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 6)).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut p.view.costs, "Prices").on_hover_text("Skill points a tile costs");
            let mut sign = |mark: &str, color: Color32, text: &str, tip: &str| {
                ui.add_space(6.0);
                if mark.is_empty() {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                    clock(ui.painter(), r.center(), 1.1);
                } else {
                    ui.label(egui::RichText::new(mark).strong().color(color));
                }
                ui.label(theme::faint_label(text)).on_hover_text(tip);
            };
            sign("?", Color32::from_rgb(0x4f, 0xc9, 0xb0), "secret tile", "The player sees a question mark until four tiles around it are learned");
            if p.tiles(p.who).iter().filter_map(|t| t.panel).any(|n| p.late(p.who, n)) {
                sign("", theme::INFO, "opens later", "Hidden or dark until a certain moment of the story");
            }
            sign("+", theme::OK, "skill points back", "Learning it gives the character skill points back");
            sign("\u{25cf}", theme::ACCENT, "changed by your mod", "Different from the unchanged game");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::btn_small(ui, "Fit").on_hover_text("Show the whole board (double-click)").clicked() {
                    p.view.fit = true;
                }
                if widgets::btn_small(ui, "Game size").on_hover_text("As big as in the game, at the selected tile").clicked() {
                    p.view.fit = false;
                    p.view.zoom = 2.0;
                    let at = p.tile.and_then(|t| p.tile_at(p.who, t)).map_or([0.0; 2], |t| t.pos);
                    p.view.offset = -vec2(at[0], -at[1]) * 2.0;
                }
            });
        });
    });
}

// ----------------------------------------------------------------------------------------- the selected tile

/// The upper half of the game's lower screen for this tile.
fn lower_screen(app: &mut ViewerApp, p: &mut SkillsPanel, ui: &mut egui::Ui, root: &Path, tile: &Tile, give: Give) {
    let k = (ui.available_width() / 320.0).min(1.6);
    let (rect, _) = ui.allocate_exact_size(vec2(320.0, 126.0) * k, Sense::hover());
    let painter = ui.painter_at(rect);
    let ctx = ui.ctx().clone();
    let title = p.group(p.who, give).and_then(|g| p.groups(p.who).into_iter().find(|x| x.0 == g)).map(|g| g.1).unwrap_or_default();
    let closed = tile.secret || tile.panel.is_some_and(|n| p.late(p.who, n));
    let mp = p.mp(give);
    let words = p.view.screens.as_ref().map(|s| s.words.clone()).unwrap_or_default();
    let text = |pane: &str| match pane {
        "txt_title" => Some(title.clone()),
        "txt_skill" => Some(p.name(give)),
        "txt_pane" => Some(p.about(give)),
        "txt_panel1_r" => Some(words.get(if closed { 2 } else { 1 }).cloned().unwrap_or_default()),
        "txt_panel2_r" => Some(mp.map_or("-".into(), |m| m.to_string())),
        _ => None,
    };
    let mut quads = Vec::new();
    for q in p.view.screens.iter().flat_map(|s| &s.bottom) {
        // the title slides in from above
        let slide = if ["title_plate", "txt_title", "frame_mask"].contains(&q.pane.as_str()) { 29.0 } else { 0.0 };
        let show = ["background_l", "background_r", "plate_base", "plate_framel", "plate_framer", "frame_top", "title_plate"].contains(&q.pane.as_str());
        let mut q = q.clone();
        if q.text.is_some() {
            // these two say the same for every skill: as the layout of the game version has them
            if !matches!(q.pane.as_str(), "txt_panel1_l" | "txt_panel2_l") {
                let Some(new) = text(&q.pane) else { continue };
                if let Some(t) = q.text.as_mut() {
                    t.text = new;
                }
            }
        } else if !show {
            continue;
        }
        quads.push((q.corners.map(|c| rect.left_top() + vec2(c.x + 160.0, 120.0 - (c.y - slide)) * k), q));
    }
    let engine = app.versions.text_engine;
    let v = &mut p.view;
    for (pts, q) in &quads {
        if q.text.is_some() {
            if let Some(i) = ["txt_skill", "txt_pane"].iter().position(|n| *n == q.pane) {
                v.fits[i] = layout_canvas::text_fit(root, &mut v.fonts, engine, q);
            }
            layout_canvas::paint_text(app, &ctx, &painter, &mut v.bank, &mut v.fonts, engine, q, pts, k, 1.0);
        } else {
            layout_canvas::paint_picture(&ctx, &painter, &mut v.bank, q, pts, 1.0, picture(root, q.texture.as_ref()).as_deref(), None);
        }
    }
}

fn form(app: &mut ViewerApp, p: &mut SkillsPanel, ui: &mut egui::Ui, root: &Path) {
    let panel = egui::Panel::right("skills_form").resizable(true).default_size(380.0).size_range(330.0..=560.0);
    FORM_DOCK.show(ui, panel, |ui| {
        FORM_DOCK.header(ui, |_| {});
        let Some((tile, panel)) = p.tile.and_then(|t| p.tile_at(p.who, t)).and_then(|t| Some((t.clone(), t.panel?))) else {
            widgets::empty_state(ui, Icon::Grid, "No tile selected", "Click a tile of the board.");
            return;
        };
        egui::ScrollArea::vertical().id_salt("skills_form_scroll").auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(4.0);
            let give = p.give(panel);
            lower_screen(app, p, ui, root, &tile, give);
            ui.add_space(8.0);
            tile_form(p, ui, root, &tile, panel, give);
            ui.add_space(12.0);
        });
    });
}

fn row(ui: &mut egui::Ui, label: &str, tip: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(28.0);
        ui.allocate_ui_with_layout(vec2(118.0, 28.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(118.0);
            ui.label(theme::dim_label(label)).on_hover_text(tip);
        });
        add(ui);
    });
}

/// A number with a way back to the original. `Some`: the new value, and the control it was typed into.
fn number(ui: &mut egui::Ui, id: (&str, usize), value: i64, range: std::ops::RangeInclusive<i64>, was: Option<i64>, suffix: &str) -> Option<(i64, Option<egui::Id>)> {
    let mut v = value;
    let resp = ui.push_id(id, |ui| ui.add_sized([92.0, 22.0], egui::DragValue::new(&mut v).range(range).speed(0.2).suffix(suffix))).inner;
    if let Some(w) = was.filter(|w| *w != value)
        && small_icon_button(ui, Icon::Undo, true, &format!("Back to the original: {w}")).clicked() {
            return Some((w, None));
        }
    (v != value).then_some((v, Some(resp.id)))
}

/// Name or description of what is on the tile, for the whole game.
fn text_field(p: &mut SkillsPanel, ui: &mut egui::Ui, give: Give, about: bool) {
    let Some(text) = p.typed(give, about) else { return };
    let mut new = text.clone();
    let mut control = None;
    let was = p.retail_typed(give, about).filter(|w| *w != text);
    let (label, tip) = if about { ("Description", "The text in the frame above") } else { ("Name", "Everywhere the game names it: menus and battles, also when monsters use it") };
    row(ui, label, tip, |ui| {
        let w = ui.available_width() - if was.is_some() { 30.0 } else { 0.0 };
        let id = ("skill_text", about, format!("{give:?}"));
        let edit = if about { egui::TextEdit::multiline(&mut new).desired_rows(3) } else { egui::TextEdit::singleline(&mut new) };
        control = Some(ui.push_id(id, |ui| ui.add(edit.desired_width(w))).inner.id);
        if let Some(w) = &was
            && small_icon_button(ui, Icon::Undo, true, &format!("Back to the original: {w}")).clicked() {
                (new, control) = (w.clone(), None);
            }
    });
    if new != text {
        p.set_text(give, about, &new, control);
    }
    if !about && text.trim().is_empty() {
        ui.label(egui::RichText::new("Without a name the game shows an empty line.").color(theme::WARN).size(12.0));
    }
    let long = match p.view.fits[usize::from(about)] {
        Fit::Good => "",
        Fit::Tiny => "Long text: the game draws it very small.",
        Fit::TooLong => "Too long: it does not fit into the frame of the game.",
    };
    if was.is_some() && !long.is_empty() {
        ui.label(egui::RichText::new(long).color(theme::WARN).size(12.0));
    }
    let same = p.same_text(give, about);
    if !same.is_empty() {
        let what = if about { "description" } else { "name" };
        ui.label(theme::faint_label(format!("The game uses the same {what} for {}.", same.join(", "))));
    }
    let filled: Vec<String> = [(AMOUNT, "the number below"), (WEAPON, "the weapon's name")].iter().filter(|(k, _)| text.contains(k)).map(|(k, w)| format!("{w} in place of {k}")).collect();
    if !filled.is_empty() {
        ui.label(theme::faint_label(format!("The game puts {}.", filled.join(" and "))));
    }
}

fn tile_form(p: &mut SkillsPanel, ui: &mut egui::Ui, root: &Path, tile: &Tile, panel: usize, give: Give) {
    let who = p.who;
    ui.horizontal(|ui| {
        if small_tile(ui, &mut p.view, root, Some(tile.icon), 40.0).on_hover_text("Choose another symbol").clicked() {
            p.view.symbols = Some(ui.min_rect());
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.add(egui::Label::new(egui::RichText::new(p.name(give)).strong().size(15.0).color(theme::TEXT)).truncate());
            ui.horizontal(|ui| {
                if widgets::btn_small(ui, "Replace\u{2026}").on_hover_text("Put another skill, spell or bonus on this tile").clicked() {
                    p.open_picker(Goal::Tile(panel));
                }
                let changed = p.is_changed(who, tile, &p.retail_tiles(who));
                if changed && widgets::btn_small(ui, "Restore original").on_hover_text("This tile as the unchanged game has it. If it was moved, it trades places back.").clicked() {
                    p.original(who, tile.at);
                }
            });
        });
    });
    symbols(p, ui, root, panel, tile.icon);
    ui.add_space(6.0);
    ui.spacing_mut().item_spacing.y = 6.0;

    if let Some(w) = p.strange_weapon(who, give) {
        let name = PARTY[who].name;
        ui.label(egui::RichText::new(format!("{name} cannot use this without {w}, and has no skills for them in the game. Give {name} a weapon of that kind, or change \"Needs\" below.")).color(theme::WARN).size(12.0));
    }
    let owners = p.owners(give);
    if !matches!(give, Give::Bonus(_)) && !owners.contains(&who) && !owners.is_empty() {
        let names: Vec<&str> = owners.iter().map(|w| PARTY[*w].name).collect();
        ui.label(theme::faint_label(format!("In the original game only {} can learn this. Try it in a fight once.", names.join(" and "))));
    }
    if let Some(other) = p.shared_with(who, panel) {
        ui.label(theme::faint_label(format!("The same tile is on the panel of {other}. What it gives and costs changes there too.")));
    }

    text_field(p, ui, give, false);
    text_field(p, ui, give, true);

    let was = p.retail_cost(panel);
    row(ui, "Price", "Skill points to learn it", |ui| {
        if let Some((v, c)) = number(ui, ("cost", panel), p.cost(panel).into(), 0..=255, was, unit(p.cost(panel))) {
            p.set_cost(panel, v as u8, c);
        }
    });
    match give {
        Give::Bonus(b) => {
            row(ui, "Amount", "How big the bonus is", |ui| {
                if let Some((v, c)) = number(ui, ("amount", b.into()), p.amount(b).into(), -999..=999, Some(p.retail_amount(b).into()), "") {
                    p.set_amount(b, v as i16, c);
                }
            });
            if p.retail_amount(b) < 0 {
                ui.label(theme::faint_label("Below zero: that much less damage."));
            }
            if p.fixed_name(b) && p.amount(b) != p.retail_amount(b) {
                ui.label(theme::faint_label("The name of this bonus is a fixed text: it does not follow the amount."));
            }
        }
        _ => {
            if let Some(mp) = p.mp(give) {
                row(ui, "MP cost", "For everyone who has it, in every place of the game", |ui| {
                    if let Some((v, c)) = number(ui, ("mp", panel), mp.into(), 0..=255, p.retail_mp(give).map(i64::from), " MP") {
                        p.set_mp(give, v as u8, c);
                    }
                });
            }
        }
    }
    if let Some(now) = p.weapon(give) {
        row(ui, "Needs", "What has to be equipped to use the skill, by everyone who has it", |ui| {
            let word = |p: &SkillsPanel, w: u8| Some(p.weapon_name(w)).filter(|n| !n.is_empty()).unwrap_or("Nothing").to_string();
            let mut new = None;
            egui::ComboBox::from_id_salt("skill_weapon").selected_text(word(p, now)).width(180.0).height(400.0).show_ui(ui, |ui| {
                for w in std::iter::once(0xFF).chain(0..WEAPONS) {
                    if ui.selectable_label(w == now, word(p, w)).clicked() && w != now {
                        new = Some(w);
                    }
                }
            });
            if let Some(w) = p.retail_weapon(give).filter(|w| *w != now)
                && small_icon_button(ui, Icon::Undo, true, &format!("Back to the original: {}", word(p, w))).clicked() {
                    new = Some(w);
                }
            if let Some(w) = new {
                p.set_weapon(give, w);
            }
        });
    }
    let users: Vec<&str> = p.users(give).into_iter().filter(|u| *u != (who, tile.at)).filter(|(w, at)| p.tile_at(*w, *at).is_some_and(|t| t.panel != Some(panel))).map(|(w, _)| PARTY[w].name).collect();
    if !users.is_empty() {
        let what = match give {
            Give::Bonus(_) => "amount, name and description count",
            Give::Skill(_) => "name, description, MP cost and weapon count",
            Give::Spell(_) => "name, description and MP cost count",
        };
        ui.label(theme::faint_label(format!("Also on the panel of {}: {what} there too.", users.join(", "))));
    }
    row(ui, "Group", "The title over the skill, and the count the game shows for it", |ui| {
        let groups = p.groups(who);
        let now = p.group(who, give);
        let name = groups.iter().find(|g| Some(g.0) == now).map_or("None", |g| g.1.as_str()).to_string();
        egui::ComboBox::from_id_salt("skill_group").selected_text(name).width(180.0).show_ui(ui, |ui| {
            for (g, name) in &groups {
                if ui.selectable_label(Some(*g) == now, name).clicked() && Some(*g) != now {
                    p.set_group(who, give, *g);
                }
            }
        });
    });
    row(ui, "Refund", "Skill points the character gets back at once for learning the tile. Each board has one tile with 10.", |ui| {
        if let Some((v, c)) = number(ui, ("points", panel), p.points(panel).into(), 0..=255, p.retail_points(panel), unit(p.points(panel))) {
            p.set_points(panel, v as u8, c);
        }
    });
    if p.points(panel) > 0 {
        ui.label(theme::faint_label("The character gets these skill points back at once for learning the tile."));
    }

    ui.add_space(4.0);
    opens(p, ui, root, panel);
    let mut secret = tile.secret;
    if widgets::toggle_switch(ui, "Secret tile", &mut secret, true).changed() || secret != tile.secret {
        p.set_secret(who, tile.at, secret);
    }
    if tile.secret && tile.near.len() < 4 {
        ui.label(egui::RichText::new(format!("Only {} tiles are around it, so it can never open: a secret tile needs four.", tile.near.len())).color(theme::WARN).size(12.0));
    } else {
        ui.label(theme::faint_label("The player sees a question mark until four tiles around it are learned. Other tiles need only one. The game has these numbers built in."));
    }
    ui.add_space(4.0);
    match p.words(who, tile.at) {
        Some(text) => {
            ui.label(theme::dim_label("When it is learned, the game says"));
            let mut new = text.clone();
            let resp = ui.push_id(("words", who, tile.at), |ui| ui.add(egui::TextEdit::multiline(&mut new).desired_rows(2).desired_width(f32::INFINITY))).inner;
            if new != text {
                p.set_words(who, tile.at, &new, Some(resp.id));
            }
        }
        None => {
            ui.label(theme::faint_label("When it is learned, the game names it in its usual message."));
        }
    }
}

/// When the tile opens: from the start, at one of the game's moments, or with a flag of the user's own events.
fn opens(p: &mut SkillsPanel, ui: &mut egui::Ui, root: &Path, panel: usize) {
    use super::editor::level_events::{flag_names, new_flag, set_flag_name};
    let now = p.opens(p.who, panel);
    let names = flag_names(root);
    let own = |f: &u16| !MOMENTS.iter().any(|m| m.0.contains(f));
    let mut new = None;
    row(ui, "Opens", "Before that the player cannot learn the tile: it is hidden or dark", |ui| {
        let r = egui::ComboBox::from_id_salt("skill_opens").selected_text(moment(now, &names)).width(200.0).truncate().height(460.0).show_ui(ui, |ui| {
            ui.set_min_width(330.0);
            if ui.selectable_label(now.is_none(), moment(None, &names)).clicked() {
                new = Some(None);
            }
            ui.add_space(4.0);
            ui.label(theme::faint_label("Moments of the game's story"));
            for (flags, text) in MOMENTS {
                let on = now.is_some_and(|f| flags.contains(&f));
                if ui.selectable_label(on, text).clicked() && !on {
                    // two flags of one moment: the tile keeps the one it had
                    new = Some(Some(p.retail_opens(panel).filter(|f| flags.contains(f)).unwrap_or(flags[0])));
                }
            }
            ui.add_space(4.0);
            ui.label(theme::faint_label("Your own events"));
            for (id, name) in names.iter().filter_map(|(id, n)| Some((u16::try_from(*id).ok().filter(own)?, n))) {
                if ui.selectable_label(now == Some(id), name).on_hover_text(format!("flag {id}")).clicked() {
                    new = Some(Some(id));
                }
            }
            if ui.button("+ New moment").on_hover_text("A switch of your own, which one of your events turns on").clicked() {
                let taken = names.values().collect::<Vec<_>>();
                let name = (1..).map(|i| format!("My moment {i}")).find(|n| !taken.contains(&n)).unwrap_or_default();
                new = Some(u16::try_from(new_flag(root, &name)).ok());
                ui.close();
            }
        });
        r.response.on_hover_text(moment(now, &names));
        let was = p.retail_opens(panel);
        if now != was && new.is_none() && small_icon_button(ui, Icon::Undo, true, &format!("Back to the original: {}", moment(was, &names))).clicked() {
            new = Some(was);
        }
    });
    if let Some(flag) = now.filter(own) {
        row(ui, "", "", |ui| {
            let mut name = names.get(&flag.into()).cloned().unwrap_or_default();
            if ui.add(egui::TextEdit::singleline(&mut name).hint_text("e.g. Dragon defeated").desired_width(200.0)).changed() {
                set_flag_name(root, flag.into(), &name);
            }
        });
        let name = names.get(&flag.into()).cloned().unwrap_or_else(|| moment(Some(flag), &names));
        event_card(p, ui, root, flag, &name);
    }
    if p.closes(panel) {
        ui.label(theme::faint_label("While Erik is without his memory (act 2), the game hides his whole board."));
    }
    if let Some(flag) = new {
        p.set_opens(panel, flag);
    }
}

/// How an event of the user's own opens the tile, and the way to it.
fn event_card(p: &mut SkillsPanel, ui: &mut egui::Ui, root: &Path, flag: u16, name: &str) {
    let now = ui.input(|i| i.time);
    if p.view.on_in.as_ref().is_none_or(|(f, at, _)| *f != flag || now - at > 2.0) {
        p.view.on_in = Some((flag, now, super::editor::level_events::levels_turning_on(root, flag.into())));
    }
    let level = p.view.on_in.as_ref().and_then(|x| x.2.first().cloned());
    let (edge, more) = if level.is_some() { (theme::OK, p.view.on_in.as_ref().map_or(0, |x| x.2.len() - 1)) } else { (theme::INFO, 0) };
    ui.add_space(4.0);
    let frame = egui::Frame::new().fill(theme::BG_RAISED).stroke(Stroke::new(1.0, edge.gamma_multiply(0.5))).corner_radius(6.0);
    frame.inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        if let Some(level) = &level {
            let place = super::level_kind::readable_level(level, false);
            let others = if more > 0 { format!(" and {more} more") } else { String::new() };
            ui.label(egui::RichText::new("An event opens this tile").strong().color(theme::TEXT));
            ui.add_space(2.0);
            ui.label(theme::dim_label(format!("It is in {place}{others}.")));
            ui.add_space(8.0);
            if widgets::btn(ui, "Edit that event\u{2026}").on_hover_text("Opens the level and its events").clicked() {
                p.view.to_events = Some(Some(level.clone()));
            }
            return;
        }
        ui.label(egui::RichText::new("No event opens this tile yet").strong().color(theme::TEXT));
        ui.add_space(2.0);
        ui.label(theme::dim_label("Until one does, the tile stays closed. You make events in the Level Editor."));
        ui.add_space(6.0);
        if widgets::btn(ui, "Go to the events\u{2026}").on_hover_text("Opens the Level Editor with the Events window").clicked() {
            p.view.to_events = Some(None);
        }
        ui.add_space(8.0);
        let steps = [
            "Open the level where it should happen.".to_string(),
            "In the Events window, click \"+ New event\" and choose what starts it: talking to someone, entering the level or walking into a place.".to_string(),
            format!("Click \"+ Add step\", choose \"Turn a flag on or off\" and pick \"{name}\". To open the tile after a won fight, set it at \"Winning turns on\" of the battle step instead."),
            "Save to mod. The tile opens as soon as the event has run.".to_string(),
        ];
        for (i, text) in steps.iter().enumerate() {
            ui.horizontal_top(|ui| {
                ui.label(egui::RichText::new(format!("{}.", i + 1)).strong().color(theme::INFO));
                ui.add(egui::Label::new(theme::dim_label(text)).wrap());
            });
            ui.add_space(2.0);
        }
    });
    ui.add_space(6.0);
}

fn symbols(p: &mut SkillsPanel, ui: &mut egui::Ui, root: &Path, panel: usize, now: u8) {
    let Some(under) = p.view.symbols else { return };
    let mut open = true;
    AppWindow::popover("skill_symbols", "Symbol", under).width(370.0).show(ui.ctx(), &mut open, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
            for i in 0..START_ICON {
                let resp = small_tile(ui, &mut p.view, root, Some(i), 40.0);
                if i == now {
                    ui.painter().circle_stroke(resp.rect.center(), 20.0, Stroke::new(2.0, theme::ACCENT));
                }
                if resp.clicked() {
                    p.set_icon(panel, i);
                    p.view.symbols = None;
                }
            }
        });
    });
    if !open {
        p.view.symbols = None;
    }
}

// ----------------------------------------------------------------------------------------- choosing

fn picker(p: &mut SkillsPanel, ctx: &egui::Context, root: &Path) {
    let Some(mut w) = p.view.picker.take() else { return };
    let (mut open, mut picked) = (true, None);
    let name = PARTY[p.who].name;
    let title = match w.goal {
        Goal::Tile(_) => "What the tile gives",
        Goal::Level(Some(_)) => "Another spell",
        Goal::Level(None) => "Add a spell",
    };
    AppWindow::modal("skills_pick", title).subtitle(name).width(640.0).show(ctx, &mut open, |ui| {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut w.search).hint_text("Search\u{2026}").desired_width(220.0)).request_focus();
            if matches!(w.goal, Goal::Tile(_)) {
                for (k, label) in [(None, "All"), (Some(0), "Skills"), (Some(1), "Spells"), (Some(2), "Bonuses")] {
                    if ui.selectable_label(w.kind == k, label).clicked() {
                        w.kind = k;
                    }
                }
            }
            ui.checkbox(&mut w.own, format!("Only {name}'s")).on_hover_text("What this character has in the original game");
        });
        ui.add_space(6.0);
        let q = w.search.trim().to_lowercase();
        let kind = |g: Give| match g {
            Give::Skill(_) => 0,
            Give::Spell(_) => 1,
            Give::Bonus(_) => 2,
        };
        let shown: Vec<usize> = (0..w.list.len())
            .filter(|i| {
                let c = &w.list[*i];
                w.kind.is_none_or(|k| k == kind(c.give)) && (!w.own || c.owners.contains(&p.who)) && (q.is_empty() || c.name.to_lowercase().contains(&q) || c.about.to_lowercase().contains(&q))
            })
            .collect();
        egui::ScrollArea::vertical().max_height(440.0).min_scrolled_height(440.0).auto_shrink([false, true]).show_rows(ui, 40.0, shown.len(), |ui, rows| {
            for i in rows {
                let c = &w.list[shown[i]];
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(rect, 5.0, theme::BG_HOVER);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let mut line = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(4.0, 2.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
                let tile = small_tile(&mut line, &mut p.view, root, c.icon, 34.0);
                line.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(egui::RichText::new(&c.name).strong().color(theme::TEXT)).selectable(false));
                        let who: Vec<&str> = c.owners.iter().map(|o| PARTY[*o].name).collect();
                        let who = if who.is_empty() { "used by nobody".into() } else { who.join(", ") };
                        ui.add(egui::Label::new(theme::faint_label(who)).truncate().selectable(false));
                    });
                    ui.add(egui::Label::new(theme::dim_label(&c.about)).truncate().selectable(false));
                });
                if (resp | tile).clicked() {
                    picked = Some(c.give);
                }
            }
        });
        if shown.is_empty() {
            ui.label(theme::faint_label("Nothing with that name."));
        }
    });
    let Some(give) = picked else {
        if open {
            p.view.picker = Some(w);
        }
        return;
    };
    match (w.goal, give) {
        (Goal::Tile(panel), give) => p.set_give(panel, give),
        (Goal::Level(line), Give::Spell(s)) => {
            let mut list = p.learned(p.who);
            match line {
                Some(i) if i < list.len() => list[i].1 = s,
                _ => list.push((list.last().map_or(1, |l| l.0), s)),
            }
            p.set_learned(p.who, list, None);
        }
        _ => {}
    }
}

// ----------------------------------------------------------------------------------------- spells by level

fn levels(p: &mut SkillsPanel, ui: &mut egui::Ui) {
    let who = p.who;
    let list = p.learned(who);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(PARTY[who].name).strong().size(18.0).color(theme::TEXT));
        ui.label(theme::dim_label(if list.is_empty() { "learns no spells on reaching a level" } else { "learns these spells on reaching a level" }));
        ui.label(theme::faint_label("\u{b7} skills are bought with skill points instead:"));
        if ui.link("Skill panel").clicked() {
            p.view.tab = Tab::Board;
        }
    });
    ui.add_space(8.0);
    let mut new = None;
    let mut mp = None;
    egui::ScrollArea::vertical().id_salt("skills_levels").auto_shrink([false, false]).show(ui, |ui| {
        ui.set_max_width(ui.available_width().min(760.0));
        widgets::form_card(ui, "Spells by level", |ui| {
            if list.is_empty() {
                let (name, also) = (PARTY[who].name, p.tiles(who).iter().filter_map(|t| t.panel).any(|n| matches!(p.give(n), Give::Spell(_))));
                ui.label(theme::dim_label(if !p.retail_learned(who).is_empty() {
                    format!("{name} learns no spells in your mod.")
                } else if also {
                    format!("{name} learns no spells by level in the original game, only on the skill panel.")
                } else {
                    format!("{name} learns no spells in the original game, only skills. You can add spells here.")
                }));
            }
            // on two levels, a spell is learned on the first
            let mut seen = BTreeMap::new();
            for (i, (level, spell)) in list.iter().copied().enumerate() {
                let give = Give::Spell(spell);
                let twice = seen.insert(spell, level).is_some();
                ui.horizontal(|ui| {
                    ui.set_min_height(28.0);
                    ui.add_sized([36.0, 28.0], egui::Label::new(theme::dim_label("Level")));
                    let mut v = level;
                    let resp = ui.push_id(("level", who, spell, twice), |ui| ui.add_sized([56.0, 22.0], egui::DragValue::new(&mut v).range(1..=TOP_LEVEL).speed(0.1))).inner;
                    if v != level {
                        let mut l = list.clone();
                        l[i].0 = v;
                        new = Some((l, Some(resp.id)));
                    }
                    let width = (ui.available_width() - 190.0).max(90.0);
                    ui.allocate_ui_with_layout(vec2(width, 28.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let name = egui::Label::new(egui::RichText::new(p.name(give)).strong().color(theme::TEXT)).truncate();
                        ui.add(name).on_hover_text(p.about(give).replace('\n', " "));
                        if twice {
                            ui.label(egui::RichText::new("twice").color(theme::WARN)).on_hover_text("This spell is in the list already");
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if small_icon_button(ui, Icon::Delete, true, "Do not learn it").clicked() {
                            let mut l = list.clone();
                            l.remove(i);
                            new = Some((l, None));
                        }
                        if widgets::btn_small(ui, "Swap").on_hover_text("Learn another spell on this level").clicked() {
                            p.open_picker(Goal::Level(Some(i)));
                        }
                        if let Some(m) = p.mp(give)
                            && let Some(n) = number(ui, ("level_mp", i), m.into(), 0..=255, p.retail_mp(give).map(i64::from), " MP") {
                                mp = Some((give, n));
                            }
                    });
                });
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if widgets::btn_secondary(ui, "Add spell", Some(Icon::Plus), true).clicked() {
                    p.open_picker(Goal::Level(None));
                }
                let was = p.retail_learned(who);
                if was != list && widgets::btn_small(ui, "Original spells").on_hover_text("The levels of the unchanged game. MP costs stay as they are.").clicked() {
                    new = Some((was, None));
                }
            });
            ui.add_space(4.0);
            ui.label(theme::faint_label("The MP cost counts for everyone who has the spell."));
        });
    });
    if let Some((l, c)) = new {
        p.set_learned(who, l, c);
    }
    if let Some((give, (v, c))) = mp {
        p.set_mp(give, v as u8, c);
    }
}
