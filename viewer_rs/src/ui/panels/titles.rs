//! Dedicated Titles & Accolades Editor backed by `gamecmn/achievement.json`
//! (300 Accolades, including 22 unused slots) and `gamecmn/another_name_*.json`
//! (party member character titles).

use std::path::Path;
use std::sync::mpsc::Receiver;

use eframe::egui;

use crate::data::table_save::{Rescue, TableSave};
use crate::app::ViewerApp;
use crate::data::tables::{TableDoc, Value};
use crate::theme;
use crate::ui::panels::asset_chrome;

const LIST_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::left("accolades_sidebar", "Accolades", crate::ui::icons::Icon::Tree);
const CHAR_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::left("char_titles_sidebar", "Character titles", crate::ui::icons::Icon::Tree);

const ACHIEVEMENT_REL: &str = "gamecmn/achievement.json";

const CHARACTER_TITLE_TABLES: &[(&str, &str)] = &[
    ("Hero", "gamecmn/another_name_hero.json"),
    ("Erik", "gamecmn/another_name_camu.json"),
    ("Veronica", "gamecmn/another_name_veronica.json"),
    ("Serena", "gamecmn/another_name_sena.json"),
    ("Serena (Act 2)", "gamecmn/another_name_ex_sena.json"),
    ("Sylvando", "gamecmn/another_name_sylvia.json"),
    ("Jade", "gamecmn/another_name_martina.json"),
    ("Rab", "gamecmn/another_name_rou.json"),
    ("Hendrik", "gamecmn/another_name_graig.json"),
];

const COND_TYPES: &[(u8, &str)] = &[
    (2, "Total accolades acquired"),
    (3, "Special / Forge / Mastery milestone"),
    (4, "Story milestone ID"),
    (5, "Quests completed"),
    (6, "Battles won"),
    (7, "Pep powers performed"),
    (8, "Monsters defeated"),
    (9, "Monster species defeated"),
    (14, "Camps made"),
    (15, "Inn stays"),
    (17, "Pots / barrels smashed"),
    (20, "Item types collected"),
    (22, "Herbal items used"),
    (23, "Mini medals found"),
    (24, "Medal albums completed"),
    (26, "Total gold acquired"),
    (27, "Gold held on hand"),
    (28, "Gold stored in bank"),
    (29, "Gold spent at once"),
    (38, "Hero skill panels activated"),
    (39, "Erik skill panels activated"),
    (40, "Veronica skill panels activated"),
    (41, "Serena skill panels activated"),
    (42, "Sylvando skill panels activated"),
    (43, "Rab skill panels activated"),
    (44, "Jade skill panels activated"),
    (45, "Hendrik skill panels activated"),
    (54, "Casino tokens held"),
    (55, "Poker games played"),
    (58, "Roulette games played"),
    (61, "Slot machine plays"),
    (71, "Items forged"),
    (73, "Items reworked"),
    (108, "Tockles found"),
    (110, "Tockle hats collected"),
];

fn cond_label(t: u8) -> String {
    COND_TYPES
        .iter()
        .find(|(k, _)| *k == t)
        .map(|(_, n)| n.to_string())
        .unwrap_or_else(|| format!("Type {t}"))
}

fn pill(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.16))
        .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.45)))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).color(color).size(10.5).strong());
        });
}

fn card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    crate::ui::widgets::form_card(ui, title, body);
}

fn filter_chip(ui: &mut egui::Ui, selected: bool, label: &str) -> bool {
    let fill = if selected { theme::ACCENT.gamma_multiply(0.20) } else { theme::BG_RAISED };
    let stroke = if selected {
        egui::Stroke::new(1.0, theme::ACCENT)
    } else {
        egui::Stroke::new(1.0, theme::BORDER)
    };
    let text_col = if selected { theme::ACCENT } else { theme::TEXT_DIM };
    ui.add(
        egui::Button::new(egui::RichText::new(label).size(11.0).color(text_col))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(12.0),
    )
    .clicked()
}

fn paint_medal(painter: &egui::Painter, c: egui::Pos2, color: egui::Color32) {
    use egui::{pos2, Shape, Stroke};
    let s = Stroke::new(1.8, color);
    painter.circle_filled(pos2(c.x, c.y - 4.0), 11.0, color.gamma_multiply(0.18));
    painter.circle_stroke(pos2(c.x, c.y - 4.0), 11.0, s);
    painter.circle_stroke(pos2(c.x, c.y - 4.0), 6.0, Stroke::new(1.2, color.gamma_multiply(0.75)));
    painter.add(Shape::line(
        vec![
            pos2(c.x - 5.5, c.y + 6.0),
            pos2(c.x - 8.5, c.y + 17.0),
            pos2(c.x, c.y + 13.0),
            pos2(c.x + 8.5, c.y + 17.0),
            pos2(c.x + 5.5, c.y + 6.0),
        ],
        s,
    ));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SubTab {
    Accolades,
    CharacterTitles,
}

#[derive(Default)]
struct AccDrafts {
    row: Option<usize>,
    name: String,
    display_name: String,
    description: String,
}

pub struct TitlesPanel {
    tab: SubTab,
    pub(super) doc: Option<TableDoc>,
    loaded: bool,
    selected: usize,
    search: String,
    cat_filter: Option<u8>,
    unused_only: bool,
    drafts: AccDrafts,
    /// the condition field being dragged or typed in: its changes are one undo step
    cond_control: Option<egui::Id>,

    // New accolade modal
    new_open: bool,
    new_name: String,
    new_desc: String,

    // Character titles sub-tab
    char_idx: usize,
    char_doc: Option<TableDoc>,
    char_loaded_idx: Option<usize>,
    char_selected: usize,
    char_draft_name: String,
    char_draft_row: Option<usize>,

    // Save state
    save_job: Option<Receiver<Result<String, String>>>,
    status: String,
    status_bad: bool,
}

impl Default for TitlesPanel {
    fn default() -> Self {
        Self {
            tab: SubTab::Accolades,
            doc: None,
            loaded: false,
            selected: 0,
            search: String::new(),
            cat_filter: None,
            unused_only: false,
            drafts: AccDrafts::default(),
            cond_control: None,
            new_open: false,
            new_name: String::new(),
            new_desc: String::new(),
            char_idx: 0,
            char_doc: None,
            char_loaded_idx: None,
            char_selected: 0,
            char_draft_name: String::new(),
            char_draft_row: None,
            save_job: None,
            status: String::new(),
            status_bad: false,
        }
    }
}

impl TitlesPanel {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn has_unsaved(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.unsaved())
            || self.char_doc.as_ref().is_some_and(|d| d.unsaved())
    }

    pub(crate) fn rescue(&self) -> Vec<Rescue> {
        self.doc.iter().chain(&self.char_doc).filter_map(|d| d.rescue()).collect()
    }

    pub(crate) fn put_back(&mut self, dirs: &crate::utils::Dirs, t: &Rescue) -> Result<(), String> {
        self.ensure_loaded(dirs);
        if let Some(i) = CHARACTER_TITLE_TABLES.iter().position(|(_, rel)| *rel == t.rel) {
            self.char_doc = TableDoc::open(dirs, &t.rel);
            (self.char_idx, self.char_loaded_idx) = (i, Some(i));
            (self.char_selected, self.char_draft_row) = (0, None);
            return self.char_doc.as_mut().ok_or("the table does not open")?.put_back(t);
        }
        self.doc.as_mut().ok_or("the table does not open")?.put_back(t)
    }

    fn front_doc(&self) -> Option<&TableDoc> {
        match self.tab {
            SubTab::Accolades => self.doc.as_ref(),
            SubTab::CharacterTitles => self.char_doc.as_ref(),
        }
    }

    pub fn can_undo(&self) -> bool {
        self.front_doc().is_some_and(|d| d.can_undo())
    }

    pub fn can_redo(&self) -> bool {
        self.front_doc().is_some_and(|d| d.can_redo())
    }

    pub fn modified_cells(&self) -> usize {
        self.doc.as_ref().map_or(0, |d| d.edit_count())
            + self.char_doc.as_ref().map_or(0, |d| d.edit_count())
    }

    pub(super) fn ensure_loaded(&mut self, dirs: &crate::utils::Dirs) {
        if !self.loaded {
            self.loaded = true;
            self.doc = TableDoc::open(dirs, ACHIEVEMENT_REL);
        }
        if self.tab == SubTab::CharacterTitles && self.char_loaded_idx != Some(self.char_idx) {
            let rel = CHARACTER_TITLE_TABLES[self.char_idx].1;
            self.char_doc = TableDoc::open(dirs, rel);
            self.char_loaded_idx = Some(self.char_idx);
            self.char_selected = 0;
            self.char_draft_row = None;
        }
    }

    fn str_val(&self, row: usize, field: &str) -> String {
        let Some(doc) = self.doc.as_ref() else { return String::new() };
        let Some(f) = doc.field(field) else { return String::new() };
        doc.text_value(row, f)
    }

    fn int_val(&self, row: usize, field: &str) -> i64 {
        let Some(doc) = self.doc.as_ref() else { return 0 };
        let Some(f) = doc.field(field) else { return 0 };
        match doc.value(row, f) {
            Value::Int(v) => v,
            _ => 0,
        }
    }

    fn set_str(&mut self, row: usize, field: &str, v: &str) {
        if let Some(doc) = self.doc.as_mut()
            && let Some(f) = doc.field(field).cloned()
                && let Err(e) = doc.set(row, &f, &Value::Text(v.to_string())) {
                    self.status = e;
                    self.status_bad = true;
                }
    }

    fn set_int(&mut self, row: usize, field: &str, v: i64) {
        if let Some(doc) = self.doc.as_mut()
            && let Some(f) = doc.field(field).cloned()
                && let Err(e) = doc.set(row, &f, &Value::Int(v)) {
                    self.status = e;
                    self.status_bad = true;
                }
    }

    /// Reads the 8-byte unlock condition records pointed to by `row + 0x00` (count u32, rel_ptr u32).
    /// Returns `(abs_offset, cond_type_u8, target_u32)` for each condition.
    pub(super) fn read_conditions(&self, row: usize) -> Vec<(usize, u8, u32)> {
        let Some(doc) = self.doc.as_ref() else { return Vec::new() };
        let row_off = 0x2C + row * 24;
        let bytes = &doc.bytes;
        if row_off + 8 > bytes.len() {
            return Vec::new();
        }
        let count = u32::from_le_bytes(bytes[row_off..row_off + 4].try_into().unwrap()) as usize;
        let rel = u32::from_le_bytes(bytes[row_off + 4..row_off + 8].try_into().unwrap()) as usize;
        if count == 0 || rel == 0 || count > 64 {
            return Vec::new();
        }
        let base = row_off + 4 + rel;
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let off = base + i * 8;
            if off + 8 > bytes.len() {
                break;
            }
            let ty = bytes[off];
            let val = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().unwrap());
            out.push((off, ty, val));
        }
        out
    }

    pub(super) fn write_condition(&mut self, abs_off: usize, ty: u8, val: u32, control: Option<egui::Id>) {
        if let Some(doc) = self.doc.as_mut()
            && let Some(old) = doc.bytes.get(abs_off..abs_off + 8) {
                let mut new = old.to_vec();
                new[0] = ty;
                new[4..].copy_from_slice(&val.to_le_bytes());
                doc.write_raw(abs_off, &new, Vec::new());
                if control.is_some() && control == self.cond_control {
                    doc.join_last();
                }
                self.cond_control = control;
            }
    }

    /// Replace a row's condition array in `achievement.bxon` by appending a new
    /// 4-byte-aligned block of 8-byte condition records `[ty, '@', '@', '@', val_le]`
    /// and updating the row's `(count, rel_ptr)` header at `0x2C + row * 24`.
    pub(super) fn set_conditions(&mut self, row: usize, conds: &[(u8, u32)]) {
        let Some(doc) = self.doc.as_mut() else { return };
        let row_off = 0x2C + row * 24;
        if row_off + 8 > doc.bytes.len() {
            return;
        }
        if conds.is_empty() {
            doc.write_raw(row_off, &[0; 8], Vec::new());
            return;
        }
        let mut tail = vec![b'@'; doc.bytes.len().next_multiple_of(4) - doc.bytes.len()];
        // every block starts with this mark; without it a text in front of the list would not end there
        tail.extend_from_slice(b"&&&&");
        let target = doc.bytes.len() + tail.len();
        for &(ty, val) in conds {
            tail.push(ty);
            tail.extend_from_slice(b"@@@");
            tail.extend_from_slice(&val.to_le_bytes());
        }
        let rel = target.wrapping_sub(row_off + 4) as u32;
        let head = [(conds.len() as u32).to_le_bytes(), rel.to_le_bytes()].concat();
        doc.write_raw(row_off, &head, tail);
    }

    fn unused_slots(&self) -> Vec<usize> {
        let Some(doc) = self.doc.as_ref() else { return Vec::new() };
        (0..doc.row_count())
            .filter(|&r| {
                let dn = self.str_val(r, "display_name");
                let id = self.int_val(r, "id");
                dn.trim().is_empty() || dn == "Unused" || dn == "\u{672a}\u{4f7f}\u{7528}" || id == 0
            })
            .collect()
    }

    pub(crate) fn shot_new(&mut self) {
        self.new_name.clear();
        self.new_desc.clear();
        self.new_open = true;
    }

    fn next_free_id(&self) -> i64 {
        let Some(doc) = self.doc.as_ref() else { return 301 };
        (0..doc.row_count())
            .map(|r| self.int_val(r, "id"))
            .max()
            .unwrap_or(300)
            + 1
    }

    fn create_accolade(&mut self, slot: usize, name: &str, desc: &str) {
        let new_id = self.next_free_id();
        self.set_str(slot, "name", name);
        self.set_str(slot, "display_name", name);
        self.set_str(slot, "description", desc);
        self.set_int(slot, "id", new_id);
        self.set_int(slot, "category", 0);
        // Attach a clean default unlock condition (e.g., 1 battle won) so the new accolade is immediately configurable
        self.set_conditions(slot, &[(6, 1)]);
        self.selected = slot;
        self.drafts.row = None;
        self.status = format!("Added {name}. Choose how the player earns it, then save.");
        self.status_bad = false;
    }

    fn sync_drafts(&mut self) {
        if self.drafts.row != Some(self.selected) {
            let r = self.selected;
            self.drafts = AccDrafts {
                row: Some(r),
                name: self.str_val(r, "name"),
                display_name: self.str_val(r, "display_name"),
                description: self.str_val(r, "description"),
            };
        }
        if self.tab == SubTab::CharacterTitles && self.char_draft_row != Some(self.char_selected) {
            self.char_draft_row = Some(self.char_selected);
            self.char_draft_name = self
                .char_doc
                .as_ref()
                .and_then(|d| d.field("name").map(|f| d.text_value(self.char_selected, f)))
                .unwrap_or_default();
        }
    }

    pub(super) fn start_save(&mut self, root: &Path) {
        let mut to_save: Vec<TableSave> = Vec::new();
        if let Some(doc) = self.doc.as_ref()
            && doc.unsaved() {
                to_save.push(doc.save());
            }
        if let Some(doc) = self.char_doc.as_ref().filter(|d| d.unsaved()) {
            to_save.push(doc.save());
        }
        if to_save.is_empty() {
            return;
        }
        for save in &to_save {
            if let Err(e) = save.write_copy(root) {
                self.status = e;
                self.status_bad = true;
                return;
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.save_job = Some(rx);
        self.status = "Saving to the mod\u{2026}".into();
        self.status_bad = false;
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            for save in to_save {
                let rel = save.rel.clone();
                if let Err(e) = save.run(&root) {
                    let _ = tx.send(Err(format!("Saving did not work ({rel}): {e}")));
                    return;
                }
            }
            let _ = tx.send(Ok("Saved to the mod".into()));
        });
    }

    /// Why the last save did not work.
    pub fn save_error(&self) -> Option<&str> {
        self.status_bad.then_some(self.status.as_str())
    }

    pub fn saving(&self) -> bool {
        self.save_job.is_some()
    }

    pub(crate) fn poll_save(&mut self) {
        if let Some(res) = crate::ui::quit::finished(&mut self.save_job) {
                match res {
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
    }
}

pub fn save_active(app: &mut ViewerApp) {
    if app.panels.titles.save_job.is_none() && app.panels.titles.has_unsaved() {
        let root = app.dirs.root.clone();
        app.panels.titles.start_save(&root);
    }
}

pub fn undo_active(app: &mut ViewerApp) {
    match app.panels.titles.tab {
        SubTab::Accolades => {
            if let Some(d) = app.panels.titles.doc.as_mut() {
                d.undo();
                app.panels.titles.drafts.row = None;
                app.panels.titles.cond_control = None;
            }
        }
        SubTab::CharacterTitles => {
            if let Some(d) = app.panels.titles.char_doc.as_mut() {
                d.undo();
                app.panels.titles.char_draft_row = None;
            }
        }
    }
}

pub fn redo_active(app: &mut ViewerApp) {
    match app.panels.titles.tab {
        SubTab::Accolades => {
            if let Some(d) = app.panels.titles.doc.as_mut() {
                d.redo();
                app.panels.titles.drafts.row = None;
            }
        }
        SubTab::CharacterTitles => {
            if let Some(d) = app.panels.titles.char_doc.as_mut() {
                d.redo();
                app.panels.titles.char_draft_row = None;
            }
        }
    }
}

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    if app.panels.titles.cond_control != crate::ui::history::control(ui.ctx()) {
        app.panels.titles.cond_control = None;
    }
    let dirs = app.dirs.clone();
    app.panels.titles.ensure_loaded(&dirs);
    app.panels.titles.poll_save();
    if app.panels.titles.save_job.is_some() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
    }

    // Top sub-tab bar
    egui::Panel::top("titles_subtabs")
        .frame(egui::Frame::new().fill(theme::BG_RAISED).inner_margin(egui::Margin::symmetric(12, 7)))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if filter_chip(ui, app.panels.titles.tab == SubTab::Accolades, "Accolades") {
                    app.panels.titles.tab = SubTab::Accolades;
                }
                if filter_chip(ui, app.panels.titles.tab == SubTab::CharacterTitles, "Character Titles") {
                    app.panels.titles.tab = SubTab::CharacterTitles;
                    app.panels.titles.ensure_loaded(&dirs);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let busy = app.panels.titles.save_job.is_some();
                    let mods = app.panels.titles.modified_cells();
                    let unsaved = app.panels.titles.has_unsaved();
                    if ui
                        .add_enabled(!busy && unsaved, theme::save_button(if unsaved { mods.max(1) } else { 0 }, busy))
                        .on_hover_text("Write the titles into the mod (Ctrl+S)")
                        .clicked()
                    {
                        let root = app.dirs.root.clone();
                        app.panels.titles.start_save(&root);
                    }
                    if mods > 0 && crate::ui::widgets::btn_danger(ui, "Revert").clicked() {
                        if let Some(d) = app.panels.titles.doc.as_mut() {
                            d.revert();
                        }
                        if let Some(d) = app.panels.titles.char_doc.as_mut() {
                            d.revert();
                        }
                        app.panels.titles.drafts.row = None;
                        app.panels.titles.char_draft_row = None;
                    }
                });
            });
            if !app.panels.titles.status.is_empty() {
                ui.add_space(3.0);
                let col = if app.panels.titles.status_bad { theme::ERR } else { theme::OK };
                ui.label(egui::RichText::new(&app.panels.titles.status).color(col).size(11.5));
            }
        });

    app.panels.titles.sync_drafts();

    match app.panels.titles.tab {
        SubTab::Accolades => show_accolades(app, ui),
        SubTab::CharacterTitles => show_character_titles(app, ui, &dirs),
    }
}

fn new_window(p: &mut TitlesPanel, ctx: &egui::Context) {
    let free = p.unused_slots();
    let (mut open, mut create, mut cancel) = (true, false, false);
    crate::ui::window::AppWindow::modal("titles_new", "Create new accolade").width(460.0).show(ctx, &mut open, |ui| {
        ui.label(theme::dim_label("Name"));
        ui.add_space(3.0);
        ui.add(egui::TextEdit::singleline(&mut p.new_name).hint_text("e.g. Friend of Slimes").desired_width(f32::INFINITY));
        ui.add_space(8.0);
        ui.label(theme::dim_label("Description"));
        ui.add_space(3.0);
        ui.add(egui::TextEdit::multiline(&mut p.new_desc).hint_text("e.g. Awarded for sparing a hundred slimes.").desired_rows(2).desired_width(f32::INFINITY));
        ui.add_space(8.0);
        ui.label(theme::faint_label("Next you choose what the player has to do for it. Until then, winning one battle is enough."));
        ui.add_space(4.0);
        ui.label(match free.len() {
            0 => egui::RichText::new("The game has room for 300 accolades, and all of them are taken. Change one of the accolades in the list instead.").color(theme::WARN).size(12.0),
            1 => theme::faint_label("The game has room for one more accolade."),
            n => theme::faint_label(format!("The game has room for {n} more accolades.")),
        });
        ui.add_space(12.0);
        let named = !p.new_name.trim().is_empty();
        crate::ui::widgets::button_row(ui, |ui| {
            create = ui.add_enabled(named && !free.is_empty(), theme::filled_button("Create accolade", theme::ACCENT)).clicked();
            cancel = crate::ui::widgets::btn(ui, "Cancel").clicked();
            if !named && !free.is_empty() {
                ui.label(theme::faint_label("Give it a name first"));
            }
        });
    });
    if let Some(&slot) = free.first().filter(|_| create) {
        let (name, desc) = (p.new_name.trim().to_string(), p.new_desc.trim().to_string());
        p.create_accolade(slot, &name, &desc);
    }
    p.new_open = open && !cancel && !create;
}

fn show_accolades(app: &mut ViewerApp, ui: &mut egui::Ui) {
    if app.panels.titles.doc.is_none() {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("Could not open gamecmn/achievement.json."));
        });
        return;
    }

    if app.panels.titles.new_open {
        new_window(&mut app.panels.titles, ui.ctx());
    }

    let total = app.panels.titles.doc.as_ref().map_or(0, |d| d.row_count());
    let panel = egui::Panel::left("accolades_sidebar")
        .resizable(true)
        .default_size(295.0)
        .size_range(230.0..=440.0);
    LIST_DOCK.show(ui, panel, |ui| {
            LIST_DOCK.header(ui, |ui| {
                if ui
                    .add(theme::new_button("Accolade"))
                    .on_hover_text("Add an accolade of your own")
                    .clicked()
                {
                    app.panels.titles.shot_new();
                }
            });
            ui.add_space(6.0);
            asset_chrome::search_bar(ui, &mut app.panels.titles.search, "Filter accolades\u{2026}");
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                if filter_chip(ui, app.panels.titles.cat_filter.is_none() && !app.panels.titles.unused_only, "All") {
                    app.panels.titles.cat_filter = None;
                    app.panels.titles.unused_only = false;
                }
                if filter_chip(ui, app.panels.titles.cat_filter == Some(1) && !app.panels.titles.unused_only, "Story") {
                    app.panels.titles.cat_filter = Some(1);
                    app.panels.titles.unused_only = false;
                }
                if filter_chip(ui, app.panels.titles.cat_filter == Some(0) && !app.panels.titles.unused_only, "Standard") {
                    app.panels.titles.cat_filter = Some(0);
                    app.panels.titles.unused_only = false;
                }
                if filter_chip(ui, app.panels.titles.unused_only, "Free") {
                    app.panels.titles.unused_only = true;
                    app.panels.titles.cat_filter = None;
                }
            });
            ui.add_space(4.0);
            ui.separator();

            let q = app.panels.titles.search.trim().to_lowercase();
            let cf = app.panels.titles.cat_filter;
            let uo = app.panels.titles.unused_only;
            let mut rows = Vec::new();
            for r in 0..total {
                let dn = app.panels.titles.str_val(r, "display_name");
                let id = app.panels.titles.int_val(r, "id");
                let cat = app.panels.titles.int_val(r, "category") as u8;
                let is_unused = dn.trim().is_empty() || dn == "Unused" || id == 0;
                if uo != is_unused {
                    continue;
                }
                if let Some(c) = cf
                    && cat != c {
                        continue;
                    }
                if !q.is_empty() {
                    let desc = app.panels.titles.str_val(r, "description").to_lowercase();
                    if !dn.to_lowercase().contains(&q) && !desc.contains(&q) && !r.to_string().contains(&q) && !id.to_string().contains(&q) {
                        continue;
                    }
                }
                rows.push((r, dn, id, is_unused));
            }
            ui.label(theme::faint_label(if uo { format!("{} free", rows.len()) } else { format!("{} accolades", rows.len()) }));
            ui.add_space(2.0);
            egui::ScrollArea::vertical()
                .id_salt("acc_list_scroll")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for (r, dn, id, is_unused) in rows {
                        let sel = app.panels.titles.selected == r;
                        let dirty = app.panels.titles.doc.as_ref().is_some_and(|d| d.row_has_changes(r));
                        let fill = if sel { theme::BG_SELECT } else { theme::BG_PANEL };
                        let stroke = if sel {
                            egui::Stroke::new(1.5, theme::ACCENT)
                        } else if dirty {
                            egui::Stroke::new(1.0, theme::ACCENT_DIM)
                        } else {
                            egui::Stroke::new(1.0, theme::BORDER)
                        };
                        let resp = egui::Frame::new()
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(5.0)
                            .inner_margin(egui::Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    let title = if is_unused { "Free for a new accolade" } else { dn.as_str() };
                                    let mut rt = egui::RichText::new(title).size(12.5);
                                    if is_unused {
                                        rt = rt.color(theme::TEXT_FAINT).italics();
                                    } else {
                                        rt = rt.color(theme::TEXT).strong();
                                    }
                                    ui.add(egui::Label::new(rt).truncate());
                                    if dirty {
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.label(egui::RichText::new("\u{25cf}").color(theme::ACCENT).size(10.0));
                                        });
                                    }
                                });
                                ui.add_space(2.0);
                                let line = if is_unused { "Not used by the game".to_string() } else { app.panels.titles.str_val(r, "description").split_whitespace().collect::<Vec<_>>().join(" ") };
                                ui.add(egui::Label::new(theme::faint_label(line)).truncate());
                            })
                            .response
                            .interact(egui::Sense::click())
                            .on_hover_text(format!("Entry {r} in the game's list, number {id}"));
                        if resp.clicked() {
                            app.panels.titles.selected = r;
                            app.panels.titles.drafts.row = None;
                        }
                    }
                });
        });

    egui::CentralPanel::default().show(ui, |ui| {
        let row = app.panels.titles.selected;
        egui::ScrollArea::vertical()
            .id_salt("acc_detail_scroll")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(1560.0));
                let title = app.panels.titles.str_val(row, "display_name");
                let desc = app.panels.titles.str_val(row, "description");
                let cat = app.panels.titles.int_val(row, "category");
                let medal_col = if cat == 1 { theme::ACCENT } else { theme::INFO };

                // Live Accolade Ribbon Preview Card
                egui::Frame::new()
                    .fill(theme::BG_RAISED)
                    .stroke(egui::Stroke::new(1.5, medal_col.gamma_multiply(0.55)))
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (mrect, _) = ui.allocate_exact_size(egui::vec2(40.0, 44.0), egui::Sense::hover());
                            paint_medal(ui.painter(), mrect.center(), medal_col);
                            ui.add_space(6.0);
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    let shown = if title.trim().is_empty() { "(Untitled Accolade)" } else { title.as_str() };
                                    ui.label(egui::RichText::new(shown).strong().size(18.0).color(medal_col));
                                    ui.add_space(6.0);
                                    pill(ui, if cat == 1 { "Story Milestone" } else { "Standard" }, medal_col);
                                });
                                ui.add_space(4.0);
                                let dtxt = if desc.trim().is_empty() {
                                    "No description set.".to_string()
                                } else {
                                    desc.replace('\n', " ")
                                };
                                ui.label(egui::RichText::new(dtxt).color(theme::TEXT).size(12.5));
                            });
                        });
                    });

                ui.add_space(10.0);
                // Wide windows: the title (left) beside what unlocks it (right)
                let mut cols = crate::ui::widgets::FormColumns::new(ui, 1180.0, 880.0);

                // Identity Card
                card(cols.next_left(), "Title Identity", |ui| {
                    egui::Grid::new("acc_ident_grid")
                        .num_columns(2)
                        .spacing([12.0, 8.0])
                        .show(ui, |ui| {
                            ui.label(theme::dim_label("Display Title"));
                            if ui.add(egui::TextEdit::singleline(&mut app.panels.titles.drafts.display_name).desired_width(340.0)).changed() {
                                let v = app.panels.titles.drafts.display_name.clone();
                                app.panels.titles.set_str(row, "display_name", &v);
                                app.panels.titles.drafts.name = v.clone();
                                app.panels.titles.set_str(row, "name", &v);
                            }
                            ui.end_row();

                            ui.label(theme::dim_label("Second name"));
                            if ui.add(egui::TextEdit::singleline(&mut app.panels.titles.drafts.name).desired_width(340.0)).changed() {
                                let v = app.panels.titles.drafts.name.clone();
                                app.panels.titles.set_str(row, "name", &v);
                            }
                            ui.end_row();

                            ui.label(theme::dim_label("Number"));
                            ui.horizontal(|ui| {
                                let mut id = app.panels.titles.int_val(row, "id").clamp(0, 65535);
                                if ui.add(egui::DragValue::new(&mut id).range(0..=65535)).changed() {
                                    app.panels.titles.set_int(row, "id", id);
                                }
                                ui.label(theme::faint_label("0 turns the title off"));
                                ui.add_space(12.0);
                                ui.label(theme::dim_label("Category"));
                                let mut cat_v = app.panels.titles.int_val(row, "category").clamp(0, 1);
                                egui::ComboBox::from_id_salt("acc_cat")
                                    .selected_text(if cat_v == 1 { "Story milestone" } else { "Standard accolade" })
                                    .show_ui(ui, |ui| {
                                        if ui.selectable_value(&mut cat_v, 0, "Standard accolade").clicked() {
                                            app.panels.titles.set_int(row, "category", 0);
                                        }
                                        if ui.selectable_value(&mut cat_v, 1, "Story milestone").clicked() {
                                            app.panels.titles.set_int(row, "category", 1);
                                        }
                                    });
                            });
                            ui.end_row();
                        });

                    ui.add_space(6.0);
                    ui.label(theme::dim_label("Description"));
                    if ui
                        .add(egui::TextEdit::multiline(&mut app.panels.titles.drafts.description).desired_rows(3).desired_width(f32::INFINITY))
                        .changed()
                    {
                        let v = app.panels.titles.drafts.description.clone();
                        app.panels.titles.set_str(row, "description", &v);
                    }
                });

                // Unlock Conditions Card
                card(cols.next_right(), "Unlock Condition(s)", |ui| {
                    let conds = app.panels.titles.read_conditions(row);
                    let mut remove_idx: Option<usize> = None;
                    let mut add_cond = false;
                    if conds.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(theme::faint_label("No unlock conditions attached yet."));
                            if ui.add(egui::Button::new("+ Add Condition")).clicked() {
                                add_cond = true;
                            }
                        });
                    } else {
                        for (ci, &(off, mut ty, mut val)) in conds.iter().enumerate() {
                            let mut edited = false;
                            egui::Frame::new()
                                .fill(theme::BG_RAISED)
                                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                                .corner_radius(5.0)
                                .inner_margin(egui::Margin::same(10))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal_wrapped(|ui| {
                                        pill(ui, &format!("Condition {}", ci + 1), theme::OK);
                                        egui::ComboBox::from_id_salt(("acc_cond_ty", row, ci))
                                            .selected_text(cond_label(ty))
                                            .width(260.0)
                                            .show_ui(ui, |ui| {
                                                for &(k, name) in COND_TYPES {
                                                    if ui.selectable_value(&mut ty, k, name).on_hover_text(format!("Condition type {k}")).clicked() {
                                                        edited = true;
                                                    }
                                                }
                                            });
                                        ui.label(theme::dim_label("Raw ID:"));
                                        let mut raw_ty = ty as i32;
                                        if ui.add(egui::DragValue::new(&mut raw_ty).range(0..=255)).changed() {
                                            ty = raw_ty as u8;
                                            edited = true;
                                        }
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if crate::ui::widgets::btn_danger_small(ui, "Remove").on_hover_text("Remove this unlock condition").clicked() {
                                                remove_idx = Some(ci);
                                            }
                                        });
                                    });
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        ui.add_sized([110.0, 18.0], egui::Label::new(theme::dim_label("Target / Count")));
                                        let mut v64 = val as i64;
                                        if ui.add(egui::DragValue::new(&mut v64).range(0..=999_999_999)).changed() {
                                            val = v64 as u32;
                                            edited = true;
                                        }
                                        ui.label(theme::faint_label("Required count or milestone ID"));
                                    });
                                });
                            ui.add_space(4.0);
                            if edited {
                                app.panels.titles.write_condition(off, ty, val, crate::ui::history::control(ui.ctx()));
                            }
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.add(egui::Button::new("+ Add Condition")).clicked() {
                                add_cond = true;
                            }
                            ui.label(theme::faint_label("All conditions must be met for the accolade to unlock."));
                        });
                    }

                    if add_cond {
                        let mut next: Vec<(u8, u32)> = conds.iter().map(|&(_, ty, val)| (ty, val)).collect();
                        next.push((6, 1));
                        app.panels.titles.set_conditions(row, &next);
                    } else if let Some(ri) = remove_idx {
                        let mut next: Vec<(u8, u32)> = conds.iter().map(|&(_, ty, val)| (ty, val)).collect();
                        if ri < next.len() {
                            next.remove(ri);
                            app.panels.titles.set_conditions(row, &next);
                        }
                    }
                });
                cols.finish(ui);
                ui.add_space(12.0);
            });
    });
}

fn show_character_titles(app: &mut ViewerApp, ui: &mut egui::Ui, dirs: &crate::utils::Dirs) {
    let panel = egui::Panel::left("char_titles_sidebar")
        .resizable(true)
        .default_size(260.0)
        .size_range(200.0..=380.0);
    CHAR_DOCK.show(ui, panel, |ui| {
            CHAR_DOCK.header(ui, |_| {});
            ui.horizontal(|ui| {
                ui.label(theme::dim_label("Character:"));
                let cur_name = CHARACTER_TITLE_TABLES[app.panels.titles.char_idx].0;
                egui::ComboBox::from_id_salt("char_title_who")
                    .selected_text(cur_name)
                    .show_ui(ui, |ui| {
                        for (i, (cname, _)) in CHARACTER_TITLE_TABLES.iter().enumerate() {
                            if ui.selectable_value(&mut app.panels.titles.char_idx, i, *cname).clicked() {
                                app.panels.titles.char_loaded_idx = None;
                                app.panels.titles.ensure_loaded(dirs);
                            }
                        }
                    });
            });
            ui.separator();
            let count = app.panels.titles.char_doc.as_ref().map_or(0, |d| d.row_count());
            egui::ScrollArea::vertical()
                .id_salt("char_titles_list")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for r in 0..count {
                        let name = app
                            .panels
                            .titles
                            .char_doc
                            .as_ref()
                            .and_then(|d| d.field("name").map(|f| d.text_value(r, f)))
                            .unwrap_or_default();
                        let sel = app.panels.titles.char_selected == r;
                        let dirty = app.panels.titles.char_doc.as_ref().is_some_and(|d| d.row_has_changes(r));
                        let lbl = format!("{}#{r:02}  {}", if dirty { "\u{25cf} " } else { "" }, if name.is_empty() { "(empty)" } else { &name });
                        if ui.selectable_label(sel, lbl).clicked() {
                            app.panels.titles.char_selected = r;
                            app.panels.titles.char_draft_row = None;
                        }
                    }
                });
        });

    egui::CentralPanel::default().show(ui, |ui| {
        if app.panels.titles.char_doc.is_none() {
            ui.label(theme::dim_label("Could not open character title table."));
            return;
        }
        let r = app.panels.titles.char_selected;
        let who = CHARACTER_TITLE_TABLES[app.panels.titles.char_idx].0;
        ui.set_max_width(720.0);
        egui::Frame::new()
            .fill(theme::BG_RAISED)
            .stroke(egui::Stroke::new(1.5, theme::ACCENT_DIM))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    pill(ui, who, theme::ACCENT);
                });
                ui.add_space(4.0);
                let shown = if app.panels.titles.char_draft_name.trim().is_empty() {
                    "(empty title)"
                } else {
                    app.panels.titles.char_draft_name.as_str()
                };
                ui.label(egui::RichText::new(shown).strong().size(18.0).color(theme::ACCENT));
            });
        ui.add_space(10.0);
        card(ui, "Edit Character Title", |ui| {
            ui.horizontal(|ui| {
                ui.add_sized([100.0, 18.0], egui::Label::new(theme::dim_label("Title Text")));
                if ui.add(egui::TextEdit::singleline(&mut app.panels.titles.char_draft_name).desired_width(340.0)).changed() {
                    let v = app.panels.titles.char_draft_name.clone();
                    if let Some(doc) = app.panels.titles.char_doc.as_mut()
                        && let Some(f) = doc.field("name").cloned() {
                            let _ = doc.set(r, &f, &Value::Text(v));
                        }
                }
            });
        });
    });
}
