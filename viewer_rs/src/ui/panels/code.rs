//! Decompiled code browser: function catalogue + source trees.

use eframe::egui;

use crate::app::ViewerApp;
use crate::theme;
use crate::ui::code_symbols::CSymbols;
use crate::ui::code_view::{self, CodeView, CodeViewOutput, Nav, NoSymbols, Target};
use crate::ui::{Lang, TextState};

/// Where the Code panel was, for Back / Forward.
#[derive(Clone, PartialEq, Debug)]
enum Loc {
    Func(usize),
    File(std::path::PathBuf, usize),
}

fn view_id(name: &str) -> egui::Id {
    egui::Id::unique(("code_view", name))
}
use crate::utils::{human_count, human_size};

const FUNCS_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::left("code_list", "Functions", crate::ui::icons::Icon::Tree);
const FILES_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::left("code_files", "Files", crate::ui::icons::Icon::Folder);

/// Rows per page in the function and file lists.
pub const PAGE: usize = 250;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Functions,
    Sources,
}

pub struct CodePanel {
    pub query: String,
    mode: Option<String>,
    list: Vec<usize>,
    selected: Option<usize>,
    dirty: bool,
    request: Option<String>,
    text: TextState,
    tab: Tab,
    group: usize,
    groups: Vec<(String, Vec<(String, std::path::PathBuf, u64)>)>,
    file_selected: Option<usize>,
    file_text: TextState,
    page: usize,
    file_page: usize,
    /// show Ghidra's raw output instead of the readable view
    raw: bool,
    /// C source, assembly listing, patch diff or the assembly editor
    view: View,
    /// assembly listing of the selected function (from `tools.code_edit show`)
    asm: TextState,
    asm_for: Option<u32>,
    /// editable copy of the listing for the selected function
    edit: String,
    edit_for: Option<u32>,
    job: crate::ui::tool_job::ToolJob,
    /// what the running job is for: "show", "load-edit", "apply", "revert"
    job_kind: String,
    message: String,
    back: Vec<Loc>,
    forward: Vec<Loc>,
    /// file shown in the Sources tab (also files opened by go-to-definition)
    open_file: Option<std::path::PathBuf>,
    /// 1-based line to reveal in the current view once its text is loaded
    pending_line: Option<usize>,
    /// address to reveal in the assembly listing once it is loaded
    pending_addr: Option<u32>,
    caret: Option<(usize, usize)>,
    /// Find Usages panel: the symbol shown, and whether only calls are listed
    usages_for: Option<String>,
    usages_calls_only: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Source,
    Assembly,
    Diff,
    Edit,
}

impl Default for CodePanel {
    fn default() -> Self {
        Self {
            query: String::new(),
            mode: None,
            list: Vec::new(),
            selected: None,
            dirty: true,
            request: None,
            text: TextState::default(),
            tab: Tab::Functions,
            group: 0,
            groups: Vec::new(),
            file_selected: None,
            file_text: TextState::default(),
            page: 0,
            file_page: 0,
            raw: false,
            view: View::Source,
            asm: TextState::default(),
            asm_for: None,
            edit: String::new(),
            edit_for: None,
            job: Default::default(),
            job_kind: String::new(),
            message: String::new(),
            back: Vec::new(),
            forward: Vec::new(),
            open_file: None,
            pending_line: None,
            pending_addr: None,
            caret: None,
            usages_for: None,
            usages_calls_only: false,
        }
    }
}

impl CodePanel {
    pub fn request(&mut self, query: &str) {
        self.request = Some(query.to_string());
        self.dirty = true;
    }

    pub fn reset(&mut self) {
        self.query.clear();
        self.mode = None;
        self.dirty = true;
    }

    fn here(&self) -> Option<Loc> {
        match self.tab {
            Tab::Functions => self.selected.map(Loc::Func),
            Tab::Sources => self
                .open_file
                .clone()
                .map(|p| Loc::File(p, self.caret.map(|c| c.0).unwrap_or(1))),
        }
    }

    /// Remember where we are before jumping somewhere else.
    fn remember(&mut self) {
        if let Some(here) = self.here() {
            if self.back.last() != Some(&here) {
                self.back.push(here);
                if self.back.len() > 100 {
                    self.back.remove(0);
                }
            }
            self.forward.clear();
        }
    }

    fn go(&mut self, loc: Loc) {
        match loc {
            Loc::Func(index) => {
                self.tab = Tab::Functions;
                if self.selected != Some(index) {
                    self.selected = Some(index);
                    self.text = TextState::default();
                }
            }
            Loc::File(path, line) => {
                self.tab = Tab::Sources;
                if self.open_file.as_ref() != Some(&path) {
                    self.open_file = Some(path);
                    self.file_text = TextState::default();
                }
                self.pending_line = Some(line);
            }
        }
    }

    fn step(&mut self, nav: Nav) {
        let here = self.here();
        let loc = match nav {
            Nav::Back => self.back.pop(),
            Nav::Forward => self.forward.pop(),
        };
        let Some(loc) = loc else { return };
        if let Some(here) = here {
            match nav {
                Nav::Back => self.forward.push(here),
                Nav::Forward => self.back.push(here),
            }
        }
        self.go(loc);
    }
}

/// Act on what a code view reported: go-to-definition, back/forward, caret.
fn handle(app: &mut ViewerApp, out: CodeViewOutput) {
    if out.caret.is_some() {
        app.panels.code.caret = out.caret;
    }
    if let Some(nav) = out.nav {
        app.panels.code.step(nav);
    }
    if let Some(word) = out.find_usages {
        find_usages(app, &word);
    }
    let Some(target) = out.goto else { return };
    match target {
        Target::Line(line) => app.panels.code.pending_line = Some(line),
        Target::Range(..) => {}
        Target::FunctionLine(addr, line) => {
            let Some(index) = app.data.as_deref().and_then(|d| d.code.find_addr(addr)) else { return };
            let panel = &mut app.panels.code;
            panel.remember();
            panel.go(Loc::Func(index));
            panel.view = View::Source;
            panel.raw = false;
            panel.pending_line = Some(line);
        }
        Target::Function(addr) => {
            let Some((index, start, has_c)) = app.data.as_deref().and_then(|d| {
                let i = d.code.find_addr(addr)?;
                let f = &d.code.functions[i];
                Some((i, f.address, !f.file.as_os_str().is_empty()))
            }) else {
                app.status = format!("no function contains 0x{addr:08X}");
                return;
            };
            let panel = &mut app.panels.code;
            panel.remember();
            panel.go(Loc::Func(index));
            if addr != start {
                panel.view = View::Assembly;
                panel.pending_addr = Some(addr);
            } else if !has_c && panel.view == View::Source {
                panel.view = View::Assembly;
            }
        }
        Target::File { path, line } => {
            app.panels.code.remember();
            if app.panels.code.groups.is_empty() {
                let dirs = app.dirs.clone();
                if let Some(data) = app.data.as_mut() {
                    app.panels.code.groups = data.code.source_groups(&dirs).to_vec();
                }
            }
            let panel = &mut app.panels.code;
            // select the file in its tree when it is listed there
            for (g, (_, files)) in panel.groups.iter().enumerate() {
                if let Some(row) = files.iter().position(|(_, p, _)| *p == path) {
                    panel.group = g;
                    panel.file_selected = Some(row);
                    panel.file_page = row / PAGE;
                    break;
                }
            }
            panel.go(Loc::File(path, line));
        }
        Target::Script { area, line } => app.open_script_at(&area, line, ""),
    }
}

/// Open the usages panel for a word: a function (any spelling, `func_XXXXXXXX` included) or a global.
fn find_usages(app: &mut ViewerApp, word: &str) {
    let Some(data) = app.data.as_deref() else { return };
    let code = &data.code;
    let name = code
        .find_name(word)
        .map(|i| code.functions[i].name.clone())
        .or_else(|| code.symbols.globals.contains_key(word).then(|| word.to_string()))
        .or_else(|| {
            let hex = word.trim_start_matches('#').trim_start_matches("0x");
            u32::from_str_radix(hex, 16).ok().and_then(|a| code.find_addr(a)).map(|i| code.functions[i].name.clone())
        });
    match name {
        Some(name) => app.panels.code.usages_for = Some(name),
        None => app.status = format!("{word} is not a function or global the code index knows"),
    }
}

/// Bottom panel listing where `usages_for` is named; click a row to open it at that line.
fn usages_panel(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let Some(name) = app.panels.code.usages_for.clone() else { return };
    let mut close = false;
    let mut open: Option<(usize, u32)> = None;
    egui::Panel::bottom(egui::Id::unique("code_usages_panel"))
        .resizable(true)
        .default_size(220.0)
        .size_range(90.0..=600.0)
        .frame(egui::Frame::new().fill(theme::BG_RAISED).inner_margin(egui::Margin::same(6)))
        .show(ui, |ui| {
            let Some(data) = app.data.as_deref() else { return };
            let code = &data.code;
            let calls_only = &mut app.panels.code.usages_calls_only;
            let list = code.usages.get(&name);
            ui.horizontal(|ui| {
                ui.label(theme::accent(format!("Usages of {name}")));
                match list {
                    Some(list) => {
                        let calls = list.iter().filter(|u| u.call).count();
                        let callers: std::collections::HashSet<usize> = list.iter().map(|u| u.caller).collect();
                        ui.label(theme::faint_label(format!(
                            "{} usage(s) in {} function(s)  \u{b7}  {calls} call(s)",
                            list.len(),
                            callers.len()
                        )));
                    }
                    None if code.usages.ready() => {
                        ui.label(theme::faint_label("no usages in the decompiled sources"));
                    }
                    None => {
                        ui.spinner();
                        ui.label(theme::faint_label("indexing the decompiled sources\u{2026}"));
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Close").clicked() {
                        close = true;
                    }
                    ui.toggle_value(calls_only, "calls only")
                        .on_hover_text("Hide references that only take the address or read the value");
                });
            });
            ui.separator();
            let Some(list) = list else { return };
            let rows: Vec<&crate::data::code_usages::Usage> =
                list.iter().filter(|u| u.call || !*calls_only).collect();
            egui::ScrollArea::vertical()
                .id_salt("code_usages_rows")
                .auto_shrink([false, false])
                .show_rows(ui, 18.0, rows.len(), |ui, range| {
                    for u in &rows[range] {
                        let caller = code.functions.get(u.caller).map(|f| f.name.as_str()).unwrap_or("?");
                        let resp = ui
                            .horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(egui::vec2(260.0, 16.0), egui::Sense::hover());
                                ui.painter().with_clip_rect(r).text(
                                    r.left_center(),
                                    egui::Align2::LEFT_CENTER,
                                    crate::utils::elide(caller, 36),
                                    egui::FontId::proportional(12.0),
                                    theme::COL_FUNC,
                                );
                                ui.label(theme::faint_label(format!("{:>4}", u.line)));
                                ui.label(
                                    egui::RichText::new(if u.call { "call" } else { "ref " })
                                        .size(10.0)
                                        .color(if u.call { theme::OK } else { theme::TEXT_FAINT }),
                                );
                                ui.label(theme::mono(u.snippet.clone()).size(11.5).color(theme::TEXT_DIM));
                            })
                            .response
                            .interact(egui::Sense::click());
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if resp.clicked() {
                            open = Some((u.caller, u.line));
                        }
                    }
                });
        });
    if close {
        app.panels.code.usages_for = None;
    }
    if let Some((caller, line)) = open {
        let panel = &mut app.panels.code;
        panel.remember();
        panel.go(Loc::Func(caller));
        panel.view = View::Source;
        panel.raw = false;
        panel.pending_line = Some(line as usize);
    }
}

/// "Ln 3, Col 7 · C" status strip at the bottom of a code view.
fn caret_bar(ui: &mut egui::Ui, id: &str, caret: Option<(usize, usize)>, lang: &str) {
    egui::Panel::bottom(egui::Id::unique(("code_caret_bar", id)))
        .resizable(false)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::symmetric(6, 2)))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some((l, c)) = caret {
                    ui.label(theme::faint_label(format!("Ln {l}, Col {c}")));
                }
                ui.label(theme::faint_label(lang.to_string()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(theme::faint_label(
                        "Ctrl+Click / F12 definition \u{b7} hover for docs \u{b7} Ctrl+F find \u{b7} Ctrl+G line \u{b7} Alt+\u{2190}/\u{2192} back",
                    ));
                });
            });
        });
}

/// Show `text` read-only with the C/ARM symbol table.
fn symbol_view(app: &ViewerApp, ui: &mut egui::Ui, name: &str, text: &str, lang: Lang) -> CodeViewOutput {
    let id = view_id(name);
    caret_bar(ui, name, app.panels.code.caret, lang_name(lang));
    match app.data.as_deref() {
        Some(data) if matches!(lang, Lang::C | Lang::Asm) => {
            let symbols = CSymbols { code: &data.code };
            CodeView::new(id, lang, &symbols).show_read_only(ui, text)
        }
        _ => CodeView::new(id, lang, &NoSymbols).show_read_only(ui, text),
    }
}

fn lang_name(lang: Lang) -> &'static str {
    match lang {
        Lang::C => "C",
        Lang::Asm => "ARM assembly",
        Lang::Nut => "Squirrel",
        Lang::NutAsm => "Squirrel bytecode",
        Lang::Json => "JSON",
        Lang::Python => "Python",
        Lang::Plain => "text",
    }
}

/// A row of the page's top bars, padded: the page itself runs edge to edge (its docks bring their own padding).
fn top_bar(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
        ui.horizontal(add);
    });
}

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    if app.data.is_none() {
        ui.label(theme::dim_label("indexing decompiled code\u{2026}"));
        return;
    }
    if let Some(data) = app.data.as_mut()
        && !data.code.ready {
            data.code.ensure(&app.dirs);
        }
    // keep the request: the search below selects its first match and records history
    if let Some(query) = app.panels.code.request.clone() {
        app.panels.code.remember();
        app.panels.code.query = query;
        app.panels.code.dirty = true;
        app.panels.code.tab = Tab::Functions;
    }
    // The source trees are only needed by the Sources tab, so scan them when it is first opened.
    if app.panels.code.tab == Tab::Sources && app.panels.code.groups.is_empty() {
        let dirs = app.dirs.clone();
        if let Some(data) = app.data.as_mut() {
            let groups = data.code.source_groups(&dirs).to_vec();
            app.panels.code.groups = groups;
        }
    }
    if app.panels.code.dirty
        && let Some(data) = app.data.as_deref() {
            let panel = &mut app.panels.code;
            panel.list = data.code.search(&panel.query, panel.mode.as_deref(), 20000);
            panel.dirty = false;
            panel.page = 0;
            if let Some(query) = panel.request.take() {
                panel.query = query;
                panel.list = data.code.search(&panel.query, panel.mode.as_deref(), 20000);
                if let Some(first) = panel.list.first().copied() {
                    panel.selected = Some(first);
                    panel.text = TextState::default();
                }
            }
        }

    top_bar(ui, |ui| {
        ui.label(theme::heading("Engine Code"));
        let (functions, discovered, lifted) = app
            .data
            .as_deref()
            .map(|d| (d.code.functions.len(), d.code.total_discovered, d.code.decompiled_count))
            .unwrap_or((0, 0, 0));
        ui.label(theme::faint_label(format!(
            "3DS binary (code.bin)  \u{b7}  {} functions  \u{b7}  {} lifted",
            human_count(functions),
            human_count(lifted)
        )))
        .on_hover_text(format!("{} total discovered functions in the 3DS ARM executable (for reverse-engineering engine behavior; game events live in Scripts)", human_count(discovered)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            for (label, tab) in [("Sources & assembly", Tab::Sources), ("Decompiled functions", Tab::Functions)] {
                if ui.selectable_label(app.panels.code.tab == tab, label).clicked() {
                    app.panels.code.tab = tab;
                }
            }
            ui.separator();
            let (fwd, back) = (!app.panels.code.forward.is_empty(), !app.panels.code.back.is_empty());
            if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowRight, fwd, "Forward (Alt+Right)").clicked() {
                app.panels.code.step(Nav::Forward);
            }
            if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::ArrowLeft, back, "Back (Alt+Left, mouse back button)").clicked() {
                app.panels.code.step(Nav::Back);
            }
        });
    });
    ui.separator();
    match app.panels.code.tab {
        Tab::Functions => functions_tab(app, ui),
        Tab::Sources => sources_tab(app, ui),
    }
}

fn functions_tab(app: &mut ViewerApp, ui: &mut egui::Ui) {
    top_bar(ui, |ui| {
        if ui
            .add(
                egui::TextEdit::singleline(&mut app.panels.code.query)
                    .hint_text("Search name or paste 0x00100050\u{2026}")
                    .desired_width(320.0),
            )
            .changed()
        {
            app.panels.code.dirty = true;
        }
        for (label, value) in [("all", None), ("arm", Some("arm")), ("thumb", Some("thumb"))] {
            if ui
                .selectable_label(app.panels.code.mode.as_deref() == value, label)
                .clicked()
            {
                app.panels.code.mode = value.map(|v| v.to_string());
                app.panels.code.dirty = true;
            }
        }
        let (patched, version) = app
            .data
            .as_deref()
            .map(|d| (d.code.patched_count(), d.code.version_label.clone()))
            .unwrap_or_default();
        if patched > 0 {
            let on = app.panels.code.mode.as_deref() == Some("patched");
            if ui
                .selectable_label(on, egui::RichText::new(format!("patched ({patched})")).color(theme::ACCENT))
                .on_hover_text(format!("Functions and code caves the {version} patch changed or added"))
                .clicked()
            {
                app.panels.code.mode = if on { None } else { Some("patched".into()) };
                app.panels.code.dirty = true;
            }
        }
        ui.label(theme::faint_label(format!(
            "{} matches",
            human_count(app.panels.code.list.len())
        )));
        if crate::ui::widgets::btn(ui, "Copy address").clicked()
            && let Some(index) = app.panels.code.selected
                && let Some(func) = app.data.as_deref().and_then(|d| d.code.functions.get(index)) {
                    ui.ctx().copy_text(func.addr_hex());
                }
    });
    let panel = egui::Panel::left("code_list")
        .resizable(true)
        .default_size(340.0)
        .size_range(240.0..=700.0)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(6)));
    FUNCS_DOCK.show(ui, panel, |ui| {
            FUNCS_DOCK.header(ui, |_| {});
            let total = app.panels.code.list.len();
            pager(ui, &mut app.panels.code.page, total);
            let start = (app.panels.code.page * PAGE).min(total);
            let list = app.panels.code.list[start..(start + PAGE).min(total)].to_vec();
            let selected = app.panels.code.selected;
            let mut clicked = None;
            let nav = crate::ui::list_nav(ui.ctx(), &list, selected.as_ref());
            if let Some((item, _)) = &nav {
                clicked = Some(item.clone());
            }
            let nav_row = nav.map(|(_, r)| r);
            use egui_extras::{Column, TableBuilder};
            use crate::ui::TableNav;
            TableBuilder::new(ui)
                .id_salt("code_scroll")
                .nav_scroll(nav_row)
                .striped(true)
                .resizable(true)
                .sense(egui::Sense::click())
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .auto_shrink([false, false])
                .column(Column::remainder().at_least(140.0).clip(true))
                .column(Column::exact(92.0))
                .header(20.0, |mut header| {
                    for title in ["Function", "Address"] {
                        header.col(|ui| {
                            ui.label(theme::faint_label(title));
                        });
                    }
                })
                .body(|body| {
                    body.rows(17.0, list.len(), |mut row| {
                        let index = list[row.index()];
                        let Some(func) = app.data.as_deref().and_then(|d| d.code.functions.get(index))
                        else {
                            return;
                        };
                        row.set_selected(selected == Some(index));
                        row.col(|ui| {
                            match &func.patch {
                                Some(kind) => {
                                    ui.label(
                                        egui::RichText::new(format!("\u{25cf} {}", func.name))
                                            .size(12.0)
                                            .color(theme::ACCENT),
                                    )
                                    .on_hover_text(patch_kind_text(kind));
                                }
                                None => {
                                    ui.label(egui::RichText::new(func.name.clone()).size(12.0));
                                }
                            }
                        });
                        row.col(|ui| {
                            ui.label(theme::mono(func.addr_hex()));
                        });
                        if row.response().clicked() {
                            clicked = Some(index);
                        }
                    });
                });
            if let Some(index) = clicked {
                if app.panels.code.selected != Some(index) {
                    app.panels.code.remember();
                }
                app.panels.code.selected = Some(index);
                app.panels.code.text = TextState::default();
                let is_cave = app
                    .data
                    .as_deref()
                    .and_then(|d| d.code.functions.get(index))
                    .map(|f| f.file.as_os_str().is_empty())
                    .unwrap_or(false);
                if is_cave && app.panels.code.view == View::Source {
                    app.panels.code.view = View::Assembly;
                }
            }
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(6)))
        .show(ui, |ui| {
            usages_panel(app, ui);
            let Some(index) = app.panels.code.selected else {
                crate::ui::widgets::empty_state(ui, crate::ui::icons::Icon::Search, "No function open", "Pick a function on the left, or paste an address (0x00100050) into the search box to jump to it.");
                return;
            };
            detail(app, ui, index);
        });
}

fn patch_kind_text(kind: &str) -> &'static str {
    match kind {
        "hook" => "changed by the patch: branches into the patch's own code",
        "cave" => "code the patch added (code cave in free space)",
        _ => "instructions or literals changed by the patch",
    }
}

fn detail(app: &mut ViewerApp, ui: &mut egui::Ui, index: usize) {
    let Some(func) = app.data.as_deref().and_then(|d| d.code.functions.get(index)).cloned() else {
        return;
    };
    let patch = app.data.as_deref().and_then(|d| d.code.patch_of(index)).cloned();
    let version = app.data.as_deref().map(|d| d.code.version_label.clone()).unwrap_or_default();
    let has_c = !func.file.as_os_str().is_empty();
    poll_job(app, func.address);

    ui.horizontal(|ui| {
        ui.label(theme::heading(func.name.clone()));
        ui.label(theme::dim_label(format!(
            "{}  \u{b7}  {} bytes  \u{b7}  {}",
            func.addr_hex(),
            func.size,
            func.mode
        )));
    });
    if let Some(p) = &patch {
        egui::Frame::new()
            .fill(theme::BG_RAISED)
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "\u{25cf} Changed by the {version} patch \u{2014} {} ({} bytes)",
                        patch_kind_text(&p.kind),
                        p.changed_bytes
                    ))
                    .color(theme::ACCENT),
                );
                for link in &p.links {
                    ui.label(theme::dim_label(link.clone()));
                }
                for note in p.notes.iter().take(6) {
                    ui.label(theme::faint_label(note.clone()));
                }
                if has_c {
                    ui.label(theme::faint_label(
                        "The C views show the retail code (decompiled before the patch); Assembly, Patch diff and Edit show the patched bytes.",
                    ));
                }
            });
    }
    ui.horizontal(|ui| {
        let panel = &mut app.panels.code;
        let pick = |ui: &mut egui::Ui, on: bool, enabled: bool, label: &str, tip: &str| -> bool {
            ui.add_enabled(enabled, egui::Button::selectable(on, label)).on_hover_text(tip).clicked()
        };
        if pick(ui, panel.view == View::Source && !panel.raw, has_c, "Readable", "Names, self->fields, plain types (tools/readable_c.py)") {
            panel.view = View::Source;
            panel.raw = false;
            panel.text = TextState::default();
        }
        if pick(ui, panel.view == View::Source && panel.raw, has_c, "Raw Ghidra", "Ghidra's output exactly as generated") {
            panel.view = View::Source;
            panel.raw = true;
            panel.text = TextState::default();
        }
        if pick(ui, panel.view == View::Assembly, true, "Assembly", "The instructions as they are now: mod/code/code.bin, else the active game version") {
            panel.view = View::Assembly;
        }
        let diff = patch.as_ref().map(|p| !p.original.is_empty()).unwrap_or(false);
        if pick(ui, panel.view == View::Diff, diff, "Patch diff", "Retail instructions next to the patched ones") {
            panel.view = View::Diff;
        }
        if pick(ui, panel.view == View::Edit, true, "Edit assembly", "Change this function; saved into mod/code/code.bin") {
            panel.view = View::Edit;
        }
        let count = app.data.as_deref().and_then(|d| d.code.usages.count(&func.name));
        let label = match count {
            Some(n) => format!("Usages ({n})"),
            None => "Usages\u{2026}".to_string(),
        };
        if ui
            .selectable_label(app.panels.code.usages_for.as_deref() == Some(func.name.as_str()), label)
            .on_hover_text("Where this function is called or referenced in the decompiled C (Alt+F7 on any name)")
            .clicked()
        {
            app.panels.code.usages_for = if app.panels.code.usages_for.as_deref() == Some(func.name.as_str()) {
                None
            } else {
                Some(func.name.clone())
            };
        }
        if has_c {
            ui.label(theme::faint_label(func.file.to_string_lossy()));
        }
    });
    ui.separator();
    match app.panels.code.view {
        View::Source if has_c => {
            if app.panels.code.text.lines.is_empty() {
                let readable = readable_path(&app.dirs, &func.file, &func.readable_name()).filter(|_| !app.panels.code.raw);
                let text = match readable.and_then(|p| crate::utils::read_text(&p).ok()) {
                    Some(text) => text,
                    None => app.data.as_mut().map(|d| d.code.text(index)).unwrap_or_default(),
                };
                let mut state = TextState::default();
                state.set(&text, Lang::C);
                app.panels.code.text = state;
            }
            let state = std::mem::take(&mut app.panels.code.text);
            if let Some(line) = app.panels.code.pending_line.take() {
                code_view::reveal_line(ui.ctx(), view_id("c"), &state.text, line);
            }
            let out = symbol_view(app, ui, "c", &state.text, Lang::C);
            app.panels.code.text = state;
            handle(app, out);
        }
        View::Source | View::Assembly => {
            if app.panels.code.asm_for != Some(func.address) && !app.panels.code.job.running() {
                start_job(app, "show", vec!["show".into(), func.addr_hex()], None);
            }
            if app.panels.code.asm_for != Some(func.address) {
                ui.label(theme::faint_label("disassembling\u{2026}"));
            } else {
                let state = std::mem::take(&mut app.panels.code.asm);
                if let Some(addr) = app.panels.code.pending_addr.take() {
                    let key = format!("{addr:08X}");
                    if let Some(line) = state.text.lines().position(|l| l.starts_with(&key)) {
                        code_view::reveal_line(ui.ctx(), view_id("asm"), &state.text, line + 1);
                    }
                } else if let Some(line) = app.panels.code.pending_line.take() {
                    code_view::reveal_line(ui.ctx(), view_id("asm"), &state.text, line);
                }
                let out = symbol_view(app, ui, "asm", &state.text, Lang::Asm);
                app.panels.code.asm = state;
                handle(app, out);
            }
        }
        View::Diff => diff_view(ui, patch.as_ref()),
        View::Edit => edit_view(app, ui, &func, &version),
    }
}

fn start_job(app: &mut ViewerApp, kind: &str, args: Vec<String>, stdin: Option<String>) {
    let root = app.dirs.root.clone();
    let panel = &mut app.panels.code;
    if panel.job.running() {
        return;
    }
    panel.job_kind = kind.to_string();
    panel.job.start(&root, kind, "tools.code_edit", args, stdin);
}

fn poll_job(app: &mut ViewerApp, address: u32) {
    let Some(result) = app.panels.code.job.poll() else { return };
    let kind = app.panels.code.job_kind.clone();
    let panel = &mut app.panels.code;
    match kind.as_str() {
        "show" => {
            let mut state = TextState::default();
            state.set(if result.ok { &result.stdout } else { &result.stderr }, Lang::Asm);
            panel.asm = state;
            panel.asm_for = Some(address);
        }
        "load-edit" => {
            if result.ok {
                panel.edit = result.stdout.clone();
                panel.edit_for = Some(address);
                panel.message.clear();
            } else {
                panel.message = result.summary();
            }
        }
        _ => {
            panel.message = result.summary();
            if result.ok {
                // the listings changed: load them again
                panel.asm_for = None;
                if kind == "revert" {
                    panel.edit_for = None;
                }
            }
        }
    }
    if kind == "apply" || kind == "revert" || (!result.ok && kind != "show") {
        app.status = format!("code edit: {}", app.panels.code.message);
    }
}

fn diff_view(ui: &mut egui::Ui, patch: Option<&crate::data::versions::CodePatch>) {
    let Some(p) = patch else {
        ui.label(theme::faint_label("This function is the same in the retail game and the active version."));
        return;
    };
    // listing lines are "ADDRESS  BYTES     insn": show the bytes and the instruction
    let body = |line: &str| line.get(10..).unwrap_or("").to_string();
    egui::ScrollArea::both().id_salt("code_diff").auto_shrink([false, false]).show(ui, |ui| {
        egui::Grid::new("code_diff_grid").striped(true).spacing([16.0, 2.0]).show(ui, |ui| {
            ui.label(theme::faint_label("address"));
            ui.label(theme::faint_label("retail"));
            ui.label(theme::faint_label("patched"));
            ui.end_row();
            let n = p.original.len().max(p.patched.len());
            for i in 0..n {
                let a = p.original.get(i).map(String::as_str).unwrap_or("");
                let b = p.patched.get(i).map(String::as_str).unwrap_or("");
                let changed = a != b;
                let addr = b.get(..8).or_else(|| a.get(..8)).unwrap_or("");
                ui.label(theme::mono(addr.to_string()));
                ui.label(theme::mono(body(a)).color(if changed { theme::ERR } else { theme::TEXT_DIM }));
                ui.label(theme::mono(body(b)).color(if changed { theme::OK } else { theme::TEXT_DIM }));
                ui.end_row();
            }
        });
    });
}

fn edit_view(app: &mut ViewerApp, ui: &mut egui::Ui, func: &crate::data::code::Function, version: &str) {
    let busy = app.panels.code.job.running();
    if app.panels.code.edit_for != Some(func.address) {
        if !busy {
            start_job(app, "load-edit", vec!["show".into(), func.addr_hex()], None);
        }
        ui.label(theme::faint_label("loading the listing\u{2026}"));
        return;
    }
    ui.horizontal(|ui| {
        if ui
            .add_enabled(!busy, theme::filled_button("Assemble & save to mod", theme::ACCENT))
            .on_hover_text("Assembles the listing at this address (it must fit in the function and be ARMv6K-only) into mod/code/code.bin")
            .clicked()
        {
            let text = app.panels.code.edit.clone();
            start_job(app, "apply", vec!["apply".into(), func.addr_hex(), "--asm".into(), "-".into()], Some(text));
        }
        if ui
            .add_enabled(!busy, egui::Button::new(format!("Revert to {version}")))
            .on_hover_text("Puts the active game version's bytes back for this function")
            .clicked()
        {
            start_job(app, "revert", vec!["revert".into(), func.addr_hex()], None);
        }
        if ui.add_enabled(!busy, egui::Button::new("Reload")).clicked() {
            app.panels.code.edit_for = None;
        }
        if busy {
            ui.spinner();
        }
        let msg = app.panels.code.message.clone();
        if !msg.is_empty() {
            let ok = app.panels.code.job.last.as_ref().map(|r| r.ok).unwrap_or(true);
            ui.label(egui::RichText::new(msg).color(if ok { theme::OK } else { theme::ERR }));
        }
    });
    ui.label(theme::faint_label(
        "One instruction per line; the address and bytes columns are ignored. Branch targets are absolute (bl #0x724a00). Comments start with ; or @.",
    ));
    caret_bar(ui, "edit", app.panels.code.caret, "ARM assembly (editable) \u{b7} Ctrl+/ comment \u{b7} Ctrl+D duplicate");
    let mut edit = std::mem::take(&mut app.panels.code.edit);
    let out = match app.data.as_deref() {
        Some(data) => {
            let symbols = CSymbols { code: &data.code };
            CodeView::new(view_id("edit"), Lang::Asm, &symbols).show_editable(ui, &mut edit)
        }
        None => CodeView::new(view_id("edit"), Lang::Asm, &NoSymbols).show_editable(ui, &mut edit),
    };
    app.panels.code.edit = edit;
    handle(app, out);
}

fn sources_tab(app: &mut ViewerApp, ui: &mut egui::Ui) {
    top_bar(ui, |ui| {
        let groups: Vec<String> = app
            .panels
            .code
            .groups
            .iter()
            .map(|(name, files)| format!("{name}  ({})", files.len()))
            .collect();
        for (index, label) in groups.iter().enumerate() {
            if ui
                .selectable_label(app.panels.code.group == index, label)
                .clicked()
            {
                app.panels.code.group = index;
                app.panels.code.file_page = 0;
                app.panels.code.file_selected = None;
            }
        }
    });
    ui.separator();
    let files = app
        .panels
        .code
        .groups
        .get(app.panels.code.group)
        .map(|(_, files)| files.clone())
        .unwrap_or_default();
    let panel = egui::Panel::left("code_files")
        .exact_size(330.0)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(6)));
    FILES_DOCK.show(ui, panel, |ui| {
            FILES_DOCK.header(ui, |_| {});
            let selected = app.panels.code.file_selected;
            let mut clicked = None;
            pager(ui, &mut app.panels.code.file_page, files.len());
            let start = (app.panels.code.file_page * PAGE).min(files.len());
            let end = (start + PAGE).min(files.len());
            egui::ScrollArea::vertical()
                .id_salt("code_files_scroll")
                .auto_shrink([false, false])
                .show_rows(ui, 17.0, end - start, |ui, range| {
                    for row in range.start + start..range.end + start {
                        let (rel, _, size) = &files[row];
                        let text = egui::RichText::new(format!(
                            "{:<44} {:>9}",
                            crate::utils::elide(rel, 44),
                            human_size(*size)
                        ))
                        .monospace()
                        .size(11.0);
                        if ui.selectable_label(selected == Some(row), text).clicked() {
                            clicked = Some(row);
                        }
                    }
                });
            if let Some(row) = clicked {
                if let Some((_, path, _)) = files.get(row)
                    && app.panels.code.open_file.as_ref() != Some(path) {
                        app.panels.code.remember();
                        app.panels.code.open_file = Some(path.clone());
                        app.panels.code.file_text = TextState::default();
                    }
                app.panels.code.file_selected = Some(row);
            }
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(6)))
        .show(ui, |ui| {
            usages_panel(app, ui);
            let Some(path) = app.panels.code.open_file.clone() else {
                crate::ui::widgets::empty_state(ui, crate::ui::icons::Icon::Folder, "No source file open", "Pick a file on the left to read the decompiled source or its assembly.");
                return;
            };
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            let rel = crate::data::rel_string(&path, &app.dirs.root);
            if app.panels.code.file_text.lines.is_empty() {
                let text = crate::utils::read_text(&path).unwrap_or_else(|e| format!("// {e}"));
                let mut state = TextState::default();
                state.set(&text, Lang::from_ext(path.extension().and_then(|e| e.to_str()).unwrap_or("")));
                app.panels.code.file_text = state;
            }
            ui.horizontal(|ui| {
                ui.label(theme::heading(
                    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                ));
                ui.label(theme::dim_label(format!(
                    "{}  \u{b7}  {} lines  \u{b7}  {}",
                    rel,
                    human_count(app.panels.code.file_text.lines.len()),
                    human_size(size)
                )));
                if crate::ui::widgets::btn(ui, "Copy path").clicked() {
                    ui.ctx().copy_text(path.to_string_lossy().into_owned());
                }
            });
            ui.separator();
            let state = std::mem::take(&mut app.panels.code.file_text);
            if let Some(line) = app.panels.code.pending_line.take() {
                code_view::reveal_line(ui.ctx(), view_id("file"), &state.text, line);
            }
            let lang = state.lang;
            let out = symbol_view(app, ui, "file", &state.text, lang);
            app.panels.code.file_text = state;
            handle(app, out);
        });
}

/// decomp/ghidra/<rel> -> decomp/readable/<rel> when the readable view exists.
fn readable_path(dirs: &crate::utils::Dirs, file: &std::path::Path, readable_name: &str) -> Option<std::path::PathBuf> {
    let by_name = dirs.decomp.join("readable").join("functions").join(readable_name);
    if by_name.is_file() {
        return Some(by_name);
    }
    let rel = file.strip_prefix(dirs.decomp.join("ghidra")).ok()?;
    let path = dirs.decomp.join("readable").join(rel);
    path.is_file().then_some(path)
}

/// "< Prev  page 3 / 73  Next >" for a list of `total` rows; returns true on change.
pub fn pager(ui: &mut egui::Ui, page: &mut usize, total: usize) -> bool {
    let pages = total.div_ceil(PAGE).max(1);
    if *page >= pages {
        *page = pages - 1;
    }
    let before = *page;
    ui.horizontal(|ui| {
        if crate::ui::icons::icon_text_button(ui, crate::ui::icons::Icon::ArrowLeft, "Prev", false, None, *page > 0, false).clicked() {
            *page -= 1;
        }
        ui.label(theme::dim_label(format!("page {} / {}", *page + 1, pages)));
        if crate::ui::icons::icon_text_button(ui, crate::ui::icons::Icon::ArrowRight, "Next", true, None, *page + 1 < pages, false).clicked() {
            *page += 1;
        }
        let first = (*page * PAGE).min(total);
        ui.label(theme::faint_label(format!(
            "{}\u{2013}{} of {}",
            if total == 0 { 0 } else { first + 1 },
            (first + PAGE).min(total),
            human_count(total)
        )));
    });
    *page != before
}
