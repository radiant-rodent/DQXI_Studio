//! Game text / dialogue editor.
//!
//! Two sources live here:
//!
//! * **Game text banks** - the UTF-16 strings inside the BXON tables of the
//!   retail PACKs, exported by `tools/text_tool.py` to `game_assets/text`.
//!   These are the lines the game actually shows; edits are saved through the
//!   Python tool into `mod/romfs/<pack>` (LayeredFS).
//! * **Dialogue database** - the read-only translation workspace browser that
//!   was here before (`..\3DS_Translate`), kept as reference.
//!
//! The preview measures tagged text with the game's own BFFNT glyph widths
//! (`glyph width` per character, not an estimate) against the textbox width of
//! the bank, and warns about missing glyphs, overflowing lines and messages
//! longer than the message-window buffer.

use dqxi_formats::paths::Shown;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError};

use eframe::egui;

use crate::app::ViewerApp;
use crate::data::dialogues::{
    self, plain_text, tags_of, BankMeta, DialogueRow, GlyphFont, Location, PcRow, Piece, TextEntry,
    TextHit, TextIndex, ARG_NAMES, FORMAT_CODES,
};
use crate::theme;
use crate::ui::TextState;
use crate::utils::{elide, human_count};

const PAGE: usize = 250;
/// The message window copies each message into a 255-unit UTF-16 buffer; a
/// longer string is cut off and the box stays blank (reference gamefont.py).
const MESSAGE_MAX_UNITS: usize = 255;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Text,
    Source,
    Pc,
}

/// Background loading state of the exported text banks.
enum TextLoad {
    Idle,
    Loading(Receiver<TextIndex>),
    Ready(Box<TextIndex>),
    Failed(String),
}

impl Default for TextLoad {
    fn default() -> Self {
        TextLoad::Idle
    }
}

/// A dedicated thread that owns a loaded `TextIndex` and answers full-text
/// queries, so searching all 68k lines never blocks the window.
struct SearchWorker {
    queries: std::sync::mpsc::Sender<String>,
    hits: Receiver<(String, Vec<TextHit>)>,
    pending: Option<String>,
    results: Vec<TextHit>,
    results_for: String,
}

pub struct DialoguesPanel {
    tab: Tab,
    pub query: String,
    file: Option<String>,
    status: Option<i64>,
    origin: Option<String>,
    page: usize,
    rows: Vec<DialogueRow>,
    total: usize,
    selected: Option<usize>,
    locations: Vec<Location>,
    jp: TextState,
    en: TextState,
    pc_query: String,
    pc_page: usize,
    pc_rows: Vec<PcRow>,
    pc_selected: Option<usize>,
    pc_jp: TextState,
    pc_en: TextState,
    dirty: bool,
    request: Option<(String, Option<String>)>,
    pending_bank: Option<(String, Option<u64>, Option<String>)>,

    // ---- game text banks ------------------------------------------------
    text: TextLoad,
    bank_filter: String,
    category: Option<String>,
    scene: Option<String>,
    bank: Option<usize>,
    global_query: String,
    entry_query: String,
    role_filter: Option<String>,
    selected_entry: Option<usize>,
    drafts: HashMap<String, Vec<TextEntry>>,
    /// text edits as (bank key, entry, text before); typing in one entry is one step
    undo: Vec<(String, usize, String)>,
    redo: Vec<(String, usize, String)>,
    search: Option<SearchWorker>,
    edit: String,
    edit_for: Option<(String, usize)>,
    width_override: Option<f32>,
    /// scroll the line list to the selected line next frame (set when a line is opened from elsewhere)
    reveal_entry: bool,
    zoom: f32,
    status_text: String,
    status_text_bad: bool,
    save_job: Option<Receiver<Result<String, String>>>,
    /// Edited entries of the bank being saved (applied to the index on success).
    save_entries: Option<(usize, Vec<TextEntry>)>,
    /// banks to save after that one, and the project they belong to
    save_queue: Vec<usize>,
    save_root: std::path::PathBuf,
    /// readable bank titles ("People: Gemma, Amber, Dunstan")
    names: super::dialogue_names::BankNames,
}

impl Default for DialoguesPanel {
    fn default() -> Self {
        Self {
            tab: Tab::Text,
            query: String::new(),
            file: None,
            status: None,
            origin: None,
            page: 0,
            rows: Vec::new(),
            total: 0,
            selected: None,
            locations: Vec::new(),
            jp: TextState::default(),
            en: TextState::default(),
            pc_query: String::new(),
            pc_page: 0,
            pc_rows: Vec::new(),
            pc_selected: None,
            pc_jp: TextState::default(),
            pc_en: TextState::default(),
            dirty: true,
            request: None,
            pending_bank: None,
            text: TextLoad::Idle,
            bank_filter: String::new(),
            category: None,
            scene: None,
            bank: None,
            global_query: String::new(),
            entry_query: String::new(),
            role_filter: Some("text".into()),
            selected_entry: None,
            drafts: HashMap::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            search: None,
            edit: String::new(),
            edit_for: None,
            width_override: None,
            reveal_entry: false,
            zoom: 2.0,
            status_text: String::new(),
            status_text_bad: false,
            save_job: None,
            save_entries: None,
            save_queue: Vec::new(),
            save_root: Default::default(),
            names: Default::default(),
        }
    }
}

impl DialoguesPanel {
    pub fn request(&mut self, query: &str, file: Option<&str>) {
        self.request = Some((query.to_string(), file.map(|f| f.to_string())));
        self.dirty = true;
    }

    /// Queue opening a Game text bank (even if the text index hasn't loaded yet),
    /// optionally focusing a specific string offset or filtering entries (e.g. `talk[213]`).
    #[allow(dead_code)]
    pub fn request_bank(&mut self, key: &str, offset: Option<u64>, entry_filter: Option<&str>) {
        self.tab = Tab::Text;
        self.pending_bank = Some((key.to_string(), offset, entry_filter.map(|s| s.to_string())));
    }

    pub fn reset(&mut self) {
        self.query.clear();
        self.file = None;
        self.status = None;
        self.origin = None;
        self.bank_filter.clear();
        self.entry_query.clear();
        self.scene = None;
        self.category = None;
        self.dirty = true;
    }
}

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let available = app
        .data
        .as_deref()
        .map(|d| d.dialogues.available())
        .unwrap_or(false);
    if !available {
        app.panels.dialogues.tab = Tab::Text;
    }
    if app.panels.dialogues.tab == Tab::Text {
        // Take the panel out while it edits the app: the text tab needs
        // `&mut app` for saving and the index at the same time.
        let mut panel = std::mem::take(&mut app.panels.dialogues);
        panel.text_tab(app, ui, available);
        app.panels.dialogues = panel;
        return;
    }
    if !available {
        ui.horizontal(|ui| {
            ui.label(theme::heading("Dialogues"));
            tab_buttons(ui, &mut app.panels.dialogues.tab, available);
        });
        ui.separator();
        ui.label(theme::dim_label(
            "dialogue database not found \u{2014} the game text tab still works",
        ));
        return;
    }
    let stats = app
        .data
        .as_mut()
        .map(|d| d.dialogues.stats())
        .unwrap_or_default();
    if let Some((query, file)) = app.panels.dialogues.request.take() {
        app.panels.dialogues.query = query;
        app.panels.dialogues.file = file;
        app.panels.dialogues.tab = Tab::Source;
        app.panels.dialogues.page = 0;
        app.panels.dialogues.dirty = true;
    }

    ui.horizontal(|ui| {
        ui.label(theme::heading("Dialogues"));
        ui.label(theme::faint_label(format!(
            "{} source entries  \u{b7}  {} locations  \u{b7}  {} reviewed  \u{b7}  {} translated  \u{b7}  {} untranslated  \u{b7}  {} PC rows",
            human_count(stats.sources),
            human_count(stats.entries),
            human_count(stats.reviewed),
            human_count(stats.translated),
            human_count(stats.untranslated),
            human_count(stats.pc_rows)
        )));
        tab_buttons(ui, &mut app.panels.dialogues.tab, available);
    });
    ui.separator();
    if app.panels.dialogues.tab == Tab::Source {
        source_tab(app, ui, &stats.by_file);
    } else {
        pc_tab(app, ui);
    }
}

/// The section's tab strip (right aligned). Hidden when the optional translation
/// database (`project.db`) is not present so users never see dead tabs.
fn tab_buttons(ui: &mut egui::Ui, tab: &mut Tab, db_available: bool) {
    if !db_available {
        return;
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        for (label, value) in [
            ("PC text (official English)", Tab::Pc),
            ("Dialogue database (3DS)", Tab::Source),
            ("Game text (editable)", Tab::Text),
        ] {
            if ui.selectable_label(*tab == value, label).clicked() {
                *tab = value;
            }
        }
    });
}

fn source_tab(app: &mut ViewerApp, ui: &mut egui::Ui, files: &[(String, usize)]) {
    let files = files.to_vec();
    ensure_selection(app);
    ui.horizontal(|ui| {
        if ui
            .add(
                egui::TextEdit::singleline(&mut app.panels.dialogues.query)
                    .hint_text("Search Japanese or English text\u{2026}")
                    .desired_width(280.0),
            )
            .changed()
        {
            app.panels.dialogues.page = 0;
            app.panels.dialogues.dirty = true;
        }
        let label = app
            .panels
            .dialogues
            .file
            .clone()
            .unwrap_or_else(|| "All files".into());
        egui::ComboBox::from_id_salt("dialogue_file")
            .selected_text(elide(&label, 34))
            .width(280.0)
            .show_ui(ui, |ui| {
                if ui.selectable_label(app.panels.dialogues.file.is_none(), "All files").clicked() {
                    app.panels.dialogues.file = None;
                    app.panels.dialogues.dirty = true;
                }
                for (file, count) in files.iter().take(400) {
                    let selected = app.panels.dialogues.file.as_deref() == Some(file.as_str());
                    if ui.selectable_label(selected, format!("{file}  ({count})")).clicked() {
                        app.panels.dialogues.file = Some(file.clone());
                        app.panels.dialogues.dirty = true;
                    }
                }
            });
        let label = match app.panels.dialogues.status {
            None => "All statuses".to_string(),
            Some(0) => "untranslated".to_string(),
            Some(1) => "translated".to_string(),
            _ => "reviewed".to_string(),
        };
        egui::ComboBox::from_id_salt("dialogue_status")
            .selected_text(label)
            .width(120.0)
            .show_ui(ui, |ui| {
                for (label, value) in [("All statuses", None), ("untranslated", Some(0)), ("translated", Some(1)), ("reviewed", Some(2))] {
                    if ui
                        .selectable_label(app.panels.dialogues.status == value, label)
                        .clicked()
                    {
                        app.panels.dialogues.status = value;
                        app.panels.dialogues.dirty = true;
                    }
                }
            });
        let label = app
            .panels
            .dialogues
            .origin
            .clone()
            .unwrap_or_else(|| "All origins".into());
        egui::ComboBox::from_id_salt("dialogue_origin")
            .selected_text(label)
            .width(110.0)
            .show_ui(ui, |ui| {
                if ui.selectable_label(app.panels.dialogues.origin.is_none(), "All origins").clicked() {
                    app.panels.dialogues.origin = None;
                    app.panels.dialogues.dirty = true;
                }
                for origin in ["pc", "ai", "manual"] {
                    let selected = app.panels.dialogues.origin.as_deref() == Some(origin);
                    if ui.selectable_label(selected, origin).clicked() {
                        app.panels.dialogues.origin = Some(origin.to_string());
                        app.panels.dialogues.dirty = true;
                    }
                }
            });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let pages = (app.panels.dialogues.total.div_ceil(PAGE)).max(1);
            if crate::ui::icons::icon_text_button(ui, crate::ui::icons::Icon::ArrowRight, "Next", true, None, app.panels.dialogues.page + 1 < pages, false).clicked() {
                app.panels.dialogues.page += 1;
                app.panels.dialogues.dirty = true;
            }
            ui.label(theme::faint_label(format!(
                "page {} / {}  \u{b7}  {} entries",
                app.panels.dialogues.page + 1,
                pages,
                human_count(app.panels.dialogues.total)
            )));
            if crate::ui::icons::icon_text_button(ui, crate::ui::icons::Icon::ArrowLeft, "Prev", false, None, app.panels.dialogues.page > 0, false).clicked() {
                app.panels.dialogues.page = app.panels.dialogues.page.saturating_sub(1);
                app.panels.dialogues.dirty = true;
            }
        });
    });

    if app.panels.dialogues.dirty {
        let (query, file, status, origin, page) = {
            let panel = &app.panels.dialogues;
            (
                panel.query.clone(),
                panel.file.clone(),
                panel.status,
                panel.origin.clone(),
                panel.page,
            )
        };
        if let Some(data) = app.data.as_mut() {
            let total = data
                .dialogues
                .count_sources(&query, file.as_deref(), status, origin.as_deref());
            let rows = data.dialogues.search_sources(
                &query,
                file.as_deref(),
                status,
                origin.as_deref(),
                page * PAGE,
                PAGE,
            );
            app.panels.dialogues.total = total;
            app.panels.dialogues.rows = rows;
            app.panels.dialogues.dirty = false;
            // preview the first row so the JP/EN panes are never empty
            if app.panels.dialogues.selected.is_none() && !app.panels.dialogues.rows.is_empty() {
                let entry = app.panels.dialogues.rows[0].clone();
                app.panels.dialogues.selected = Some(0);
                let mut jp = crate::ui::TextState::default();
                jp.set(&entry.jp, crate::ui::Lang::Plain);
                let mut en = crate::ui::TextState::default();
                en.set(
                    if entry.en.is_empty() { "(not translated yet)" } else { &entry.en },
                    crate::ui::Lang::Plain,
                );
                app.panels.dialogues.jp = jp;
                app.panels.dialogues.en = en;
                app.panels.dialogues.locations =
                    data.dialogues.locations(entry.id);
            }
        }
    }

    ui.separator();
    let rows = app.panels.dialogues.rows.clone();
    let selected = app.panels.dialogues.selected;
    let mut clicked = None;
    let nav = crate::ui::list_nav(ui.ctx(), &(0..rows.len()).collect::<Vec<_>>(), selected.as_ref());
    if let Some((item, _)) = &nav {
        clicked = Some(*item);
    }
    let nav_row = nav.map(|(_, r)| r);
    let detail_height = 250.0;
    let list_height = (ui.available_height() - detail_height - 16.0).max(120.0);
    ui.allocate_ui(egui::vec2(ui.available_width(), list_height), |ui| {
        use egui_extras::{Column, TableBuilder};
        use crate::ui::TableNav;
        TableBuilder::new(ui)
            .id_salt("dialogue_rows")
            .nav_scroll(nav_row)
            .striped(true)
            .resizable(true)
            .sense(egui::Sense::click())
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .auto_shrink([false, false])
            .column(Column::exact(70.0))
            .column(Column::exact(170.0))
            .column(Column::initial(420.0).at_least(160.0))
            .column(Column::remainder().at_least(160.0))
            .header(20.0, |mut header| {
                for title in ["Source", "Status", "Japanese", "English translation"] {
                    header.col(|ui| {
                        ui.label(theme::faint_label(title));
                    });
                }
            })
            .body(|body| {
                body.rows(18.0, rows.len(), |mut row| {
                    let index = row.index();
                    let entry = &rows[index];
                    let color = if entry.status == 0 { theme::WARN } else { theme::TEXT };
                    row.set_selected(selected == Some(index));
                    row.col(|ui| {
                        ui.label(theme::mono(format!("#{}", entry.id)));
                    });
                    row.col(|ui| {
                        ui.label(theme::dim_label(format!(
                            "{} ({})",
                            entry.status_text(),
                            entry.origin
                        )));
                    });
                    row.col(|ui| {
                        ui.label(
                            egui::RichText::new(entry.jp.split_whitespace().collect::<Vec<_>>().join(" "))
                                .size(12.0)
                                .color(color),
                        );
                    });
                    row.col(|ui| {
                        ui.label(
                            egui::RichText::new(
                                entry.en.split_whitespace().collect::<Vec<_>>().join(" "),
                            )
                            .size(12.0)
                            .color(theme::TEXT_DIM),
                        );
                    });
                    if row.response().clicked() {
                        clicked = Some(index);
                    }
                });
            });
    });
    ui.separator();
    ui.allocate_ui(egui::vec2(ui.available_width(), detail_height), |ui| {
        ui.columns(2, |columns| {
            columns[0].label(theme::accent("Japanese source"));
            columns[1].label(theme::accent("English translation"));
            let jp = std::mem::take(&mut app.panels.dialogues.jp);
            crate::ui::text_view(&mut columns[0], "dialogue_jp", &jp, false);
            app.panels.dialogues.jp = jp;
            let en = std::mem::take(&mut app.panels.dialogues.en);
            crate::ui::text_view(&mut columns[1], "dialogue_en", &en, false);
            app.panels.dialogues.en = en;
        });
        ui.separator();
        ui.label(theme::faint_label("Where it lives in the ROM"));
        let locations = app.panels.dialogues.locations.clone();
        egui::ScrollArea::vertical()
            .id_salt("dialogue_locations")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for location in &locations {
                    ui.label(theme::mono(format!(
                        "{:<8} {:<34} {:<28} {:<10} {}",
                        elide(&location.kind, 8),
                        elide(&location.file, 34),
                        elide(&location.entry, 28),
                        location
                            .loc
                            .map(|v| format!("0x{v:X}"))
                            .unwrap_or_else(|| "-".into()),
                        elide(&location.category, 20)
                    )));
                }
            });
    });
    if let Some(row) = clicked {
        app.panels.dialogues.selected = Some(row);
        let entry = rows[row].clone();
        let mut jp = TextState::default();
        jp.set(&entry.jp, crate::ui::Lang::Plain);
        let mut en = TextState::default();
        en.set(
            if entry.en.is_empty() { "(not translated yet)" } else { &entry.en },
            crate::ui::Lang::Plain,
        );
        app.panels.dialogues.jp = jp;
        app.panels.dialogues.en = en;
        let locations = app
            .data
            .as_mut()
            .map(|d| d.dialogues.locations(entry.id))
            .unwrap_or_default();
        app.panels.dialogues.locations = locations;
        app.status = format!("source #{} \u{b7} {}", entry.id, entry.status_text());
    }
}

/// Keep a valid row selected and the JP/EN panes filled.
fn ensure_selection(app: &mut ViewerApp) {
    let out_of_range = app
        .panels
        .dialogues
        .selected
        .map(|sel| sel >= app.panels.dialogues.rows.len())
        .unwrap_or(true);
    if out_of_range {
        app.panels.dialogues.selected = None;
    }
    if app.panels.dialogues.selected.is_some() && !app.panels.dialogues.jp.lines.is_empty() {
        return;
    }
    let Some(entry) = app.panels.dialogues.rows.first().cloned() else {
        return;
    };
    app.panels.dialogues.selected = Some(0);
    let mut jp = TextState::default();
    jp.set(&entry.jp, crate::ui::Lang::Plain);
    let mut en = TextState::default();
    en.set(
        if entry.en.is_empty() { "(not translated yet)" } else { &entry.en },
        crate::ui::Lang::Plain,
    );
    app.panels.dialogues.jp = jp;
    app.panels.dialogues.en = en;
    if let Some(data) = app.data.as_mut() {
        app.panels.dialogues.locations = data.dialogues.locations(entry.id);
    }
}

fn pc_tab(app: &mut ViewerApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        if ui
            .add(
                egui::TextEdit::singleline(&mut app.panels.dialogues.pc_query)
                    .hint_text("Search official PC text\u{2026}")
                    .desired_width(320.0),
            )
            .changed()
        {
            app.panels.dialogues.pc_page = 0;
            load_pc(app);
        }
        if crate::ui::icons::icon_text_button(ui, crate::ui::icons::Icon::ArrowRight, "Next", true, None, true, false).clicked() {
            app.panels.dialogues.pc_page += 1;
            load_pc(app);
        }
        if crate::ui::icons::icon_text_button(ui, crate::ui::icons::Icon::ArrowLeft, "Prev", false, None, true, false).clicked() {
            app.panels.dialogues.pc_page = app.panels.dialogues.pc_page.saturating_sub(1);
            load_pc(app);
        }
        ui.label(theme::faint_label(format!(
            "page {}  \u{b7}  {} rows",
            app.panels.dialogues.pc_page + 1,
            human_count(app.panels.dialogues.pc_rows.len())
        )));
    });
    if app.panels.dialogues.pc_rows.is_empty() {
        load_pc(app);
    }
    ui.separator();
    let rows = app.panels.dialogues.pc_rows.clone();
    let selected = app.panels.dialogues.pc_selected;
    let mut clicked = None;
    let nav = crate::ui::list_nav(ui.ctx(), &(0..rows.len()).collect::<Vec<_>>(), selected.as_ref());
    if let Some((item, _)) = &nav {
        clicked = Some(*item);
    }
    let nav_row = nav.map(|(_, r)| r);
    let detail_height = 220.0;
    let list_height = (ui.available_height() - detail_height - 16.0).max(120.0);
    ui.allocate_ui(egui::vec2(ui.available_width(), list_height), |ui| {
        use egui_extras::{Column, TableBuilder};
        use crate::ui::TableNav;
        TableBuilder::new(ui)
            .id_salt("pc_rows")
            .nav_scroll(nav_row)
            .striped(true)
            .resizable(true)
            .sense(egui::Sense::click())
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .auto_shrink([false, false])
            .column(Column::initial(220.0).at_least(120.0))
            .column(Column::initial(170.0).at_least(100.0))
            .column(Column::remainder().at_least(140.0))
            .column(Column::remainder().at_least(140.0))
            .header(20.0, |mut header| {
                for title in ["Key", "Table", "Japanese", "PC English"] {
                    header.col(|ui| {
                        ui.label(theme::faint_label(title));
                    });
                }
            })
            .body(|body| {
                body.rows(18.0, rows.len(), |mut row| {
                    let index = row.index();
                    let entry = &rows[index];
                    row.set_selected(selected == Some(index));
                    row.col(|ui| {
                        ui.label(theme::mono(entry.key.clone()));
                    });
                    row.col(|ui| {
                        ui.label(theme::dim_label(entry.file.clone()));
                    });
                    row.col(|ui| {
                        ui.label(
                            egui::RichText::new(
                                entry.jp.split_whitespace().collect::<Vec<_>>().join(" "),
                            )
                            .size(12.0),
                        );
                    });
                    row.col(|ui| {
                        ui.label(
                            egui::RichText::new(
                                entry.en.split_whitespace().collect::<Vec<_>>().join(" "),
                            )
                            .size(12.0)
                            .color(theme::TEXT_DIM),
                        );
                    });
                    if row.response().clicked() {
                        clicked = Some(index);
                    }
                });
            });
    });
    ui.separator();
    ui.allocate_ui(egui::vec2(ui.available_width(), detail_height), |ui| {
        ui.columns(2, |columns| {
            columns[0].label(theme::accent("Japanese"));
            columns[1].label(theme::accent("Official English (PC)"));
            let jp = std::mem::take(&mut app.panels.dialogues.pc_jp);
            crate::ui::text_view(&mut columns[0], "pc_jp", &jp, false);
            app.panels.dialogues.pc_jp = jp;
            let en = std::mem::take(&mut app.panels.dialogues.pc_en);
            crate::ui::text_view(&mut columns[1], "pc_en", &en, false);
            app.panels.dialogues.pc_en = en;
        });
    });
    if let Some(row) = clicked {
        app.panels.dialogues.pc_selected = Some(row);
        let entry = rows[row].clone();
        let mut jp = TextState::default();
        jp.set(&entry.jp, crate::ui::Lang::Plain);
        let mut en = TextState::default();
        en.set(&entry.en, crate::ui::Lang::Plain);
        app.panels.dialogues.pc_jp = jp;
        app.panels.dialogues.pc_en = en;
    }
}

fn load_pc(app: &mut ViewerApp) {
    let query = app.panels.dialogues.pc_query.clone();
    let page = app.panels.dialogues.pc_page;
    if let Some(data) = app.data.as_mut() {
        let rows = data.dialogues.search_pc(&query, page * PAGE, PAGE);
        app.panels.dialogues.pc_rows = rows;
    }
}

// ===========================================================================
// Game text tab
// ===========================================================================
impl DialoguesPanel {
    fn index(&self) -> Option<&TextIndex> {
        match &self.text {
            TextLoad::Ready(index) => Some(index),
            _ => None,
        }
    }

    fn index_mut(&mut self) -> Option<&mut TextIndex> {
        match &mut self.text {
            TextLoad::Ready(index) => Some(index),
            _ => None,
        }
    }

    pub(super) fn ensure_loaded(&mut self, app: &mut ViewerApp) {
        match &self.text {
            TextLoad::Idle => {
                let root = app.dirs.root.clone();
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(TextIndex::load(&root));
                });
                self.text = TextLoad::Loading(rx);
            }
            TextLoad::Loading(rx) => {
                let result = match rx.try_recv() {
                    Ok(index) => Some(Ok(index)),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => {
                        Some(Err("the text index loader stopped without a result".to_string()))
                    }
                };
                if let Some(result) = result {
                    self.text = match result {
                        Ok(index) if index.available() => TextLoad::Ready(Box::new(index)),
                        Ok(index) => {
                            TextLoad::Failed(index.error.unwrap_or_else(|| "no text banks".into()))
                        }
                        Err(err) => TextLoad::Failed(err),
                    };
                }
            }
            _ => {}
        }
    }

    fn text_tab(&mut self, app: &mut ViewerApp, ui: &mut egui::Ui, db_available: bool) {
        self.ensure_loaded(app);
        self.poll_save(ui.ctx());
        if let TextLoad::Failed(message) = &self.text {
            let message = message.clone();
            ui.horizontal(|ui| {
                ui.label(theme::heading("Game text"));
                tab_buttons(ui, &mut self.tab, db_available);
            });
            ui.separator();
            ui.label(egui::RichText::new(message).color(theme::WARN));
            ui.label(theme::dim_label(
                "The text banks are generated: run `dqxi text export` \
                 (it writes game_assets/text/index.json) and try again.",
            ));
            if crate::ui::widgets::btn(ui, "Retry").clicked() {
                self.text = TextLoad::Idle;
            }
            return;
        }
        if matches!(self.text, TextLoad::Loading(_) | TextLoad::Idle) {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(theme::dim_label("loading text banks\u{2026}"));
            });
            ui.ctx().request_repaint();
            return;
        }
        if let Some((key, offset, filter)) = self.pending_bank.take() {
            let opened = match offset {
                Some(off) => self.focus_entry(&key, off),
                None => self.open_bank_key(&key),
            };
            if let Ok(true) = opened {
                self.role_filter = None;
                if let Some(q) = filter {
                    self.entry_query = q.clone();
                    if offset.is_none() {
                        let ql = q.to_lowercase();
                        if let Some(i) = self.entries().and_then(|es| {
                            es.iter().position(|e| {
                                e.location.to_lowercase().contains(&ql) || e.text.to_lowercase().contains(&ql)
                            })
                        }) {
                            self.selected_entry = Some(i);
                            self.load_edit();
                        }
                    }
                }
            }
        }
        self.text_ui(app, ui, db_available);
    }

    fn text_ui(&mut self, app: &mut ViewerApp, ui: &mut egui::Ui, db_available: bool) {
        let Some(index) = self.index() else { return };
        let bank_count = index.banks.len();
        let total = index.total_entries;
        let font_count = index.fonts.len();
        let families = index.families.clone();
        {
            let mut names = std::mem::take(&mut self.names);
            if let Some(index) = self.index() {
                names.update(&app.dirs.root, &index.banks, ui.ctx());
            }
            self.names = names;
        }
        ui.horizontal(|ui| {
            ui.label(theme::heading("Game text"));
            ui.label(theme::faint_label(format!("{} lines", human_count(total)))).on_hover_text(format!(
                "{} text banks \u{b7} {} families \u{b7} {} game fonts",
                human_count(bank_count),
                families.len(),
                font_count
            ));
            tab_buttons(ui, &mut self.tab, db_available);
        });
        if font_count == 0 {
            ui.label(
                egui::RichText::new(
                    "game fonts not found under game_data/romfs/font - the preview falls back \
                     to a fixed width estimate",
                )
                .color(theme::WARN),
            );
        }
        ui.separator();

        if self.bank.is_none() && bank_count > 0 {
            let default = self
                .index()
                .and_then(|i| {
                    i.banks
                        .iter()
                        .position(|b| b.key == "param/region/r001/npc_ie")
                })
                .unwrap_or(0);
            self.select_bank(default);
        }

        self.global_search_row(app, ui);
        self.hits_list(ui);

        let Some(meta) = self.current_bank() else {
            ui.label(theme::dim_label("no text bank selected"));
            return;
        };
        self.bank_picker(ui, &meta);
        // The picker may have switched banks this frame: re-read the metadata
        // so the editor previews the new bank's font and box width.
        let Some(meta) = self.current_bank() else {
            return;
        };
        // Wide windows: the line list fills the left side top to bottom, the selected line's
        // editor and preview sit beside it. Narrow windows stack them.
        let area = ui.available_rect_before_wrap();
        if area.width() >= 1200.0 {
            // the editor column stops at the width of a large talk-window preview; the list takes the rest
            let gap = 20.0;
            let edit_w = (area.width() * 0.5).clamp(560.0, 1000.0);
            let list_w = area.width() - gap - edit_w;
            let left = egui::Rect::from_min_size(area.min, egui::vec2(list_w, area.height()));
            let right = egui::Rect::from_min_max(egui::pos2(area.left() + list_w + gap, area.top()), area.max);
            let mut lui = ui.new_child(
                egui::UiBuilder::new().max_rect(left).layout(egui::Layout::top_down(egui::Align::Min)).id_salt("dlg_list_pane"),
            );
            self.entry_browser(&mut lui, None);
            ui.painter().vline(
                area.left() + list_w + gap * 0.5,
                area.y_range(),
                egui::Stroke::new(1.0, theme::BORDER),
            );
            let mut rui = ui.new_child(
                egui::UiBuilder::new().max_rect(right).layout(egui::Layout::top_down(egui::Align::Min)).id_salt("dlg_edit_pane"),
            );
            egui::ScrollArea::vertical()
                .id_salt("dlg_edit_scroll")
                .auto_shrink([false, false])
                .show(&mut rui, |ui| self.editor(app, ui, &meta));
            ui.advance_cursor_after_rect(area);
        } else {
            let h = (ui.available_height() * 0.38).clamp(160.0, 380.0);
            self.entry_browser(ui, Some(h));
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("dlg_edit_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| self.editor(app, ui, &meta));
        }
    }

    // ---------------------------------------------------------------- search
    fn global_search_row(&mut self, app: &mut ViewerApp, ui: &mut egui::Ui) {
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label(theme::faint_label("Find any line"));
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.global_query)
                        .hint_text("words someone says, or a character's name\u{2026}")
                        .desired_width(340.0),
                )
                .changed()
            {
                changed = true;
            }
            if crate::ui::widgets::btn(ui, "Clear").clicked() {
                self.global_query.clear();
                self.search = None;
            }
            if let Some(worker) = &self.search {
                if worker.pending.is_some() {
                    ui.spinner();
                    ui.label(theme::faint_label("searching\u{2026}"));
                } else if !worker.results.is_empty() {
                    ui.label(theme::faint_label(format!(
                        "{} match(es) for \u{201c}{}\u{201d}",
                        human_count(worker.results.len()),
                        elide(&worker.results_for, 24)
                    )));
                } else if !worker.results_for.is_empty() {
                    ui.label(theme::faint_label(format!(
                        "no match for \u{201c}{}\u{201d}",
                        elide(&worker.results_for, 24)
                    )));
                }
            }
        });
        if changed {
            self.start_search(app);
        }
        self.poll_search(ui.ctx());
    }

    fn start_search(&mut self, app: &mut ViewerApp) {
        let query = self.global_query.trim().to_string();
        if query.chars().count() < 2 {
            self.search = None;
            return;
        }
        if self.search.is_none() {
            let root = app.dirs.root.clone();
            let (queries, query_rx) = std::sync::mpsc::channel::<String>();
            let (hits_tx, hits) = std::sync::mpsc::channel::<(String, Vec<TextHit>)>();
            std::thread::spawn(move || {
                let mut index = TextIndex::load(&root);
                if !index.available() {
                    return;
                }
                index.ensure_all();
                while let Ok(text) = query_rx.recv() {
                    let hits = index.search(&text, 400);
                    if hits_tx.send((text, hits)).is_err() {
                        break;
                    }
                }
            });
            self.search = Some(SearchWorker {
                queries,
                hits,
                pending: None,
                results: Vec::new(),
                results_for: String::new(),
            });
        }
        if let Some(worker) = &mut self.search {
            worker.pending = Some(query.clone());
            let _ = worker.queries.send(query);
        }
    }

    fn poll_search(&mut self, ctx: &egui::Context) {
        let Some(worker) = &mut self.search else { return };
        let mut latest = None;
        while let Ok((query, hits)) = worker.hits.try_recv() {
            if worker.pending.as_deref() == Some(query.as_str()) {
                latest = Some((query, hits));
            }
        }
        if let Some((query, hits)) = latest {
            worker.pending = None;
            worker.results_for = query;
            worker.results = hits;
        }
        if worker.pending.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }
    }

    fn hits_list(&mut self, ui: &mut egui::Ui) {
        let Some(worker) = &self.search else { return };
        if worker.results.is_empty() || worker.pending.is_some() {
            return;
        }
        let hits = worker.results.clone();
        let mut clicked = None;
        egui::CollapsingHeader::new(format!("{} search match(es)", human_count(hits.len())))
            .default_open(true)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("text_search_hits")
                    .max_height(150.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for hit in &hits {
                            let Some(index) = self.index() else { break };
                            let Some(meta) = index.bank_meta(hit.bank) else { continue };
                            let title = self.names.title(hit.bank).to_string();
                            let who = if hit.speaker.is_empty() { String::new() } else { format!("{}: ", hit.speaker) };
                            let label = format!("{who}{}", elide(&plain_text(&hit.text), 110));
                            if ui
                                .selectable_label(false, label)
                                .on_hover_text(format!("{}\nin {title}\n{}", hit.text, meta.key))
                                .clicked()
                            {
                                clicked = Some(hit.clone());
                            }
                        }
                    });
            });
        if let Some(hit) = clicked {
            self.open_hit(hit);
        }
    }

    fn open_hit(&mut self, hit: TextHit) {
        self.select_bank(hit.bank);
        self.reveal_entry = true;
        self.selected_entry = Some(hit.entry);
        self.load_edit();
    }

    // ---------------------------------------------------------------- browser
    fn current_bank(&self) -> Option<BankMeta> {
        let index = self.index()?;
        let bank = self.bank?;
        index.bank_meta(bank).cloned()
    }

    fn select_bank(&mut self, bank: usize) {
        if self.bank == Some(bank) {
            return;
        }
        self.bank = Some(bank);
        self.selected_entry = None;
        self.edit.clear();
        self.edit_for = None;
        self.width_override = None;
        let key = {
            let Some(index) = self.index() else { return };
            match index.bank_meta(bank) {
                Some(meta) => meta.key.clone(),
                None => return,
            }
        };
        if let Some(index) = self.index_mut() {
            index.ensure_names(bank);
        }
        if self.drafts.contains_key(&key) {
            return;
        }
        let entries = self
            .index_mut()
            .and_then(|index| index.ensure_bank(bank).map(|doc| doc.entries.clone()));
        if let Some(entries) = entries {
            // Start on a real line, not on the first speaker-name string.
            let first_text = entries.iter().position(|e| e.role == "text").unwrap_or(0);
            self.drafts.insert(key, entries);
            self.selected_entry = Some(first_text);
            self.load_edit();
        }
    }

    fn entries(&self) -> Option<&Vec<TextEntry>> {
        let meta = self.current_bank()?;
        self.drafts.get(&meta.key)
    }

    fn entries_mut(&mut self) -> Option<&mut Vec<TextEntry>> {
        let key = self.current_bank()?.key;
        self.drafts.get_mut(&key)
    }

    /// The names over a line of the open bank.
    fn names_of(&self, line: usize) -> Vec<usize> {
        let names = self.bank.and_then(|b| self.index()?.names(b));
        names.map(|n| n.of_line(line).to_vec()).unwrap_or_default()
    }

    /// The lines a name of the open bank stands over; empty for a line.
    fn lines_of(&self, name: usize) -> Vec<usize> {
        let names = self.bank.and_then(|b| self.index()?.names(b));
        names.map(|n| n.lines_of(name).to_vec()).unwrap_or_default()
    }

    /// Entry `id` as the list shows it: a name is part of its line unless the names are listed themselves.
    fn listed(&self, id: usize) -> usize {
        if self.role_filter.as_deref() != Some("text") {
            return id;
        }
        self.lines_of(id).first().copied().unwrap_or(id)
    }

    /// After entry `id` of bank `key` changed: a name also stands over its lines.
    fn renamed(&mut self, key: &str, id: usize) {
        let names = self.index().and_then(|ix| ix.names(ix.banks.iter().position(|b| b.key == key)?)).cloned();
        if let (Some(names), Some(entries)) = (names, self.drafts.get_mut(key)) {
            names.renamed(entries, id);
        }
    }

    fn load_edit(&mut self) {
        let Some(meta) = self.current_bank() else { return };
        let Some(index) = self.selected_entry else { return };
        let text = self
            .drafts
            .get(&meta.key)
            .and_then(|entries| entries.get(index))
            .map(|entry| entry.text.clone())
            .unwrap_or_default();
        self.edit = text;
        self.edit_for = Some((meta.key, index));
    }

    // ---- entry points for the Level editor's Dialogue group -------------------------------------

    /// Starts loading the text banks if that has not happened yet and collects a finished save.
    pub fn prepare(app: &mut ViewerApp, ctx: &egui::Context) {
        let mut panel = std::mem::take(&mut app.panels.dialogues);
        panel.ensure_loaded(app);
        panel.poll_save(ctx);
        app.panels.dialogues = panel;
    }

    pub fn ready(&self) -> bool {
        self.index().is_some()
    }

    /// Makes `key` (e.g. `param/region/r021/npc_ie`) the open bank; false when there is no such bank.
    /// Err(other bank key) when another bank has unsaved edits (they would be lost by switching).
    pub fn open_bank_key(&mut self, key: &str) -> Result<bool, String> {
        let Some(i) = self.index().and_then(|ix| ix.banks.iter().position(|b| b.key == key)) else { return Ok(false) };
        if self.bank != Some(i) && self.dirty_count() > 0 && self.save_job.is_none()
            && let Some(meta) = self.current_bank() {
                return Err(meta.key);
            }
        let had_selection = self.selected_entry;
        self.select_bank(i);
        if self.bank == Some(i) && had_selection.is_some() {
            self.selected_entry = had_selection;
        }
        Ok(true)
    }

    /// Open bank `key` in the Game text tab with the entry at string `offset` selected.
    pub fn focus_entry(&mut self, key: &str, offset: u64) -> Result<bool, String> {
        if !self.open_bank_key(key)? {
            return Ok(false);
        }
        self.entry_query.clear();
        self.role_filter = Some("text".into());
        if let Some(i) = self.entries().and_then(|e| e.iter().position(|x| x.offset == offset)) {
            self.selected_entry = Some(self.listed(i));
            self.reveal_entry = true;
            self.load_edit();
        }
        self.tab = Tab::Text;
        Ok(true)
    }

    /// All text entries of `talk[talk_id]/variant[V]/line[L]` in the currently open bank,
    /// sorted by `(variant, line, entry_index)` -> `(entry_index, offset, variant, line, speaker)`.
    pub fn talk_entries(&self, talk_id: usize) -> Vec<(usize, u64, usize, usize, String)> {
        let Some(entries) = self.entries() else { return Vec::new() };
        let prefix = format!("talk[{talk_id}]/");
        let mut out: Vec<(usize, u64, usize, usize, String)> = entries
            .iter()
            .enumerate()
            .filter_map(|(idx, e)| {
                if e.role != "text" {
                    return None;
                }
                let rest = e.location.strip_prefix(&prefix)?;
                let v = rest
                    .strip_prefix("variant[")
                    .and_then(|s| s.split(']').next())
                    .and_then(|n| n.parse::<usize>().ok())
                    .unwrap_or(0);
                let l = rest
                    .split("line[")
                    .nth(1)
                    .and_then(|s| s.split(']').next())
                    .and_then(|n| n.parse::<usize>().ok())
                    .unwrap_or(0);
                Some((idx, e.offset, v, l, e.speaker.clone()))
            })
            .collect();
        out.sort_by_key(|&(idx, _, v, l, _)| (v, l, idx));
        out
    }

    /// Number of entries in the currently open bank.
    pub fn entry_count(&self) -> usize {
        self.entries().map_or(0, |e| e.len())
    }

    /// Text of entry `id` of the open bank (the draft, so unsaved edits show).
    pub fn line_text(&self, id: usize) -> Option<String> {
        self.entries()?.get(id).map(|e| e.text.clone())
    }

    /// Retail / last saved text of entry `id` of the open bank.
    pub fn original_text(&self, id: usize) -> Option<String> {
        let bank = self.bank?;
        self.index()?.entries_for(bank)?.entries.get(id).map(|e| e.text.clone())
    }

    /// Edits entry `id` of the open bank; typing in one entry is one undo step.
    pub fn set_line_text(&mut self, id: usize, text: String) {
        let Some(key) = self.current_bank().map(|m| m.key) else { return };
        let Some(entry) = self.entries_mut().and_then(|e| e.get_mut(id)) else { return };
        if entry.text == text {
            return;
        }
        let old = std::mem::replace(&mut entry.text, text);
        self.renamed(&key, id);
        let same = self.undo.last().is_some_and(|(k, i, _)| *k == key && *i == id);
        if !same {
            self.undo.push((key, id, old));
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.edit_for = None;
    }

    /// Writes the open bank into the mod (same path as the Dialogues editor's Save).
    pub fn save_now(&mut self, app: &mut ViewerApp) {
        self.save(app);
    }

    pub fn status_line(&self) -> Option<(String, bool)> {
        if self.status_text.is_empty() {
            None
        } else {
            Some((self.status_text.clone(), self.status_text_bad))
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn swap_step(&mut self, from_undo: bool) {
        let step = if from_undo { self.undo.pop() } else { self.redo.pop() };
        let Some((key, index, text)) = step else { return };
        let Some(entry) = self.drafts.get_mut(&key).and_then(|e| e.get_mut(index)) else { return };
        let current = std::mem::replace(&mut entry.text, text);
        let other = (key.clone(), index, current);
        if from_undo {
            self.redo.push(other);
        } else {
            self.undo.push(other);
        }
        self.renamed(&key, index);
        if self.current_bank().map(|m| m.key) == Some(key) {
            self.selected_entry = Some(self.listed(index));
        }
        self.edit_for = None;
    }

    pub fn undo_action(&mut self) {
        self.swap_step(true);
    }

    pub fn redo_action(&mut self) {
        self.swap_step(false);
    }

    /// Edited lines in the open bank (the shell's unsaved-changes count).
    pub fn dirty_count(&self) -> usize {
        let Some(meta) = self.current_bank() else { return 0 };
        let Some(draft) = self.drafts.get(&meta.key) else { return 0 };
        let Some(bank) = self.bank else { return 0 };
        let Some(original) = self.index().and_then(|i| i.entries_for(bank)) else {
            return 0;
        };
        draft
            .iter()
            .zip(original.entries.iter())
            .filter(|(a, b)| a.text != b.text)
            .count()
    }

    #[cfg(test)]
    pub fn pick_bank(&mut self, key: &str) {
        let bank = self.index().and_then(|ix| ix.banks.iter().position(|b| b.key == key)).unwrap();
        self.select_bank(bank);
    }

    /// Banks with edited lines, the open one last.
    fn unsaved_banks(&self) -> Vec<usize> {
        let Some(index) = self.index() else { return Vec::new() };
        let mut out: Vec<usize> = (0..index.banks.len()).filter(|b| self.drafts.contains_key(&index.banks[*b].key) && !self.changed_lines(*b).is_empty()).collect();
        out.sort_by_key(|b| Some(*b) == self.bank);
        out
    }

    fn changed_lines(&self, bank: usize) -> Vec<(usize, String)> {
        let Some(index) = self.index() else { return Vec::new() };
        let (Some(draft), Some(saved)) = (self.drafts.get(&index.banks[bank].key), index.entries_for(bank)) else { return Vec::new() };
        draft.iter().zip(&saved.entries).enumerate().filter(|(_, (a, b))| a.text != b.text).map(|(i, (a, _))| (i, a.text.clone())).collect()
    }

    /// Edited lines in all banks.
    pub fn unsaved_lines(&self) -> usize {
        self.unsaved_banks().into_iter().map(|b| self.changed_lines(b).len()).sum()
    }

    /// Every edited line, for the recovery file.
    pub(crate) fn rescue(&self) -> Vec<crate::ui::recovery::Line> {
        let Some(index) = self.index() else { return Vec::new() };
        self.unsaved_banks().into_iter().flat_map(|b| self.changed_lines(b).into_iter().map(move |(i, t)| (index.banks[b].key.clone(), i, t))).collect()
    }

    /// Edits those lines again; how many are no longer there.
    pub(crate) fn put_back(&mut self, lines: Vec<crate::ui::recovery::Line>) -> usize {
        let mut lost = 0;
        for (key, id, text) in lines {
            let bank = self.index().and_then(|ix| ix.banks.iter().position(|b| b.key == key));
            if let Some(bank) = bank {
                self.select_bank(bank);
            }
            if bank.is_none() || self.line_text(id).is_none() {
                lost += 1;
                continue;
            }
            self.set_line_text(id, text);
        }
        lost
    }

    /// Why the game text cannot be read.
    pub(crate) fn load_error(&self) -> Option<&str> {
        match &self.text {
            TextLoad::Failed(e) => Some(e),
            _ => None,
        }
    }

    fn bank_picker(&mut self, ui: &mut egui::Ui, meta: &BankMeta) {
        // Build owned lists first: the combo closures below mutate `self`.
        let (families, options) = {
            let Some(index) = self.index() else { return };
            let families = index.families.clone();
            let filter = self.bank_filter.to_lowercase();
            let mut options: Vec<(usize, String, usize, String)> = Vec::new();
            for (i, bank) in index.banks.iter().enumerate() {
                if let Some(category) = &self.category
                    && &bank.category != category {
                        continue;
                    }
                if let Some(scene) = &self.scene
                    && &bank.scene != scene {
                        continue;
                    }
                let title = self.names.title(i);
                if !filter.is_empty() && !bank.key.to_lowercase().contains(&filter) && !title.to_lowercase().contains(&filter) {
                    continue;
                }
                options.push((i, title.to_string(), bank.count, bank.key.clone()));
                if options.len() >= 300 {
                    break;
                }
            }
            (families, options)
        };
        let mut picked = None;
        ui.horizontal_wrapped(|ui| {
            let label = self
                .category
                .clone()
                .unwrap_or_else(|| "All categories".into());
            egui::ComboBox::from_id_salt("text_category")
                .selected_text(elide(&label, 22))
                .width(170.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(self.category.is_none(), "All categories")
                        .clicked()
                    {
                        self.category = None;
                    }
                    for (family, count) in &families {
                        let selected = self.category.as_deref() == Some(family.as_str());
                        if ui
                            .selectable_label(selected, format!("{family}  ({count})"))
                            .clicked()
                        {
                            self.category = Some(family.clone());
                        }
                    }
                });
            ui.add(
                egui::TextEdit::singleline(&mut self.bank_filter)
                    .hint_text("find a group: a name, shop, cutscene\u{2026}")
                    .desired_width(220.0),
            );
            let current = self.bank.map(|b| self.names.title(b).to_string()).unwrap_or_default();
            egui::ComboBox::from_id_salt("text_bank")
                .selected_text(elide(&current, 48))
                .width(380.0)
                .height(420.0)
                .show_ui(ui, |ui| {
                    if options.is_empty() {
                        ui.label(theme::faint_label("No group matches. Clear the search or pick another category."));
                    }
                    for (i, title, count, key) in &options {
                        if ui
                            .selectable_label(self.bank == Some(*i), format!("{}  \u{b7}  {} lines", elide(title, 52), human_count(*count)))
                            .on_hover_text(key)
                            .clicked()
                        {
                            picked = Some(*i);
                        }
                    }
                })
                .response
                .on_hover_text(format!("{}\n{} / {}", meta.key, meta.pack, meta.member));
            let speakers = if meta.speakers == 1 { "1 speaker".to_string() } else { format!("{} speakers", human_count(meta.speakers)) };
            ui.label(theme::faint_label(format!("{} lines \u{b7} {speakers}", human_count(meta.count)))).on_hover_text(format!(
                "{} \u{b7} font {} \u{b7} message box {} px wide, {} lines",
                meta.kind, meta.font, meta.box_width as u32, meta.box_lines
            ));
        });
        if let Some(bank) = picked {
            self.select_bank(bank);
        }
    }

    fn entry_browser(&mut self, ui: &mut egui::Ui, height: Option<f32>) {
        let Some(meta) = self.current_bank() else { return };
        // Take the draft out while the table holds it, so the filter widgets
        // can still mutate `self` in the same frame.
        let Some(entries) = self.drafts.remove(&meta.key) else { return };
        let needle = self.entry_query.to_lowercase();
        let role = self.role_filter.clone();
        let visible: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(i, entry)| {
                // a name whose line is not known still has to be reachable
                if let Some(role) = &role
                    && &entry.role != role
                    && (role != "text" || !self.lines_of(*i).is_empty()) {
                        return false;
                    }
                if needle.is_empty() {
                    return true;
                }
                entry.text.to_lowercase().contains(&needle)
                    || entry.speaker.to_lowercase().contains(&needle)
                    || entry.location.to_lowercase().contains(&needle)
            })
            .map(|(i, _)| i)
            .collect();
        let selected = self.selected_entry;
        let mut clicked = None;
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.entry_query)
                    .hint_text("filter these lines (words or a name)\u{2026}")
                    .desired_width(260.0),
            );
            let role_label = match &self.role_filter {
                None => "Lines and names",
                Some(role) if role == "speaker" => "Names only",
                Some(_) => "Lines only",
            };
            egui::ComboBox::from_id_salt("text_role")
                .selected_text(role_label)
                .width(140.0)
                .show_ui(ui, |ui| {
                    for (label, value) in [
                        ("Lines only", Some("text".to_string())),
                        ("Lines and names", None),
                        ("Names only", Some("speaker".to_string())),
                    ] {
                        if ui
                            .selectable_label(self.role_filter == value, label)
                            .clicked()
                        {
                            self.role_filter = value;
                        }
                    }
                });
            ui.label(theme::faint_label(format!(
                "{} of {} shown",
                human_count(visible.len()),
                human_count(entries.len())
            )));
        });
        ui.add_space(4.0);
        let height = height.unwrap_or_else(|| ui.available_height()).max(80.0);
        let row_h = 46.0;
        let spacing = 2.0;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(("game_text_rows", meta.key.clone()))
            .max_height(height)
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.reveal_entry)
            && let Some(pos) = selected.and_then(|s| visible.iter().position(|&i| i == s))
        {
            scroll = scroll.vertical_scroll_offset((pos as f32 * (row_h + spacing) - height * 0.3).max(0.0));
        }
        if visible.is_empty() {
            ui.add_space(24.0);
            crate::ui::widgets::empty_state(
                ui,
                crate::ui::icons::Icon::Search,
                "No lines match",
                "Clear the filter above, or pick another group.",
            );
        } else {
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = spacing;
                scroll.show_rows(ui, row_h, visible.len(), |ui, range| {
                    for row in range {
                        let index = visible[row];
                        let resp = line_row(ui, index, &entries[index], selected == Some(index), row % 2 == 1, row_h);
                        if resp.clicked() {
                            clicked = Some(index);
                        }
                    }
                });
            });
        }
        self.drafts.insert(meta.key, entries);
        if let Some(index) = clicked {
            self.selected_entry = Some(index);
            self.load_edit();
        }
    }

    // ---------------------------------------------------------------- editor
    #[allow(deprecated)] // a fixed widget id is exactly what the palette needs
    fn editor(&mut self, app: &mut ViewerApp, ui: &mut egui::Ui, meta: &BankMeta) {
        let Some(base_bank) = self.bank else { return };
        let selected = self.selected_entry;
        if let Some(index) = selected {
            let want = (meta.key.clone(), index);
            if self.edit_for.as_ref() != Some(&want) {
                self.load_edit();
            }
        }
        let mut edit = std::mem::take(&mut self.edit);
        let mut changed = false;
        let mut save_clicked = false;
        ui.horizontal(|ui| {
            match selected {
                Some(index) => {
                    let (location, role, speaker) = self
                        .entries()
                        .and_then(|entries| entries.get(index))
                        .map(|entry| (entry.location.clone(), entry.role.clone(), entry.speaker.clone()))
                        .unwrap_or_default();
                    let who = if speaker.is_empty() { "No speaker".to_string() } else { speaker.clone() };
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(egui::RichText::new(who).size(17.0).strong().color(theme::TEXT))
                            .on_hover_text(format!("Entry #{index} \u{b7} {}", super::dialogue_names::role_label(&role)));
                        ui.label(theme::dim_label(super::dialogue_names::location_label(&location))).on_hover_text(location);
                    });
                }
                None => {
                    ui.label(theme::dim_label("Pick a line in the list to edit it."));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let dirty = self.dirty_count();
                let busy = self.save_job.is_some();
                if ui
                    .add_enabled(dirty > 0 && !busy && selected.is_some(), theme::save_button(dirty, busy))
                    .on_hover_text(
                        "Rebuild this group with the edited lines and stage its RomFS pack \
                         under mod/romfs (LayeredFS). game_data/ and original/ are never touched",
                    )
                    .clicked()
                {
                    save_clicked = true;
                }
                if dirty > 0
                    && ui
                        .add_enabled(!busy, egui::Button::new("Discard"))
                        .on_hover_text("Throw away every unsaved edit in this group")
                        .clicked()
                {
                    self.drafts.remove(&meta.key);
                    let entries = self
                        .index_mut()
                        .and_then(|index| index.ensure_bank(base_bank).map(|doc| doc.entries.clone()));
                    if let Some(entries) = entries {
                        self.drafts.insert(meta.key.clone(), entries);
                    }
                    self.selected_entry = selected;
                    self.load_edit();
                    self.status_text = "Changes discarded".into();
                    self.status_text_bad = false;
                }
                if busy {
                    ui.spinner();
                    ui.label(theme::faint_label("rebuilding the pack\u{2026}"));
                }
            });
        });
        ui.add_space(8.0);
        if !self.status_text.is_empty() {
            let color = if self.status_text_bad {
                theme::ERR
            } else {
                theme::TEXT_DIM
            };
            ui.label(egui::RichText::new(self.status_text.clone()).color(color));
        }
        if save_clicked {
            self.save(app);
        }

        let width = self.width_override.unwrap_or(meta.box_width);
        let font = self
            .index()
            .and_then(|index| index.bank_font(base_bank))
            .cloned();
        let column_width = ui.available_width().clamp(240.0, 980.0);
        {
            let id = egui::Id::new("game_text_edit");
            let lines = selected.map(|i| self.lines_of(i)).unwrap_or_default();
            for name in selected.map(|i| self.names_of(i)).unwrap_or_default() {
                let Some(mut text) = self.line_text(name) else { continue };
                ui.horizontal(|ui| {
                    ui.label(theme::section_label("NAME")).on_hover_text("The name on the small tab above the talk window.");
                    if ui.add(egui::TextEdit::singleline(&mut text).id_salt(("game_text_name", name)).desired_width(240.0)).changed() {
                        self.set_line_text(name, text);
                    }
                    let others = self.lines_of(name).len().saturating_sub(1);
                    if others > 0 {
                        let s = if others == 1 { "" } else { "s" };
                        ui.label(theme::faint_label(format!("also changes {others} other line{s}")))
                            .on_hover_text("The game keeps this name once for all of these lines.");
                    }
                });
                ui.add_space(6.0);
            }
            ui.label(theme::section_label(if lines.is_empty() { "TEXT" } else { "NAME" })).on_hover_text("Words in {braces} are filled in by the game: names, numbers, pauses and new boxes. Use the buttons below to add them.");
            let response = ui.add(
                egui::TextEdit::multiline(&mut edit)
                    .id(id)
                    .desired_rows(6)
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Monospace)
                    .code_editor(),
            );
            if response.changed() {
                changed = true;
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::faint_label("Insert"));
                for (tag, hint, back) in [
                    ("{PLAYER}", "the hero's / acting character's name", 0),
                    ("{NAME}", "battle: attacker or monster name", 0),
                    ("{TARGET}", "battle: the one being acted on", 0),
                    ("{ITEM}", "item or skill name", 0),
                    ("{NUMBER}", "a number (damage, EXP, value)", 0),
                    ("{CR}", "wait for the player to press a button", 0),
                    ("{PAGE}", "start a new message box", 0),
                    ("{ruby:|}", "furigana: {ruby:base|reading}", 1),
                ] {
                    if crate::ui::widgets::btn(ui, &tag).on_hover_text(hint).clicked() {
                        insert_tag(ui, id, &mut edit, tag, back);
                        changed = true;
                    }
                }
                if crate::ui::widgets::btn(ui, "all tags").on_hover_text(
                    "message-argument slots and formatting switches",
                ).clicked() {
                    self.status_text = dialogues::ARG_NAMES
                        .iter()
                        .map(|(name, slot)| format!("{{v:{slot:X}}}={{{name}}}"))
                        .chain(dialogues::FORMAT_CODES.iter().map(|c| format!("{{FMT:{c:02X}}}")))
                        .collect::<Vec<_>>()
                        .join("  ");
                    self.status_text_bad = false;
                }
            });
            let units = dialogues::encode_tagged(&edit).map(|raw| raw.encode_utf16().count()).unwrap_or(0);
            let limited = font.as_ref().map(|f| f.name.as_str()) == Some("3D14");
            let over = limited && units > MESSAGE_MAX_UNITS;
            ui.label(
                egui::RichText::new(if limited {
                    format!("{units} of {MESSAGE_MAX_UNITS} characters{}", if over { " \u{2014} too long, the game cuts the rest" } else { "" })
                } else {
                    format!("{units} characters")
                })
                .size(11.5)
                .color(if over { theme::ERR } else { theme::TEXT_FAINT }),
            )
            .on_hover_text({
                let tags = tags_of(&edit);
                format!(
                    "{units} UTF-16 units\nCodes used: {}",
                    if tags.is_empty() { "none".to_string() } else { elide(&tags.join(" "), 60) }
                )
            });

            // ---- preview -------------------------------------------------
            use crate::ui::panels::service_talk as st;
            let talk = st::talk_window_bank(&meta.key, &meta.category);
            if talk {
                // the line in the game's own talk window: layout, speaker plate, message boxes, Yes / No window
                // a name is shown over its line, never as something that is said
                let shown_entry = lines.first().copied().or(selected);
                let mut entry = shown_entry.and_then(|i| self.entries().and_then(|e| e.get(i)).cloned()).unwrap_or_default();
                let said = if entry.role == "speaker" {
                    // no line known: only the tab
                    entry.speaker = edit.clone();
                    String::new()
                } else if lines.is_empty() { edit.clone() } else { entry.speaker = edit.clone(); entry.text.clone() };
                let state_id = egui::Id::new(("dlg_talk_preview", meta.key.clone(), selected));
                let (mut page, mut pick2d): (usize, bool) = ui.data(|d| d.get_temp(state_id).unwrap_or((0, false)));
                ui.add_space(12.0);
                ui.label(theme::section_label("IN-GAME TALK WINDOW"));
                let mode2d = match st::bank_mode(&meta.key) {
                    Some(m) => m,
                    None => {
                        ui.horizontal(|ui| {
                            ui.label(theme::faint_label("Window:"));
                            if ui.selectable_label(!pick2d, "3D mode").clicked() {
                                pick2d = false;
                            }
                            if ui.selectable_label(pick2d, "2D mode").clicked() {
                                pick2d = true;
                            }
                        });
                        pick2d
                    }
                };
                let root = app.dirs.root.clone();
                let yesno = st::is_question(&root, &meta.key, entry.offset, entry.id);
                let shown = crate::ui::talk_preview::show(app, ui, mode2d, &entry.speaker, &said, page, column_width - 8.0, yesno);
                if shown.pages > 1 {
                    page = page.min(shown.pages - 1);
                    ui.horizontal(|ui| {
                        if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowLeft, page > 0, "Previous box").clicked() {
                            page -= 1;
                        }
                        ui.label(theme::faint_label(format!("box {} of {}", page + 1, shown.pages)));
                        if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowRight, page + 1 < shown.pages, "Next box").clicked() {
                            page += 1;
                        }
                    });
                }
                if yesno {
                    ui.label(egui::RichText::new("The game asks Yes / No after this line.").color(theme::INFO).size(11.5));
                }
                for note in &shown.notes {
                    ui.label(egui::RichText::new(note).color(theme::WARN).size(11.0));
                }
                ui.data_mut(|d| d.insert_temp(state_id, (page, pick2d)));
            }
            let glyph_box = |this: &Self, ui: &mut egui::Ui| match &font {
                Some(font) => {
                    this.draw_preview(ui, &edit, font, width, column_width);
                    for warning in warnings(&edit, font, width, meta.box_lines) {
                        ui.label(egui::RichText::new(warning).color(theme::WARN).size(12.0));
                    }
                }
                None => {
                    ui.label(theme::dim_label("BFFNT font not loaded; cannot measure this bank"));
                }
            };
            if talk {
                egui::CollapsingHeader::new("Glyph widths and line checks")
                    .id_salt("dlg_glyph_box")
                    .default_open(false)
                    .show(ui, |ui| {
                        glyph_controls(ui, &mut self.zoom, &mut self.width_override, meta.box_width);
                        glyph_box(self, ui)
                    });
            } else {
                ui.label(theme::section_label("PREVIEW WITH THE GAME'S GLYPH WIDTHS"));
                glyph_controls(ui, &mut self.zoom, &mut self.width_override, meta.box_width);
                glyph_box(self, ui);
            }
        }
        ui.add_space(10.0);
        // Inspector: facts about the bank and the selected entry
        egui::CollapsingHeader::new(theme::dim_label("Technical details"))
            .id_salt("dialogue_inspector")
            .default_open(false)
            .show(ui, |ui| {
                let entry = selected.and_then(|i| self.entries().and_then(|e| e.get(i)).cloned());
                let text_now = if selected.is_some() { edit.clone() } else { String::new() };
                let mut rows: Vec<(&str, String)> = vec![
                    ("bank", meta.key.clone()),
                    ("pack / member", format!("{} / {}", meta.pack, meta.member)),
                    ("category", format!("{}  \u{b7}  {}", meta.category, meta.kind)),
                    ("font / box", format!("{}  \u{b7}  {:.0} px, {} lines", meta.font, meta.box_width, meta.box_lines)),
                    ("entries", format!("{} ({} speakers)", meta.count, meta.speakers)),
                ];
                if let Some(entry) = &entry {
                    rows.push(("entry", format!("#{}  at 0x{:X}", entry.id, entry.offset)));
                    rows.push(("role", entry.role.clone()));
                    rows.push(("speaker", entry.speaker.clone()));
                    rows.push(("location", entry.location.clone()));
                    let pages = text_now.matches("[page]").count() + 1;
                    rows.push(("length", format!("{} characters, {} lines, ~{} message page(s)", text_now.chars().count(), text_now.lines().count().max(1), pages)));
                    rows.push(("state", if text_now == entry.text { "unchanged".to_string() } else { "edited (not saved)".to_string() }));
                }
                crate::ui::kv_rows(ui, &rows);
                ui.label(theme::faint_label("Tags (colours, names, pauses) are shown as written; the preview below uses the game's font and box size."));
            });

        if changed
            && let Some(sel) = selected
                && let Some(entries) = self.entries_mut()
                    && let Some(entry) = entries.get_mut(sel)
                        && entry.text != edit {
                            let old = entry.text.clone();
                            entry.text = edit.clone();
                            let k = meta.key.clone();
                            let same = self.undo.last().is_some_and(|(key, i, _)| *key == k && *i == sel);
                            if !same {
                                self.undo.push((k, sel, old));
                                if self.undo.len() > 200 {
                                    self.undo.remove(0);
                                }
                            }
                            self.redo.clear();
                            self.renamed(&meta.key, sel);
                        }
        self.edit = edit;
    }

    fn draw_preview(
        &self,
        ui: &mut egui::Ui,
        tagged: &str,
        font: &GlyphFont,
        width: f32,
        available: f32,
    ) {
        let pages = split_pages(tagged);
        // Fit the game's pixel box into the space the column really has.
        let scale = (self.zoom)
            .min((available - 16.0) / width.max(1.0))
            .max(0.35);
        let line_h = (font.height.max(12) as f32) * scale;
        let pad = 6.0 * scale;
        let box_w = width * scale;
        let text_color = theme::TEXT;
        for (page_index, page) in pages.iter().enumerate() {
            if pages.len() > 1 {
                ui.label(theme::faint_label(format!(
                    "message box {} of {}",
                    page_index + 1,
                    pages.len()
                )));
            }
            let lines = page.len().max(1) as f32;
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(box_w + pad * 2.0 + 4.0, lines * line_h + pad * 2.0),
                egui::Sense::hover(),
            );
            let painter = ui.painter();
            painter.rect_filled(rect, 3.0, egui::Color32::from_rgb(0x0c, 0x0d, 0x12));
            painter.rect_stroke(
                rect,
                3.0,
                egui::Stroke::new(1.0, theme::ACCENT_DIM),
                egui::StrokeKind::Inside,
            );
            let font_id = egui::FontId::proportional(line_h * 0.86);
            let chip_bg = egui::Color32::from_rgb(0x23, 0x2a, 0x36);
            for (line_index, line) in page.iter().enumerate() {
                let y = rect.top() + pad + line_index as f32 * line_h;
                let mut x = rect.left() + pad;
                for piece in line {
                    match piece {
                        Piece::Text(c) => {
                            let color = if font.has(*c) {
                                text_color
                            } else {
                                theme::ERR
                            };
                            painter.text(
                                egui::pos2(x, y),
                                egui::Align2::LEFT_TOP,
                                c.to_string(),
                                font_id.clone(),
                                color,
                            );
                            x += font.advance(*c) as f32 * scale;
                        }
                        Piece::Var(slot) => {
                            let w = dialogues::var_width(font) * scale;
                            painter.rect_filled(
                                egui::Rect::from_min_size(
                                    egui::pos2(x, y + 1.0),
                                    egui::vec2(w, line_h - 2.0),
                                ),
                                2.0,
                                chip_bg,
                            );
                            painter.text(
                                egui::pos2(x + 2.0, y + line_h * 0.12),
                                egui::Align2::LEFT_TOP,
                                arg_label(*slot),
                                egui::FontId::proportional((line_h * 0.55).max(8.0)),
                                theme::TEXT_DIM,
                            );
                            x += w;
                        }
                        Piece::Cr | Piece::Newline | Piece::Page => {}
                    }
                }
                if x > rect.right() - pad {
                    painter.line_segment(
                        [
                            egui::pos2(rect.right() - 1.0, rect.top()),
                            egui::pos2(rect.right() - 1.0, rect.bottom()),
                        ],
                        egui::Stroke::new(2.0, theme::ERR),
                    );
                }
            }
        }
        ui.label(theme::faint_label(format!(
            "{} font \u{b7} {} glyph height \u{b7} box {} px \u{b7} {:.1}\u{d7}",
            font.name, font.height, width, scale
        )));
    }

    // ---------------------------------------------------------------- save
    /// File > Save All: rebuild the open bank and stage its pack.
    pub fn save_open_bank(&mut self, app: &mut ViewerApp) {
        self.save(app);
    }

    fn save(&mut self, app: &mut ViewerApp) {
        if let Some(bank) = self.bank {
            self.save_queue.push(bank);
            self.save_next(&app.dirs.root);
        }
    }

    /// Save All: also the banks that are not open.
    pub fn save_all_banks(&mut self, root: &std::path::Path) {
        self.save_queue = self.unsaved_banks();
        self.save_next(root);
    }

    /// Saves run one after another; each rebuilds a pack.
    fn save_next(&mut self, root: &std::path::Path) {
        while self.save_job.is_none() && !self.save_queue.is_empty() {
            let bank = self.save_queue.remove(0);
            if !self.changed_lines(bank).is_empty() {
                self.save_bank(root, bank);
                if self.save_job.is_none() {
                    self.save_queue.clear(); // the status line says why
                }
            }
        }
    }

    fn save_bank(&mut self, root: &std::path::Path, bank: usize) {
        let Some(meta) = self.index().and_then(|ix| ix.banks.get(bank)).cloned() else { return };
        let Some(entries) = self.drafts.get(&meta.key).cloned() else { return };
        for entry in &entries {
            if let Err(err) = dialogues::encode_tagged(&entry.text) {
                self.status_text = format!("cannot save {}: {err}", entry.location);
                self.status_text_bad = true;
                return;
            }
        }
        let Some(doc) = self
            .index()
            .and_then(|index| index.bank_document(bank, &entries))
        else {
            self.status_text = "cannot build the bank document".into();
            self.status_text_bad = true;
            return;
        };
        let path = root
            .join("build")
            .join("text_edits")
            .join(format!("{}.json", meta.key));
        if let Some(parent) = path.parent()
            && std::fs::create_dir_all(parent).is_err() {
                self.status_text = format!("cannot create {}", parent.shown());
                self.status_text_bad = true;
                return;
            }
        match std::fs::write(&path, serde_json::to_vec_pretty(&doc).unwrap_or_default()) {
            Ok(()) => {}
            Err(err) => {
                self.status_text = format!("cannot write {}: {err}", path.shown());
                self.status_text_bad = true;
                return;
            }
        }
        let root = root.to_path_buf();
        self.save_root = root.clone();
        let key = meta.key.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.save_job = Some(rx);
        self.save_entries = Some((bank, entries));
        self.status_text = format!("wrote {} - rebuilding the pack\u{2026}", path.shown());
        self.status_text_bad = false;
        std::thread::spawn(move || {
            // in-process port of `tools/text_tool.py save-mod` (dqxi_formats::text)
            let message = match dqxi_formats::text::cmd_save_mod(&root, &key, &path, None) {
                Ok(lines) => Ok(lines.join("\n").trim().to_string()),
                Err(err) => Err(format!(
                    "text rebuild failed: {err}. The edited JSON is at {}; retry with \
                     dqxi text save-mod --bank {key} --json <file>",
                    path.shown()
                )),
            };
            let _ = tx.send(message);
        });
    }

    /// Why the last save did not work.
    pub fn save_error(&self) -> Option<&str> {
        self.status_text_bad.then_some(self.status_text.as_str())
    }

    pub fn saving(&self) -> bool {
        self.save_job.is_some()
    }

    pub(crate) fn poll_save(&mut self, ctx: &egui::Context) {
        // Take the receiver out: the arms below mutate `self`.
        let Some(rx) = self.save_job.take() else { return };
        match rx.try_recv() {
            Ok(Ok(text)) => {
                self.status_text = format!("saved: {text}");
                self.status_text_bad = false;
                if let Some((bank, entries)) = self.save_entries.take() {
                    if let Some(index) = self.index_mut() {
                        index.set_bank_entries(bank, entries);
                    }
                    // The draft now matches the cached bank again, so the
                    // "unsaved changes" count drops to zero.
                    self.load_edit();
                }
                let root = std::mem::take(&mut self.save_root);
                self.save_next(&root);
            }
            Ok(Err(text)) => {
                self.status_text = text;
                self.status_text_bad = true;
                self.save_entries = None;
                self.save_queue.clear();
            }
            Err(TryRecvError::Empty) => {
                // still rebuilding the PACK
                self.save_job = Some(rx);
                ctx.request_repaint_after(std::time::Duration::from_millis(150));
            }
            Err(TryRecvError::Disconnected) => {
                self.status_text = "the save job stopped without a result".into();
                self.status_text_bad = true;
                self.save_entries = None;
                self.save_queue.clear();
            }
        }
    }
}

/// Insert a palette tag at the text cursor (falls back to the end).
/// Size of the glyph-width preview and the line width it checks against.
fn glyph_controls(ui: &mut egui::Ui, zoom: &mut f32, width_override: &mut Option<f32>, box_width: f32) {
    ui.horizontal(|ui| {
        ui.label(theme::faint_label("Preview size"));
        ui.spacing_mut().slider_width = 110.0;
        ui.add(egui::Slider::new(zoom, 0.5..=3.0).show_value(false))
            .on_hover_text(format!("{:.0} % of the game's pixels", *zoom * 100.0));
        ui.add_space(8.0);
        let mut width = width_override.unwrap_or(box_width);
        ui.label(theme::faint_label("Line width"));
        if ui
            .add(egui::DragValue::new(&mut width).range(40.0..=900.0).speed(1.0).suffix(" px"))
            .on_hover_text("How wide a line may get before it overflows the message box, in game pixels. Only for this check; the game is not changed.")
            .changed()
        {
            *width_override = Some(width);
        }
        if width_override.is_some() && crate::ui::widgets::btn_small(ui, "Reset").on_hover_text("Back to this group's own width").clicked() {
            *width_override = None;
        }
    });
}

/// One line of the list: who says it and where on top, the words below.
fn line_row(ui: &mut egui::Ui, index: usize, entry: &TextEntry, selected: bool, odd: bool, h: f32) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let p = ui.painter();
    let bg = if selected {
        theme::BG_SELECT
    } else if resp.hovered() {
        theme::BG_HOVER
    } else if odd {
        theme::BG_PANEL
    } else {
        egui::Color32::TRANSPARENT
    };
    p.rect_filled(rect, 5.0, bg);
    if selected {
        p.rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(3.0, h)), 2.0, theme::ACCENT);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let one_line = |text: String, font: egui::FontId, color: egui::Color32, max_w: f32| {
        let mut job = egui::text::LayoutJob::single_section(text, egui::TextFormat::simple(font, color));
        job.wrap = egui::text::TextWrapping {
            max_width: max_w.max(10.0),
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('\u{2026}'),
        };
        p.layout_job(job)
    };
    let left = rect.left() + 12.0;
    let right = rect.right() - 10.0;
    let top = rect.top() + 6.0;
    // id on the right, faint: it is for people who already know it
    let id = one_line(format!("#{index}"), egui::FontId::monospace(10.5), theme::TEXT_FAINT, 80.0);
    let id_w = id.size().x;
    p.galley(egui::pos2(right - id_w, top + 1.0), id, theme::TEXT_FAINT);
    let mut x = left;
    if entry.role != "text" {
        let tag = one_line(super::dialogue_names::role_label(&entry.role).to_string(), egui::FontId::proportional(10.5), theme::INFO, 80.0);
        let tr = egui::Rect::from_min_size(egui::pos2(x, top), tag.size() + egui::vec2(10.0, 2.0));
        p.rect_filled(tr, 3.0, egui::Color32::from_rgba_unmultiplied(0x6d, 0xb3, 0xf2, 28));
        p.galley(tr.min + egui::vec2(5.0, 1.0), tag, theme::INFO);
        x = tr.right() + 6.0;
    }
    let (who, who_color) = if entry.speaker.trim().is_empty() {
        ("No speaker".to_string(), theme::TEXT_FAINT)
    } else {
        (entry.speaker.clone(), if selected { theme::ACCENT } else { theme::TEXT })
    };
    let who = one_line(who, egui::FontId::proportional(12.5), who_color, (right - id_w - 16.0 - x) * 0.45);
    let who_w = who.size().x;
    p.galley(egui::pos2(x, top), who, who_color);
    x += who_w + 10.0;
    let place = super::dialogue_names::location_label(&entry.location);
    let place = one_line(place, egui::FontId::proportional(11.5), theme::TEXT_FAINT, right - id_w - 16.0 - x);
    p.galley(egui::pos2(x, top + 1.5), place, theme::TEXT_FAINT);
    let words = plain_text(&entry.text).split_whitespace().collect::<Vec<_>>().join(" ");
    let words_color = if selected { theme::TEXT } else { theme::TEXT_DIM };
    let words = one_line(words, egui::FontId::proportional(12.5), words_color, right - left);
    p.galley(egui::pos2(left, top + 19.0), words, words_color);
    resp.on_hover_text(entry.location.clone())
}

fn insert_tag(ui: &egui::Ui, id: egui::Id, text: &mut String, tag: &str, back: usize) {
    let state = egui::text_edit::TextEditState::load(ui.ctx(), id);
    let cursor = state
        .as_ref()
        .and_then(|state| state.cursor.char_range())
        .map(|range| range.primary.index.0)
        .unwrap_or_else(|| text.chars().count());
    let byte = char_to_byte(text, cursor);
    text.insert_str(byte, tag);
    let new_cursor = cursor + tag.chars().count() - back;
    if let Some(mut state) = state {
        state
            .cursor
            .set_char_range(Some(egui::text_selection::CCursorRange::one(
                egui::epaint::text::cursor::CCursor::new(new_cursor),
            )));
        state.store(ui.ctx(), id);
    }
}

fn char_to_byte(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map(|(byte, _)| byte)
        .unwrap_or(text.len())
}

/// Display label of a U+0004 slot in the preview.
fn arg_label(slot: u8) -> String {
    if let Some((name, _)) = ARG_NAMES.iter().find(|(_, value)| *value == slot) {
        return format!("{{{name}}}");
    }
    if FORMAT_CODES.contains(&slot) {
        return format!("{{FMT:{slot:02X}}}");
    }
    format!("{{v:{slot:X}}}")
}

/// Tagged text split into message boxes -> lines -> pieces, for the preview.
fn split_pages(tagged: &str) -> Vec<Vec<Vec<Piece>>> {
    let mut pages: Vec<Vec<Vec<Piece>>> = vec![vec![Vec::new()]];
    for piece in dialogues::pieces(tagged).unwrap_or_default() {
        match piece {
            Piece::Page => pages.push(vec![Vec::new()]),
            Piece::Newline => {
                if let Some(page) = pages.last_mut() {
                    page.push(Vec::new());
                }
            }
            other => {
                if let Some(line) = pages.last_mut().and_then(|page| page.last_mut()) {
                    line.push(other);
                }
            }
        }
    }
    pages
}

/// What the game would do wrong with this text, in plain words.
fn warnings(tagged: &str, font: &GlyphFont, width: f32, lines: usize) -> Vec<String> {
    let mut out = Vec::new();
    if let Err(err) = dialogues::encode_tagged(tagged) {
        out.push(format!("tag error: {err}"));
        return out;
    }
    let measure = dialogues::measure(tagged, font);
    if !measure.missing.is_empty() {
        let list: Vec<String> = measure
            .missing
            .iter()
            .take(12)
            .map(|c| format!("{c} (U+{:04X})", *c as u32))
            .collect();
        out.push(format!(
            "{} glyph(s) missing from {}: {}",
            measure.missing.len(),
            font.name,
            list.join(", ")
        ));
    }
    for (page, widths) in measure.pages.iter().enumerate() {
        for (line, w) in widths.iter().enumerate() {
            if *w > width {
                out.push(format!(
                    "message {} line {}: {:.0} px, the box holds {:.0} px",
                    page + 1,
                    line + 1,
                    w,
                    width
                ));
            }
        }
        if widths.len() > lines {
            out.push(format!(
                "message {} has {} lines; the box shows {}",
                page + 1,
                widths.len(),
                lines
            ));
        }
    }
    if font.name == "3D14" && measure.units > MESSAGE_MAX_UNITS {
        out.push(format!(
            "{} UTF-16 units: the message buffer holds {MESSAGE_MAX_UNITS}, \
             the rest is cut off",
            measure.units
        ));
    }
    out
}

#[cfg(test)]
mod text_panel_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn text_undo_and_redo_swap_the_entry_text() {
        let mut panel = DialoguesPanel::default();
        let entry = |t: &str| TextEntry { id: 0, offset: 0, role: "text".into(), speaker: String::new(), location: String::new(), text: t.into() };
        panel.drafts.insert("bank".into(), vec![entry("new")]);
        panel.undo.push(("bank".into(), 0, "old".into()));
        assert!(panel.can_undo() && !panel.can_redo());
        panel.undo_action();
        assert_eq!(panel.drafts["bank"][0].text, "old");
        assert!(!panel.can_undo() && panel.can_redo());
        panel.redo_action();
        assert_eq!(panel.drafts["bank"][0].text, "new");
    }

    /// Every name of the game's dialogue belongs to a line and is hidden behind it; renaming reaches the line.
    #[test]
    fn names_belong_to_their_lines() {
        let root = crate::utils::project_root();
        let mut index = TextIndex::load(&root);
        if !index.available() {
            return;
        }
        let (mut names, mut shared, mut several, mut lost) = (0, 0, 0, vec![]);
        for bank in 0..index.banks.len() {
            index.ensure_names(bank);
            let (Some(doc), Some(of)) = (index.entries_for(bank), index.names(bank)) else { continue };
            for (i, e) in doc.entries.iter().enumerate() {
                if e.role == "speaker" {
                    names += 1;
                    shared += (of.lines_of(i).len() > 1) as usize;
                    if of.lines_of(i).is_empty() {
                        lost.push((doc.bank.clone(), i));
                    }
                } else if let Some(&first) = of.of_line(i).first() {
                    several += (of.of_line(i).len() > 1) as usize;
                    // the same text can also stand somewhere without a name
                    assert!(e.speaker.is_empty() || doc.entries[first].text == e.speaker, "{} #{i}", doc.bank);
                }
            }
        }
        println!("{names} names, {shared} over several lines, {several} lines with several names, {} without a line", lost.len());
        // a name over an empty line stays in the list
        assert!(lost.len() * 100 <= names, "{lost:?}");

        let bank = index.banks.iter().position(|b| b.key == "param/region/r001/npc_ie").unwrap();
        let mut panel = DialoguesPanel { text: TextLoad::Ready(Box::new(index)), ..Default::default() };
        panel.select_bank(bank);
        let line = panel.selected_entry.unwrap();
        let name = panel.names_of(line)[0];
        assert_eq!(panel.listed(name), line);
        let old = panel.line_text(name).unwrap();
        panel.set_line_text(name, "Somebody".into());
        assert_eq!(panel.entries().unwrap()[line].speaker, "Somebody");
        assert_eq!(panel.dirty_count(), 1);
        panel.undo_action();
        assert_eq!((panel.entries().unwrap()[line].speaker.clone(), panel.selected_entry), (old, Some(line)));
        assert_eq!(panel.dirty_count(), 0);
    }

    fn font() -> Option<GlyphFont> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?;
        let data = std::fs::read(root.join("game_data/romfs/font/3D14.bffnt")).ok()?;
        GlyphFont::parse("3D14", &data)
    }

    #[test]
    fn preview_splits_message_boxes_and_lines() {
        let pages = split_pages("one\ntwo{PAGE}three");
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].len(), 2);
        assert_eq!(pages[1].len(), 1);
        // {CR} is a button wait, not a line break
        let pages = split_pages("a{CR}b");
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].len(), 1);
        assert_eq!(pages[0][0].len(), 3); // 'a', the wait, 'b'
    }

    #[test]
    fn palette_labels_are_readable() {
        assert_eq!(arg_label(1), "{PLAYER}");
        assert_eq!(arg_label(8), "{NUMBER}");
        assert_eq!(arg_label(0x66), "{FMT:66}");
        assert_eq!(arg_label(0x20), "{v:20}");
    }

    #[test]
    fn character_offsets_handle_multibyte_text() {
        let text = "あい{PLAYER}";
        assert_eq!(char_to_byte(text, 0), 0);
        assert_eq!(char_to_byte(text, 2), 6);
        assert_eq!(char_to_byte(text, 3), 7);
        assert_eq!(char_to_byte(text, 99), text.len());
    }

    #[test]
    fn warnings_name_missing_glyphs_and_overflow() {
        let Some(font) = font() else { return };
        let missing = warnings("ok \u{10FFFD}", &font, 321.0, 3);
        assert!(missing.iter().any(|w| w.contains("missing")), "{missing:?}");
        let long = "word ".repeat(80);
        let wide = warnings(&long, &font, 120.0, 3);
        assert!(wide.iter().any(|w| w.contains("px")), "{wide:?}");
        let many = warnings("a\nb\nc\nd", &font, 321.0, 3);
        assert!(many.iter().any(|w| w.contains("4 lines")), "{many:?}");
        assert!(warnings("short line", &font, 321.0, 3).is_empty());
        assert!(warnings("{BOGUS}", &font, 321.0, 3)
            .iter()
            .any(|w| w.starts_with("tag error")));
    }
}

