//! Global search across every catalogue.

use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui;

use crate::app::{Section, ViewerApp};
use crate::data::dialogues::TextIndex;
use crate::theme;
use crate::utils::{elide, human_count, human_size};

const PER_SCOPE: usize = 80;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    All,
    Areas,
    Textures,
    Models,
    Layouts,
    Scripts,
    Tables,
    Audio,
    Code,
    Dialogues,
}

const SCOPES: [Scope; 10] = [
    Scope::All,
    Scope::Areas,
    Scope::Textures,
    Scope::Models,
    Scope::Layouts,
    Scope::Scripts,
    Scope::Tables,
    Scope::Audio,
    Scope::Code,
    Scope::Dialogues,
];

impl Scope {
    fn label(self) -> &'static str {
        match self {
            Scope::All => "Everything",
            Scope::Areas => "Map areas",
            Scope::Textures => "Textures",
            Scope::Models => "Models",
            Scope::Layouts => "Layouts",
            Scope::Scripts => "Scripts",
            Scope::Tables => "Tables",
            Scope::Audio => "Audio",
            Scope::Code => "Code",
            Scope::Dialogues => "Dialogues",
        }
    }
}

enum Jump {
    Area(String),
    Texture(String),
    Model(String),
    Layout(String),
    Script(String),
    Table(String),
    Audio(String),
    Code(String),
    /// a line of the game's own text: bank and string offset
    Dialogue { bank: String, offset: u64 },
}

struct Hit {
    scope: &'static str,
    /// what a person reads first: the readable name when there is one
    label: String,
    /// internal id (file stem, area code, row number), shown faint on the right
    id: String,
    detail: String,
    jump: Jump,
}

/// Looks through every line of the game off the UI thread: reading all text banks takes a moment the first time.
struct TextSearch {
    queries: Sender<String>,
    found: Receiver<(String, Vec<Hit>)>,
    /// the query whose answer is still on its way
    waiting: String,
}

impl TextSearch {
    fn start(root: std::path::PathBuf) -> Self {
        let (queries, asked) = channel::<String>();
        let (tx, found) = channel();
        std::thread::spawn(move || {
            let mut index = TextIndex::load(&root);
            while let Ok(mut query) = asked.recv() {
                // typing sends one query per key: only the last one counts
                while let Ok(newer) = asked.try_recv() {
                    query = newer;
                }
                let mut hits = vec![];
                for hit in index.search(&query, 4 * PER_SCOPE) {
                    let Some(entry) = index.ensure_bank(hit.bank).and_then(|doc| doc.entries.get(hit.entry)).cloned() else { continue };
                    if entry.role == "speaker" {
                        continue;
                    }
                    let meta = &index.banks[hit.bank];
                    let place = super::dialogue_names::base_name(meta);
                    hits.push(Hit {
                        scope: "dialogues",
                        label: elide(&hit.text.split_whitespace().collect::<Vec<_>>().join(" "), 110),
                        id: String::new(),
                        detail: if hit.speaker.is_empty() { place } else { format!("{}  \u{b7}  {place}", hit.speaker) },
                        jump: Jump::Dialogue { bank: meta.key.clone(), offset: entry.offset },
                    });
                    if hits.len() == PER_SCOPE {
                        break;
                    }
                }
                if tx.send((query, hits)).is_err() {
                    return;
                }
            }
        });
        Self { queries, found, waiting: String::new() }
    }
}

pub struct SearchPanel {
    text: Option<TextSearch>,
    pub query: String,
    scope: Scope,
    hits: Vec<Hit>,
    totals: Vec<(&'static str, usize)>,
    elapsed_ms: f32,
    pub dirty: bool,
}

impl Default for SearchPanel {
    fn default() -> Self {
        Self {
            text: None,
            query: String::new(),
            scope: Scope::All,
            hits: Vec::new(),
            totals: Vec::new(),
            elapsed_ms: 0.0,
            dirty: false,
        }
    }
}

impl SearchPanel {
    pub fn request(&mut self, query: &str) {
        self.query = query.to_string();
        self.dirty = true;
    }

    pub fn reset(&mut self) {
        self.query.clear();
        self.hits.clear();
        self.totals.clear();
        self.dirty = true;
    }

    pub fn summary(&self) -> String {
        if self.searching() {
            "searching the dialogue\u{2026}".into()
        } else if self.query.trim().is_empty() {
            "no search yet".into()
        } else if self.hits.is_empty() {
            "no matches".into()
        } else {
            let total: usize = self.totals.iter().map(|(_, n)| *n).sum();
            format!("{} matches \u{b7} {:.0} ms", human_count(total), self.elapsed_ms)
        }
    }

    /// Takes in the lines the text search found.
    fn poll(&mut self, ctx: &egui::Context) {
        let Some(text) = &mut self.text else { return };
        while let Ok((query, hits)) = text.found.try_recv() {
            if query == text.waiting {
                text.waiting.clear();
                self.totals.push(("Dialogues", hits.len()));
                self.hits.extend(hits);
            }
        }
        if !text.waiting.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }
    }

    fn searching(&self) -> bool {
        self.text.as_ref().is_some_and(|t| !t.waiting.is_empty())
    }

    fn run(&mut self, root: &std::path::Path, data: Option<&crate::app::Data>) {
        let Some(data) = data else { return };
        let started = std::time::Instant::now();
        let query = self.query.trim().to_string();
        let lower = query.to_lowercase();
        self.hits.clear();
        self.totals.clear();
        if query.is_empty() {
            return;
        }
        let wanted = |scope: Scope| self.scope == Scope::All || self.scope == scope;

        if wanted(Scope::Areas) {
            let matches: Vec<&String> = data
                .areas
                .areas
                .iter()
                .filter(|a| {
                    a.to_lowercase().contains(&lower)
                        || data
                            .areas
                            .display_name(a)
                            .is_some_and(|n| n.to_lowercase().contains(&lower))
                })
                .collect();
            self.totals.push(("Areas", matches.len()));
            for area in matches.iter().take(PER_SCOPE) {
                let dossier = data.areas.dossier(area);
                let label = match data.areas.display_name(area) {
                    Some(name) => name.to_string(),
                    None => (*area).clone(),
                };
                self.hits.push(Hit {
                    scope: "areas",
                    label,
                    id: (*area).clone(),
                    detail: format!(
                        "{} assets \u{b7} {} textures \u{b7} {} models \u{b7} {} scripts",
                        dossier.asset_count(),
                        dossier.textures.len(),
                        dossier.models.len(),
                        dossier.scripts.len()
                    ),
                    jump: Jump::Area((*area).clone()),
                });
            }
        }
        if wanted(Scope::Textures) {
            let found = data.textures.search(&query, None, None);
            self.totals.push(("Textures", found.len()));
            for index in found.iter().take(PER_SCOPE) {
                let tex = &data.textures.items[*index];
                self.hits.push(Hit {
                    scope: "textures",
                    label: tex.name.clone(),
                    id: String::new(),
                    detail: format!("{}  \u{b7}  {}  \u{b7}  {}", tex.pack, tex.dims(), human_size(tex.size)),
                    jump: Jump::Texture(tex.name.clone()),
                });
            }
        }
        if wanted(Scope::Models) {
            let found = data.models.search(&query, None);
            self.totals.push(("Models", found.len()));
            for index in found.iter().take(PER_SCOPE) {
                let model = &data.models.items[*index];
                let (label, id) = match &model.display_name {
                    Some(name) if !name.is_empty() => (name.clone(), model.name.clone()),
                    _ => (model.name.clone(), String::new()),
                };
                self.hits.push(Hit {
                    scope: "models",
                    label,
                    id,
                    detail: format!("{}  \u{b7}  {}", model.category, human_size(model.size)),
                    jump: Jump::Model(model.name.clone()),
                });
            }
        }
        if wanted(Scope::Layouts) {
            let found = data.layouts.search(&query, None, None);
            self.totals.push(("Layouts", found.len()));
            for index in found.iter().take(PER_SCOPE) {
                let layout = &data.layouts.items[*index];
                self.hits.push(Hit {
                    scope: "layouts",
                    label: layout.stem.clone(),
                    id: String::new(),
                    detail: format!("{}  \u{b7}  {}  \u{b7}  {}", layout.pack, layout.kind, human_size(layout.size)),
                    jump: Jump::Layout(layout.stem.clone()),
                });
            }
        }
        if wanted(Scope::Scripts) {
            let found = data.scripts.search(&query);
            self.totals.push(("Scripts", found.len()));
            for index in found.iter().take(PER_SCOPE) {
                let script = &data.scripts.items[*index];
                self.hits.push(Hit {
                    scope: "scripts",
                    label: script.area.clone(),
                    id: String::new(),
                    detail: human_size(script.size),
                    jump: Jump::Script(script.area.clone()),
                });
            }
        }
        if wanted(Scope::Tables) {
            let found = data.tables.search(&query, None, true);
            self.totals.push(("Tables", found.len()));
            for index in found.iter().take(PER_SCOPE) {
                let table = &data.tables.items[*index];
                let (label, id) = if !table.title.is_empty() && table.title != table.name {
                    (table.title.clone(), table.name.clone())
                } else {
                    (table.name.clone(), String::new())
                };
                self.hits.push(Hit {
                    scope: "tables",
                    label,
                    id,
                    detail: format!("{}  \u{b7}  {}", table.category, human_size(table.size)),
                    jump: Jump::Table(table.name.clone()),
                });
            }
        }
        if wanted(Scope::Audio) {
            let found = data.audio.search_streams(&query, None);
            self.totals.push(("Audio", found.len()));
            for index in found.iter().take(PER_SCOPE) {
                let stream = &data.audio.streams[*index];
                self.hits.push(Hit {
                    scope: "audio",
                    label: stream.name.clone(),
                    id: String::new(),
                    detail: human_size(stream.size),
                    jump: Jump::Audio(stream.name.clone()),
                });
            }
        }
        if wanted(Scope::Code) {
            let found = data.code.search(&query, None, 200_000);
            self.totals.push(("Code", found.len()));
            for index in found.iter().take(PER_SCOPE) {
                let func = &data.code.functions[*index];
                self.hits.push(Hit {
                    scope: "code",
                    label: func.name.clone(),
                    id: String::new(),
                    detail: format!("{}  \u{b7}  {} bytes  \u{b7}  {}", func.addr_hex(), func.size, func.mode),
                    jump: Jump::Code(func.addr_hex()),
                });
            }
        }
        if wanted(Scope::Dialogues) && query.chars().count() > 1 {
            let text = self.text.get_or_insert_with(|| TextSearch::start(root.to_path_buf()));
            text.waiting = query.clone();
            let _ = text.queries.send(query);
        } else if let Some(text) = &mut self.text {
            text.waiting.clear();
        }
        self.elapsed_ms = started.elapsed().as_secs_f32() * 1000.0;
    }
}

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    if app.panels.search.dirty {
        let data = app.data.as_deref();
        let panel = &mut app.panels.search;
        panel.dirty = false;
        panel.run(&app.dirs.root, data);
    }
    app.panels.search.poll(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(theme::heading("Search"));
        ui.label(theme::faint_label(app.panels.search.summary()));
    });
    ui.horizontal(|ui| {
        let edit_resp = ui.add(
            egui::TextEdit::singleline(&mut app.panels.search.query)
                .hint_text("Search everything\u{2026}")
                .desired_width(420.0),
        );
        if std::mem::take(&mut app.focus_search) {
            edit_resp.request_focus();
        }
        if edit_resp.changed() {
            app.panels.search.dirty = true;
        }
        if !app.panels.search.query.is_empty()
            && crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Clear search").clicked()
        {
            app.panels.search.reset();
        }
        let scope = app.panels.search.scope;
        egui::ComboBox::from_id_salt("search_scope")
            .selected_text(scope.label())
            .width(140.0)
            .show_ui(ui, |ui| {
                for option in SCOPES {
                    if ui.selectable_label(app.panels.search.scope == option, option.label()).clicked() {
                        app.panels.search.scope = option;
                        app.panels.search.dirty = true;
                    }
                }
            });
        if crate::ui::widgets::btn(ui, "Search").clicked() {
            app.panels.search.dirty = true;
        }
        let totals = app.panels.search.totals.clone();
        if !totals.is_empty() {
            ui.label(theme::faint_label(
                totals
                    .iter()
                    .map(|(scope, count)| format!("{scope} {}", human_count(*count)))
                    .collect::<Vec<_>>()
                    .join("  \u{b7}  "),
            ));
        }
    });
    ui.separator();

    let mut jump: Option<Jump> = None;
    let hits = &app.panels.search.hits;
    if hits.is_empty() {
        let q = app.panels.search.query.trim();
        let msg = if q.is_empty() {
            "Type a query to search every catalogue at once.".to_string()
        } else if app.panels.search.searching() {
            "Searching the dialogue\u{2026}".to_string()
        } else {
            format!("No matches for \"{q}\".")
        };
        ui.label(theme::faint_label(msg));
        return;
    }
    let mut index = 0usize;
    egui::ScrollArea::vertical()
        .id_salt("search_results")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut current_scope = "";
            for hit in hits.iter() {
                if hit.scope != current_scope {
                    current_scope = hit.scope;
                    let total = app
                        .panels
                        .search
                        .totals
                        .iter()
                        .find(|(name, _)| name.to_lowercase().starts_with(current_scope))
                        .map(|(_, count)| *count)
                        .unwrap_or(0);
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "{}  \u{b7}  {} matches",
                            scope_title(current_scope),
                            human_count(total)
                        ))
                        .color(theme::TEXT_DIM)
                        .strong(),
                    );
                }
                let response = result_row(ui, hit);
                // a result is a link: one click opens it
                if response.clicked() {
                    index = hits.iter().position(|h| std::ptr::eq(h, hit)).unwrap_or(0);
                    jump = Some(clone_jump(&hit.jump));
                }
            }
            let _ = index;
        });
    if let Some(jump) = jump {
        apply_jump(app, jump);
    }
}

/// One result: readable name first (bright), details in a second column (dim), the internal
/// id faint on the right edge. Full-width hover row, double-click opens it.
fn result_row(ui: &mut egui::Ui, hit: &Hit) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 24.0), egui::Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, 5.0, theme::BG_HOVER);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let cy = rect.center().y;
    let long = hit.scope == "dialogues";
    let name_w = if long { (w * 0.62).max(260.0) } else { (w * 0.34).clamp(220.0, 460.0) };
    let name = p.layout_no_wrap(hit.label.clone(), egui::FontId::proportional(12.5), theme::TEXT);
    let name_rect = egui::Rect::from_min_max(rect.min + egui::vec2(10.0, 0.0), egui::pos2(rect.left() + 10.0 + name_w - 12.0, rect.bottom()));
    p.with_clip_rect(name_rect).galley(egui::pos2(name_rect.left(), cy - name.size().y * 0.5), name, theme::TEXT);
    let id_w = if hit.id.is_empty() {
        0.0
    } else {
        let g = p.layout_no_wrap(hit.id.clone(), egui::FontId::monospace(11.0), theme::TEXT_FAINT);
        let gw = g.size().x;
        p.galley(egui::pos2(rect.right() - 10.0 - gw, cy - g.size().y * 0.5), g, theme::TEXT_FAINT);
        gw + 20.0
    };
    let detail_rect = egui::Rect::from_min_max(egui::pos2(rect.left() + 10.0 + name_w, rect.top()), egui::pos2(rect.right() - 10.0 - id_w, rect.bottom()));
    let d = p.layout_no_wrap(hit.detail.clone(), egui::FontId::proportional(12.0), theme::TEXT_DIM);
    p.with_clip_rect(detail_rect).galley(egui::pos2(detail_rect.left(), cy - d.size().y * 0.5), d, theme::TEXT_DIM);
    resp
}

fn clone_jump(jump: &Jump) -> Jump {
    match jump {
        Jump::Area(v) => Jump::Area(v.clone()),
        Jump::Texture(v) => Jump::Texture(v.clone()),
        Jump::Model(v) => Jump::Model(v.clone()),
        Jump::Layout(v) => Jump::Layout(v.clone()),
        Jump::Script(v) => Jump::Script(v.clone()),
        Jump::Table(v) => Jump::Table(v.clone()),
        Jump::Audio(v) => Jump::Audio(v.clone()),
        Jump::Code(v) => Jump::Code(v.clone()),
        Jump::Dialogue { bank, offset } => Jump::Dialogue { bank: bank.clone(), offset: *offset },
    }
}

fn apply_jump(app: &mut ViewerApp, jump: Jump) {
    match jump {
        Jump::Area(area) => app.open_area(&area),
        Jump::Texture(name) => app.open_textures(&name, None),
        Jump::Model(name) => app.open_model(&name),
        Jump::Layout(stem) => app.open_layout(&stem),
        Jump::Script(area) => app.open_scripts(&area),
        Jump::Table(name) => app.open_tables(&name),
        Jump::Audio(name) => app.open_audio(&name),
        Jump::Code(addr) => app.open_code(&addr),
        Jump::Dialogue { bank, offset } => {
            app.panels.dialogues.request_bank(&bank, Some(offset), None);
            app.set_section(Section::Dialogues);
        }
    }
}

fn scope_title(scope: &str) -> &'static str {
    match scope {
        "areas" => "Map areas",
        "textures" => "Textures",
        "models" => "Models",
        "layouts" => "Layouts",
        "scripts" => "Scripts",
        "tables" => "Tables",
        "audio" => "Audio",
        "code" => "Code",
        _ => "Dialogues",
    }
}

pub fn _unused(_: Section) {}
