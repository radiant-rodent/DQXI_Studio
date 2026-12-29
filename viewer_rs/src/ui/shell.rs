//! Editor shell, modelled on Godot's: a menu bar, workspace tabs, a project
//! (FileSystem) dock, an output dock and a Quick Open palette. The panels stay in
//! their own modules; the shell only decides where they live and how to reach
//! any project resource from anywhere.

use crate::ui::panels::editor::play_spot::PlaySpot;
use std::collections::{BTreeMap, HashSet};

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

use crate::app::{Section, ViewerApp, Workspace, WORKSPACES};
use crate::theme;
use crate::ui::icons::{self, Icon};
use crate::ui::panels::asset_chrome;
use crate::utils::human_count;

/// Something in the project that can be opened in its editor.
#[derive(Clone)]
pub enum Target {
    Texture(String),
    Model(String),
    Layout(String),
    Script(String),
    Table(String),
    Audio(String),
    Area(String),
    Level(String),
    /// an action from the command palette (`>` prefix / Ctrl+Shift+P)
    Command(String),
}

impl Target {
    pub fn kind(&self) -> &'static str {
        match self {
            Target::Texture(_) => "texture",
            Target::Model(_) => "model",
            Target::Layout(_) => "layout",
            Target::Script(_) => "script",
            Target::Table(_) => "table",
            Target::Audio(_) => "audio",
            Target::Area(_) => "area",
            Target::Level(_) => "level",
            Target::Command(_) => "command",
        }
    }
}

impl ViewerApp {
    /// Opens a project resource in the editor that owns it.
    pub fn open_target(&mut self, target: &Target) {
        if !matches!(target, Target::Command(_)) {
            self.opened.push(target.clone());
        }
        match target {
            Target::Texture(n) => self.open_textures(n, None),
            Target::Model(n) => self.open_model(n),
            Target::Layout(n) => self.open_layout(n),
            Target::Script(n) => self.open_scripts(n),
            Target::Table(n) => self.open_tables(n),
            Target::Audio(n) => self.open_audio(n),
            Target::Area(n) => self.open_area(n),
            Target::Level(n) => {
                self.panels.editor.request(&self.dirs.root, n);
                self.go(Section::Editor);
            }
            Target::Command(id) => {
                self.run_command(id);
                return;
            }
        }
        self.status = match target {
            Target::Level(n) => format!("Opened {}", crate::ui::panels::level_kind::readable_level(n, false)),
            _ => format!("Opened {} {}", target.kind(), target.name()),
        };
    }
}

impl Target {
    pub fn name(&self) -> &str {
        match self {
            Target::Texture(n)
            | Target::Model(n)
            | Target::Layout(n)
            | Target::Script(n)
            | Target::Table(n)
            | Target::Audio(n)
            | Target::Area(n)
            | Target::Level(n)
            | Target::Command(n) => n,
        }
    }
}

/// Every action reachable from the command palette: (id, title, shortcut).
pub fn commands() -> Vec<(String, String, &'static str)> {
    let mut out: Vec<(String, String, &'static str)> = vec![
        ("save".into(), "Save this page".into(), "Ctrl+S"),
        ("saveall".into(), "Save everything".into(), "Ctrl+Shift+S"),
        ("undo".into(), "Undo".into(), "Ctrl+Z"),
        ("redo".into(), "Redo".into(), "Ctrl+Y"),
        ("revert".into(), "Revert every change in the open level".into(), ""),
        ("export".into(), "Export for 3DS or emulator now".into(), ""),
        ("changes".into(), "See my changes".into(), ""),
        ("projects".into(), "Projects: switch or start a new one".into(), ""),
        ("addmod".into(), "Add someone else's mod".into(), ""),
        ("sharemod".into(), "Share with other modders".into(), ""),
        ("play".into(), "Play in emulator".into(), ""),
        ("play_title".into(), "Play from the title screen".into(), ""),
        ("project".into(), "Toggle project dock".into(), "Ctrl+B"),
        ("output".into(), "Toggle output dock".into(), "Ctrl+J"),
        ("folder".into(), "Open project folder".into(), ""),
        ("tour".into(), "Start the tour".into(), ""),
        ("setup".into(), "Setup wizard (game dump, language, emulator)".into(), ""),
        ("tool:select".into(), "Tool: Select".into(), "Q"),
        ("tool:move".into(), "Tool: Move".into(), "W"),
        ("tool:rotate".into(), "Tool: Rotate".into(), "E"),
        ("tool:scale".into(), "Tool: Scale".into(), "R"),
    ];
    for ws in WORKSPACES {
        for section in ws.sections() {
            out.push((format!("go:{}", section.title()), format!("Go to {}  \u{203a}  {}", ws.title(), section.title()), ""));
        }
    }
    out
}

impl ViewerApp {
    /// Undo in whichever editor is in front.
    pub fn undo_active(&mut self) {
        match self.section {
            Section::Editor => self.panels.editor.undo_action(),
            Section::Items => crate::ui::panels::items::undo_active(self),
            Section::Monsters => crate::ui::panels::monsters::undo_active(self),
            Section::Quests => crate::ui::panels::quests::undo_active(self),
            Section::Titles => crate::ui::panels::titles::undo_active(self),
            Section::Shops => self.panels.shops.step(true),
            Section::Skills => self.panels.skills.step(true),
            Section::Recipes => self.panels.recipes.step(true),
            Section::Tables => crate::ui::panels::tables::undo_active(self),
            Section::Layouts => self.panels.layouts.undo_action(),
            Section::Dialogues => self.panels.dialogues.undo_action(),
            _ => {}
        }
    }

    pub fn redo_active(&mut self) {
        match self.section {
            Section::Editor => self.panels.editor.redo_action(),
            Section::Items => crate::ui::panels::items::redo_active(self),
            Section::Monsters => crate::ui::panels::monsters::redo_active(self),
            Section::Quests => crate::ui::panels::quests::redo_active(self),
            Section::Titles => crate::ui::panels::titles::redo_active(self),
            Section::Shops => self.panels.shops.step(false),
            Section::Skills => self.panels.skills.step(false),
            Section::Recipes => self.panels.recipes.step(false),
            Section::Tables => crate::ui::panels::tables::redo_active(self),
            Section::Layouts => self.panels.layouts.redo_action(),
            Section::Dialogues => self.panels.dialogues.redo_action(),
            _ => {}
        }
    }

    pub fn can_undo_active(&self) -> bool {
        match self.section {
            Section::Editor => self.panels.editor.can_undo(),
            Section::Items => self.panels.items.can_undo(),
            Section::Monsters => self.panels.monsters.can_undo(),
            Section::Quests => self.panels.quests.can_undo(),
            Section::Titles => self.panels.titles.can_undo(),
            Section::Shops => self.panels.shops.can_undo(),
            Section::Skills => self.panels.skills.can_undo(),
            Section::Recipes => self.panels.recipes.can_undo(),
            Section::Tables => crate::ui::panels::tables::can_undo_active(self),
            Section::Layouts => self.panels.layouts.can_undo(),
            Section::Dialogues => self.panels.dialogues.can_undo(),
            _ => false,
        }
    }

    pub fn can_redo_active(&self) -> bool {
        match self.section {
            Section::Editor => self.panels.editor.can_redo(),
            Section::Items => self.panels.items.can_redo(),
            Section::Monsters => self.panels.monsters.can_redo(),
            Section::Quests => self.panels.quests.can_redo(),
            Section::Titles => self.panels.titles.can_redo(),
            Section::Shops => self.panels.shops.can_redo(),
            Section::Skills => self.panels.skills.can_redo(),
            Section::Recipes => self.panels.recipes.can_redo(),
            Section::Tables => crate::ui::panels::tables::can_redo_active(self),
            Section::Layouts => self.panels.layouts.can_redo(),
            Section::Dialogues => self.panels.dialogues.can_redo(),
            _ => false,
        }
    }

    /// Ctrl+S: writes the edits of a page into the mod.
    pub fn save_page(&mut self, section: Section) {
        use crate::ui::panels as pages;
        let root = self.dirs.root.clone();
        let mut saved = false;
        // dialogue lines are also edited next to a level's characters and in the quest list
        if matches!(section, Section::Dialogues | Section::Editor | Section::Quests) && self.panels.dialogues.dirty_count() > 0 {
            let mut panel = std::mem::take(&mut self.panels.dialogues);
            panel.save_open_bank(self);
            self.panels.dialogues = panel;
            saved = true;
        }
        match section {
            Section::Editor if self.panels.editor.level_open() => {
                self.panels.editor.save_to_mod(&root);
                saved = true;
                if let Some(e) = self.panels.editor.save_error() {
                    self.status = e;
                    return;
                }
            }
            Section::Items if self.panels.items.has_unsaved() => {
                pages::items::save_active(self);
                saved = true;
            }
            Section::Monsters if self.panels.monsters.has_unsaved() => {
                pages::monsters::save_active(self);
                saved = true;
            }
            Section::Tables if self.panels.tables.has_unsaved() => {
                pages::tables::save_active(self);
                saved = true;
            }
            Section::Quests if self.panels.quests.has_unsaved() => {
                pages::quests::save_active(self);
                saved = true;
            }
            Section::Recipes if self.panels.recipes.has_unsaved() => {
                pages::recipes::save_active(self);
                saved = true;
            }
            Section::Titles if self.panels.titles.has_unsaved() => {
                pages::titles::save_active(self);
                saved = true;
            }
            Section::Shops if self.panels.shops.has_unsaved() => {
                pages::shops::save_active(self);
                saved = true;
            }
            Section::Skills if self.panels.skills.has_unsaved() => {
                pages::skills::save_active(self);
                saved = true;
            }
            Section::Layouts if self.panels.layouts.edited_panes() > 0 => {
                pages::layouts::save_active(self);
                saved = true;
            }
            Section::Scripts if self.panels.scripts.is_dirty() => {
                pages::scripts::save_active(self);
                saved = true;
            }
            _ => {}
        }
        self.status = if saved { "Saving to the mod\u{2026}".into() } else { "Nothing to save on this page".into() };
    }

    /// File > Save All: every level and page with edits, into the mod.
    pub fn save_all(&mut self) {
        if self.not_in_mod().is_empty() {
            self.status = "Nothing to save".into();
            return;
        }
        let root = self.dirs.root.clone();
        self.panels.editor.save_levels_to_mod(&root);
        self.panels.dialogues.save_all_banks(&root);
        for section in [Section::Items, Section::Monsters, Section::Tables, Section::Layouts, Section::Scripts, Section::Quests, Section::Recipes, Section::Titles, Section::Shops, Section::Skills] {
            self.save_page(section);
        }
        self.status = self.panels.editor.save_error().unwrap_or_else(|| "Saving everything to the mod\u{2026}".into());
    }

    /// A save of this page is running, so a new one has to wait.
    fn page_busy(&self, section: Section) -> bool {
        let p = &self.panels;
        if self.changes.writing() {
            return true;
        }
        match section {
            Section::Dialogues | Section::Editor => p.dialogues.saving(),
            Section::Items => p.items.saving(),
            Section::Monsters => p.monsters.saving(),
            Section::Tables => p.tables.saving(),
            Section::Quests => p.quests.saving() || p.dialogues.saving(),
            Section::Recipes => p.recipes.saving(),
            Section::Titles => p.titles.saving(),
            Section::Shops => p.shops.saving(),
            Section::Skills => p.skills.saving(),
            Section::Layouts => p.layouts.saving(),
            Section::Scripts => p.scripts.saving(),
            _ => false,
        }
    }

    /// Export the mod, and with `play` boot it. Edits the mod does not have yet are asked about first.
    /// Play starts where the open level is being edited.
    pub fn start_run(&mut self, play: bool) {
        if play && self.panels.playtest.starts_in_level() {
            self.play_here();
        } else {
            self.start_run_at(play, None);
        }
    }

    /// `at`: the spot the game starts at, or the title screen.
    pub fn start_run_at(&mut self, play: bool, mut at: Option<PlaySpot>) {
        if play && !self.panels.playtest.running() && !self.quit.open() {
            let Some(crate::ui::play_needs::Run::Play(back)) = self.play_waits(crate::ui::play_needs::Run::Play(at)) else { return };
            at = back;
        }
        // the level stays in front; the page with the log is only needed for the rest and when something goes wrong
        if at.is_none() {
            self.go(Section::Playtest);
        }
        self.panels.playtest.show_run();
        if self.panels.playtest.running() || self.quit.open() {
            return;
        }
        if let Some(at) = &at {
            self.status = format!("Starting the game in {}\u{2026}", at.label);
        }
        self.panels.playtest.start_at = at;
        let (busy, unsaved) = (self.saving(), !self.not_in_mod().is_empty());
        if self.quit.ask_before_run(play, busy, unsaved) {
            self.panels.playtest.start_export(&self.dirs.root.clone(), play);
        }
    }

    /// A save (or build) is still running on a worker thread.
    pub fn saving(&self) -> bool {
        let p = &self.panels;
        self.changes.writing()
            || p.editor.saving()
            || p.items.saving()
            || p.monsters.saving()
            || p.tables.saving()
            || p.dialogues.saving()
            || p.layouts.saving()
            || p.scripts.saving()
            || p.quests.saving()
            || p.recipes.saving()
            || p.titles.saving()
            || p.shops.saving()
            || p.skills.saving()
            || self.making_shopkeeper()
    }

    /// Picks up finished saves of every page; a page itself only does that while it is shown.
    pub fn poll_saves(&mut self, ctx: &egui::Context) {
        use crate::ui::panels as pages;
        pages::editor::poll_jobs(self, ctx);
        if let Some(status) = self.panels.editor.poll_map_job() {
            self.status = status;
        }
        self.panels.items.poll_save();
        self.panels.monsters.poll_save();
        self.panels.tables.poll_save();
        self.panels.dialogues.poll_save(ctx);
        pages::layouts::poll_save(self, ctx);
        pages::scripts::poll_job(self, ctx);
        self.panels.quests.poll_save();
        self.panels.recipes.poll_save();
        self.panels.titles.poll_save();
        if self.panels.shops.poll_save() {
            self.panels.items.reread(&self.dirs);
        }
        self.panels.skills.poll_save();
    }

    /// Edits whose save did not work, with the reason.
    pub fn save_errors(&self) -> Vec<String> {
        let levels = self.panels.editor.save_error().map(|e| format!("Levels: {e}"));
        levels.into_iter().chain(self.page_errors()).collect()
    }

    /// The same without the levels.
    fn page_errors(&self) -> Vec<String> {
        let p = &self.panels;
        let mut out = Vec::new();
        let mut add = |page: &str, unsaved: bool, error: Option<String>| {
            if unsaved && let Some(e) = error {
                out.push(format!("{page}: {e}"));
            }
        };
        let own = |e: Option<&str>| e.map(str::to_owned);
        add("Items", p.items.has_unsaved(), own(p.items.save_error()));
        add("Monsters", p.monsters.has_unsaved(), own(p.monsters.save_error()));
        add("Tables", p.tables.has_unsaved(), own(p.tables.save_error()));
        add("Dialogues", p.dialogues.unsaved_lines() > 0, own(p.dialogues.save_error()));
        // a layout that is in the mod has no edited panes left
        add("Layout", p.layouts.edited_panes() > 0, Some(p.layouts.save_error()));
        add("Script", p.scripts.is_dirty(), p.scripts.save_error());
        add("Quests", p.quests.has_unsaved(), own(p.quests.save_error()));
        add("Recipes", p.recipes.has_unsaved(), own(p.recipes.save_error()));
        add("Titles", p.titles.has_unsaved(), own(p.titles.save_error()));
        add("Shops", p.shops.has_unsaved(), own(p.shops.save_error()));
        add("Skills", p.skills.has_unsaved(), own(p.skills.save_error()));
        out
    }

    pub fn run_command(&mut self, id: &str) {
        let root = self.dirs.root.clone();
        match id {
            "save" => self.save_page(self.section),
            "saveall" => self.save_all(),
            "undo" => self.undo_active(),
            "redo" => self.redo_active(),
            "revert" => self.panels.editor.revert_all(),
            "export" => self.start_run(false),
            "changes" => self.show_changes(),
            "projects" => self.show_projects(),
            "addmod" => self.add_mod(),
            "sharemod" => self.share_mod(),
            "play" => self.start_run(true),
            "play_title" => self.start_run_at(true, None),
            "project" => {
                let section = self.section;
                self.shell.toggle_project(section);
            }
            "output" => self.shell.show_output = !self.shell.show_output,
            "folder" => {
                let _ = std::process::Command::new("explorer").arg(&root).spawn();
            }
            "tour" => self.tour.start(),
            "setup" if dqxi_formats::projects::is_linked(&self.dirs.root) => self.status = "The setup belongs to the main project: open it with File > Projects".into(),
            "setup" => self.setup.start(),
            _ => {
                if let Some(tool) = id.strip_prefix("tool:") {
                    self.panels.editor.set_tool_by_name(tool);
                } else if let Some(title) = id.strip_prefix("go:")
                    && let Some(section) = crate::app::SECTIONS.iter().find(|s| s.title() == title) {
                        self.go(*section);
                    }
            }
        }
    }

    /// Everything Play and Export would leave out: unsaved edits, and levels that are only saved as a draft.
    pub fn not_in_mod(&self) -> Vec<String> {
        let mut out = self.unsaved();
        out.extend(self.panels.editor.only_drafts());
        out
    }

    /// Everything with edits that are not on disk yet.
    pub fn unsaved(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (id, _) in self.panels.editor.unsaved_levels() {
            let parts = self.panels.editor.unsaved_parts(&id);
            let what = if parts.is_empty() { "changes not saved".into() } else { format!("{} changed, not saved", parts.join(", ")) };
            out.push(format!("{}: {what}", crate::ui::panels::level_kind::readable_level(&id, false)));
        }
        if let Some((id, what)) = self.panels.editor.unsaved_details() {
            out.push(format!("{}: {} not saved", crate::ui::panels::level_kind::readable_level(&id, false), what.join(", ")));
        }
        let panes = self.panels.layouts.edited_panes();
        if panes > 0 {
            out.push(format!("Layout {}: {panes} pane(s) edited, not written to the mod", self.panels.layouts.name_of_selected_layout(self.data.as_deref())));
        }
        let lines = self.panels.dialogues.unsaved_lines();
        if lines > 0 {
            out.push(format!("Dialogues: {lines} edited line(s), not written to the mod"));
        }
        if self.panels.scripts.is_dirty() {
            out.push("Script: edits not compiled to the mod".to_string());
        }
        // no counts: the pages count what differs from the original game, saved or not
        for (page, unsaved) in [("Items", self.panels.items.has_unsaved()), ("Monsters", self.panels.monsters.has_unsaved()), ("Tables", self.panels.tables.has_unsaved())] {
            if unsaved {
                out.push(format!("{page}: edits not written to the mod"));
            }
        }
        if self.panels.quests.has_unsaved() {
            out.push("Quests: edits not written to the mod".into());
        }
        if self.panels.recipes.has_unsaved() {
            out.push(format!("Recipes: {} modified recipe(s) / book(s), not written to the mod", self.panels.recipes.modified_count()));
        }
        if self.panels.titles.has_unsaved() {
            out.push("Titles: edits not written to the mod".into());
        }
        if self.panels.shops.has_unsaved() {
            out.push("Shops: edits not written to the mod".into());
        }
        if self.panels.skills.has_unsaved() {
            out.push("Skills: edits not written to the mod".into());
        }
        out
    }
}

/// Default Project dock visibility per workspace (`Home`, `World`, `Assets`, `Data`, `Scripting`, `Play`).
/// Hidden in `Assets`, `Data`, and `Scripting` because those workspaces already include their own browsers.
/// Project tree per workspace (Home, World, Assets, Data, Scripting, Play): only World, where levels are edited.
const DEFAULT_PROJECT_DOCK: [bool; 6] = [false, true, false, false, false, false];
/// Bumped when a default above changes for layouts saved before it.
const LAYOUT_REV: u64 = 2;

fn ws_index(ws: Workspace) -> usize {
    match ws {
        Workspace::Home => 0,
        Workspace::World => 1,
        Workspace::Assets => 2,
        Workspace::Data => 3,
        Workspace::Scripting => 4,
        Workspace::Play => 5,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum ProjectScope {
    #[default]
    All,
    Levels,
    Models,
    Textures,
    Layouts,
    Audio,
    Data,
}

fn scope_color(id: &str) -> Color32 {
    match id {
        "levels" | "maps" => Color32::from_rgb(94, 201, 138),
        "models" => Color32::from_rgb(108, 178, 245),
        "textures" => Color32::from_rgb(232, 184, 75),
        "layouts" => Color32::from_rgb(196, 134, 240),
        "audio" => Color32::from_rgb(238, 152, 92),
        "tables" | "scripts" => theme::INFO,
        _ => theme::ACCENT,
    }
}

struct Row {
    depth: usize,
    label: String,
    code: Option<String>,
    section_color: Color32,
    full_tooltip: String,
    /// `Some(id)` for a folder
    folder: Option<String>,
    count: Option<usize>,
    target: Option<Target>,
    key: String,
    /// level category pill (map type) drawn at the right edge
    tag: Option<crate::ui::panels::level_kind::LevelKind>,
    /// faint text after the label (who is in a room, where it is entered from)
    detail: Option<String>,
}

struct Hit {
    kind: &'static str,
    /// what a person reads ("Heliodor Castle · Interior 1")
    label: String,
    /// the id it is found by, shown faint ("b001_101a")
    detail: String,
    /// None: search everywhere for the query (the Search page: every catalogue, dialogue and engine code)
    target: Option<Target>,
}

/// Scopes of the one search box: "" = everything, else one kind of thing.
const SCOPES: [(&str, &str); 9] = [
    ("", "All"),
    ("level", "Levels"),
    ("model", "Models"),
    ("texture", "Textures"),
    ("audio", "Sounds"),
    ("table", "Tables"),
    ("script", "Scripts"),
    ("layout", "Layouts"),
    ("area", "Areas"),
];

#[derive(Clone, Copy)]
enum Save {
    Page(Section),
    All,
}

#[derive(Default)]
pub struct Shell {
    /// Ctrl+S / Ctrl+Shift+S was pressed (see `save_when_due`)
    save_due: Option<Save>,
    /// the field to put the cursor back into after a save
    typed_in: Option<egui::Id>,
    /// a save the user asked for is running; its result goes to the status line
    save_running: bool,
    /// that save writes a level
    level_save: bool,
    pub show_project: bool,
    project_per_ws: [bool; 6],
    project_scope: ProjectScope,
    /// scope to restore when leaving the Level Editor (which forces Levels)
    scope_before_editor: Option<ProjectScope>,
    pub show_output: bool,
    started: bool,
    output: Vec<(f64, String)>,
    last_status: String,
    expanded: HashSet<String>,
    filter: String,
    rows: Vec<Row>,
    signature: (usize, usize, String, usize, u8),
    cursor: usize,
    current: Option<String>,
    /// the editor level the tree last expanded to and highlighted (follows the open level)
    revealed_level: Option<String>,
    scroll_to_cursor: bool,
    pub palette_open: bool,
    palette_query: String,
    palette_hits: Vec<Hit>,
    palette_selected: usize,
    palette_fresh: bool,
    /// one of `SCOPES` ("" = everything)
    palette_scope: &'static str,
    /// sizes of the indexes when the results were last computed
    palette_sig: usize,
    /// where the top bar's search field was drawn (the pop-up opens under it)
    palette_anchor: Option<egui::Rect>,
    window_title: String,
    docs: Vec<Target>,
    current_doc: Option<usize>,
    saved_layout: String,
    prefs_loaded: bool,
    prefs_open: bool,
    keys_open: bool,
    ui_scale: f32,
    saved_prefs: String,
}

impl Shell {
    pub fn project_visible(&self, section: Section) -> bool {
        self.project_per_ws[ws_index(section.workspace())]
    }

    pub fn toggle_project(&mut self, section: Section) {
        let i = ws_index(section.workspace());
        self.project_per_ws[i] = !self.project_per_ws[i];
        self.show_project = self.project_per_ws[i];
    }

    pub fn reset_project_docks(&mut self) {
        self.project_per_ws = DEFAULT_PROJECT_DOCK;
        self.show_project = true;
    }

    fn force_rebuild(&mut self) {
        self.signature.3 = usize::MAX;
    }

    pub fn init(&mut self, root: &std::path::Path) {
        if !self.started {
            self.started = true;
            self.project_per_ws = DEFAULT_PROJECT_DOCK;
            self.show_project = true;
            self.show_output = false;
            self.expanded.insert("levels".into());
            // restore the layout of the last session (editor_layout.json)
            if let Ok(text) = std::fs::read_to_string(root.join("editor_layout.json"))
                && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(ws_obj) = v.get("project_workspaces").and_then(|x| x.as_object()) {
                        for ws in WORKSPACES {
                            if let Some(vis) = ws_obj.get(ws.title()).and_then(|x| x.as_bool()) {
                                self.project_per_ws[ws_index(ws)] = vis;
                            }
                        }
                    } else if let Some(legacy) = v["show_project"].as_bool() {
                        // Migrate legacy single toggle only to World; keep the rest hidden by default.
                        self.project_per_ws[1] = legacy;
                    }
                    // rev 2: Home no longer shows the Project tree by default
                    if v["layout_rev"].as_u64().unwrap_or(1) < 2 {
                        self.project_per_ws[0] = false;
                    }
                    self.show_project = self.project_per_ws[0];
                    self.show_output = v["show_output"].as_bool().unwrap_or(false);
                    if let Some(list) = v["hidden_docks"].as_array() {
                        crate::ui::dock::load_hidden(list.iter().filter_map(|x| x.as_str().map(String::from)));
                    }
                    self.ui_scale = v["ui_scale"].as_f64().map(|x| (x as f32).clamp(0.75, 2.0)).unwrap_or(1.0);
                    if let Some(list) = v["expanded"].as_array() {
                        self.expanded = list.iter().filter_map(|x| x.as_str().map(String::from)).collect();
                    }
                }
            self.saved_layout = self.layout_json();
        }
    }

    fn layout_json(&self) -> String {
        let mut expanded: Vec<&String> = self.expanded.iter().collect();
        expanded.sort();
        let mut ws_map: BTreeMap<&str, bool> = BTreeMap::new();
        for ws in WORKSPACES {
            ws_map.insert(ws.title(), self.project_per_ws[ws_index(ws)]);
        }
        serde_json::json!({
            "layout_rev": LAYOUT_REV,
            "show_project": self.show_project,
            "project_workspaces": ws_map,
            "show_output": self.show_output,
            "hidden_docks": crate::ui::dock::hidden_list(),
            "ui_scale": self.ui_scale,
            "expanded": expanded,
        })
        .to_string()
    }

    /// Writes the layout when it changed.
    pub fn persist_layout(&mut self, root: &std::path::Path) {
        let now = self.layout_json();
        if now != self.saved_layout {
            let _ = std::fs::write(root.join("editor_layout.json"), &now);
            self.saved_layout = now;
        }
    }

    /// Mirrors every status-bar message into the Output dock.
    pub fn record_status(&mut self, now: f64, status: &str) {
        if status != self.last_status {
            self.last_status = status.to_string();
            if !status.is_empty() {
                self.output.push((now, status.to_string()));
                if self.output.len() > 2000 {
                    self.output.drain(0..500);
                }
            }
        }
    }

    fn toggle(&mut self, id: &str) {
        if !self.expanded.remove(id) {
            self.expanded.insert(id.to_string());
        }
        self.force_rebuild();
    }
}

// ---------------------------------------------------------------------------
// project tree
// ---------------------------------------------------------------------------

struct Leaf {
    group: String,
    code: Option<String>,
    label: String,
    target: Target,
    tooltip: String,
    tag: Option<crate::ui::panels::level_kind::LevelKind>,
}

fn leaf(group: String, label: String, target: Target) -> Leaf {
    let tooltip = label.clone();
    Leaf {
        group,
        code: None,
        label,
        target,
        tooltip,
        tag: None,
    }
}

fn push_section(
    shell: &Shell,
    rows: &mut Vec<Row>,
    id: &str,
    title: &str,
    total: usize,
    flat: bool,
    omit_root: bool,
    filter: &str,
    leaves: impl FnOnce() -> Vec<Leaf>,
) {
    let col = scope_color(id);
    let filtering = !filter.is_empty();
    let open = omit_root || filtering || shell.expanded.contains(id);
    if !open {
        rows.push(Row {
            depth: 0,
            label: title.into(),
            code: None,
            section_color: col,
            full_tooltip: format!("{title} ({})", human_count(total)),
            folder: Some(id.into()),
            count: Some(total),
            target: None,
            key: id.into(),
            tag: None,
            detail: None,
        });
        return;
    }

    let mut groups: BTreeMap<String, Vec<Leaf>> = BTreeMap::new();
    let mut shown = 0usize;
    for l in leaves() {
        let hit = !filtering
            || l.label.to_lowercase().contains(filter)
            || l.target.name().to_lowercase().contains(filter)
            || l.code.as_deref().is_some_and(|c| c.to_lowercase().contains(filter))
            || l.group.to_lowercase().contains(filter)
            || l.tag.is_some_and(|k| k.name.to_lowercase().contains(filter));
        if !hit {
            continue;
        }
        shown += 1;
        groups
            .entry(if flat { String::new() } else { l.group.clone() })
            .or_default()
            .push(l);
    }
    if filtering && shown == 0 {
        return;
    }

    if !omit_root {
        rows.push(Row {
            depth: 0,
            label: title.into(),
            code: None,
            section_color: col,
            full_tooltip: format!("{title} ({})", human_count(if filtering { shown } else { total })),
            folder: Some(id.into()),
            count: Some(if filtering { shown } else { total }),
            target: None,
            key: id.into(),
            tag: None,
            detail: None,
        });
    }

    let base_depth = if omit_root { 0 } else { 1 };
    for (group, items) in groups {
        if flat {
            for l in items {
                let key = format!("{id}/{}", l.label);
                rows.push(Row {
                    depth: base_depth,
                    label: l.label,
                    code: l.code,
                    section_color: col,
                    full_tooltip: l.tooltip,
                    folder: None,
                    count: None,
                    target: Some(l.target),
                    key,
                    tag: l.tag,
                    detail: None,
                });
            }
            continue;
        }
        let gid = format!("{id}/{group}");
        let gopen = filtering || shell.expanded.contains(&gid);
        rows.push(Row {
            depth: base_depth,
            label: group.clone(),
            code: None,
            section_color: col,
            full_tooltip: format!("{group} ({})", human_count(items.len())),
            folder: Some(gid.clone()),
            count: Some(items.len()),
            target: None,
            key: gid.clone(),
            tag: None,
            detail: None,
        });
        if gopen {
            for l in items {
                let key = format!("{gid}/{}", l.label);
                rows.push(Row {
                    depth: base_depth + 1,
                    label: l.label,
                    code: l.code,
                    section_color: col,
                    full_tooltip: l.tooltip,
                    folder: None,
                    count: None,
                    target: Some(l.target),
                    key,
                    tag: l.tag,
                    detail: None,
                });
            }
        }
    }
}

/// Category folder of a level, from its code's first letter (sort key, id, title).
fn level_category(code: &str, empty: bool) -> (u8, &'static str, &'static str) {
    if empty {
        return (9, "empty", "Empty (nothing to edit)");
    }
    match code.as_bytes().first() {
        Some(b'b') => (0, "towns", "Towns & castles"),
        Some(b'f') | Some(b'g') => (1, "fields", "Field areas"),
        Some(b'd') => (2, "dungeons", "Dungeons"),
        Some(b'm') => (3, "landmarks", "Landmarks"),
        Some(b'p') => (4, "altars", "Altars & temples"),
        _ => (5, "other", "Unnamed areas"),
    }
}

fn push_levels(shell: &Shell, rows: &mut Vec<Row>, levels: &[String], omit_root: bool, filter: &str) {
    use crate::ui::panels::{editor::level_label, level_kind};
    let col = scope_color("levels");
    let filtering = !filter.is_empty();
    let open = |k: &str| filtering || shell.expanded.contains(k);
    if !omit_root {
        rows.push(Row {
            depth: 0,
            label: "Levels".into(),
            code: None,
            section_color: col,
            full_tooltip: format!("Levels ({})", human_count(levels.len())),
            folder: Some("levels".into()),
            count: Some(levels.len()),
            target: None,
            key: "levels".into(),
            tag: None,
            detail: None,
        });
        if !open("levels") {
            return;
        }
    }
    struct Room {
        code: String,
        label: String,
        detail: Option<String>,
        tooltip: String,
        tag: Option<level_kind::LevelKind>,
    }
    // (category, place code) -> place name, rooms
    let mut cats: BTreeMap<(u8, &'static str, &'static str), BTreeMap<String, (String, Vec<Room>)>> = BTreeMap::new();
    for m in levels {
        let lab = level_label(m);
        let empty = lab.is_some_and(|l| l.empty);
        let kind = level_kind::level_kind(m);
        let place_code: String = m.chars().take(4).collect();
        let mut place = lab
            .and_then(|l| l.group.split_once(" \u{b7} ").map(|x| x.1.to_string()))
            .unwrap_or_else(|| place_code.clone());
        if let Some(rest) = place.strip_prefix("unnamed area") {
            place = format!("Unnamed area{rest}");
        }
        let label = level_kind::room_name(m, kind);
        let detail = lab
            .map(|l| {
                l.details
                    .iter()
                    .filter(|d| !d.starts_with("variant "))
                    .map(|d| d.strip_prefix("door from ").map(|x| format!("from {x}")).unwrap_or_else(|| d.clone()))
                    .collect::<Vec<_>>()
                    .join(" \u{b7} ")
            })
            .filter(|d| !d.is_empty());
        let cat = level_category(m, empty);
        let mut tooltip = format!("{place} \u{b7} {label}\nfile: {m}");
        if let Some(k) = kind {
            tooltip.push_str(&format!("\n{}", level_kind::describe(&k)));
        }
        if let Some(l) = lab {
            if !l.summary.is_empty() {
                tooltip.push_str(&format!("\n{}", l.summary));
            }
            if let Some(d) = &detail {
                tooltip.push_str(&format!("\n{d}"));
            }
        }
        if filtering {
            let hay = format!(
                "{m} {place} {label} {} {} {}",
                detail.as_deref().unwrap_or(""),
                cat.2,
                kind.map(|k| k.name).unwrap_or("")
            )
            .to_lowercase();
            if !hay.contains(filter) {
                continue;
            }
        }
        let entry = cats.entry(cat).or_default().entry(place_code).or_insert_with(|| (place.clone(), Vec::new()));
        entry.1.push(Room { code: m.clone(), label, detail, tooltip, tag: if empty { None } else { kind } });
    }
    let base = if omit_root { 0 } else { 1 };
    for ((_, cat_id, cat_title), places) in cats {
        let ck = format!("levels/{cat_id}");
        let n: usize = places.values().map(|p| p.1.len()).sum();
        rows.push(Row {
            depth: base,
            label: cat_title.into(),
            code: None,
            section_color: col,
            full_tooltip: format!("{cat_title} ({} levels in {} places)", human_count(n), places.len()),
            folder: Some(ck.clone()),
            count: Some(n),
            target: None,
            key: ck.clone(),
            tag: None,
            detail: None,
        });
        if !open(&ck) {
            continue;
        }
        for (pcode, (place, rooms)) in places {
            let pk = format!("{ck}/{pcode}");
            rows.push(Row {
                depth: base + 1,
                label: place.clone(),
                code: None,
                section_color: col,
                full_tooltip: format!("{place} ({} levels, files {pcode}_*)", rooms.len()),
                folder: Some(pk.clone()),
                count: Some(rooms.len()),
                target: None,
                key: pk.clone(),
                tag: None,
                detail: None,
            });
            if !open(&pk) {
                continue;
            }
            for r in rooms {
                rows.push(Row {
                    depth: base + 2,
                    label: r.label,
                    code: None,
                    section_color: col,
                    full_tooltip: r.tooltip,
                    folder: None,
                    count: None,
                    target: Some(Target::Level(r.code.clone())),
                    key: format!("{pk}/{}", r.code),
                    tag: r.tag,
                    detail: r.detail,
                });
            }
        }
    }
}

fn signature(app: &ViewerApp, shell: &Shell) -> (usize, usize, String, usize, u8) {
    let (a, b) = match app.data.as_deref() {
        Some(d) => (
            d.textures.items.len() + d.models.items.len() + d.layouts.items.len() + d.scripts.items.len(),
            d.tables.items.len() + d.audio.streams.len() + d.areas.areas.len(),
        ),
        None => (0, 0),
    };
    (
        a,
        b + app.panels.editor.map_count(),
        shell.filter.to_lowercase(),
        shell.expanded.len(),
        shell.project_scope as u8,
    )
}

fn rebuild(app: &ViewerApp, shell: &mut Shell) {
    let filter = shell.filter.to_lowercase();
    let mut rows = Vec::new();
    let Some(d) = app.data.as_deref() else {
        shell.rows = rows;
        return;
    };
    let scope = shell.project_scope;
    let show = |s: ProjectScope| scope == ProjectScope::All || scope == s;

    if show(ProjectScope::Levels) {
        let levels = app.panels.editor.maps();
        let omit_root = scope == ProjectScope::Levels && filter.is_empty();
        push_levels(shell, &mut rows, levels, omit_root, &filter);
    }
    if show(ProjectScope::Data) {
        push_section(shell, &mut rows, "maps", "Areas", d.areas.areas.len(), true, false, &filter, || {
            d.areas.areas.iter().map(|a| leaf(String::new(), a.clone(), Target::Area(a.clone()))).collect()
        });
    }
    if show(ProjectScope::Models) {
        let omit_root = scope == ProjectScope::Models && filter.is_empty();
        push_section(shell, &mut rows, "models", "Models", d.models.items.len(), false, omit_root, &filter, || {
            d.models
                .items
                .iter()
                .map(|m| {
                    let title = m.display_name.clone().unwrap_or_else(|| m.name.clone());
                    Leaf {
                        group: m.category.clone(),
                        code: m.display_name.as_ref().map(|_| m.name.clone()),
                        label: title.clone(),
                        target: Target::Model(m.name.clone()),
                        tooltip: format!("{title} ({})", m.name),
                        tag: None,
                    }
                })
                .collect()
        });
    }
    if show(ProjectScope::Textures) {
        let omit_root = scope == ProjectScope::Textures && filter.is_empty();
        push_section(shell, &mut rows, "textures", "Textures", d.textures.items.len(), false, omit_root, &filter, || {
            d.textures.items.iter().map(|t| leaf(t.pack.clone(), t.name.clone(), Target::Texture(t.name.clone()))).collect()
        });
    }
    if show(ProjectScope::Audio) {
        let omit_root = scope == ProjectScope::Audio && filter.is_empty();
        push_section(shell, &mut rows, "audio", "Audio", d.audio.streams.len(), false, omit_root, &filter, || {
            d.audio.streams.iter().map(|s| leaf(s.kind.clone(), s.name.clone(), Target::Audio(s.name.clone()))).collect()
        });
    }
    if show(ProjectScope::Layouts) {
        let omit_root = scope == ProjectScope::Layouts && filter.is_empty();
        push_section(shell, &mut rows, "layouts", "UI layouts", d.layouts.items.len(), false, omit_root, &filter, || {
            d.layouts
                .items
                .iter()
                .map(|l| Leaf {
                    group: l.category.clone(),
                    code: None,
                    label: l.display_name.clone(),
                    target: Target::Layout(l.rel.clone()),
                    tooltip: format!("{} ({})", l.display_name, l.stem),
                    tag: None,
                })
                .collect()
        });
    }
    if show(ProjectScope::Data) {
        push_section(shell, &mut rows, "tables", "Data tables", d.tables.items.len(), false, false, &filter, || {
            d.tables.items.iter().map(|t| leaf(t.category.clone(), t.name.clone(), Target::Table(t.name.clone()))).collect()
        });
        push_section(shell, &mut rows, "scripts", "Scripts", d.scripts.items.len(), true, false, &filter, || {
            d.scripts.items.iter().map(|s| leaf(String::new(), s.area.clone(), Target::Script(s.area.clone()))).collect()
        });
    }
    shell.rows = rows;
}

fn project_dock(app: &mut ViewerApp, shell: &mut Shell, ui: &mut egui::Ui, unsaved_levels: &HashSet<String>) {
    // the tree follows the level open in the editor: expand to it, highlight it, scroll to it
    let open_map = if app.section == Section::Editor { app.panels.editor.open_map().map(String::from) } else { None };
    if let Some(m) = open_map
        && shell.revealed_level.as_deref() != Some(m.as_str())
    {
        shell.revealed_level = Some(m.clone());
        let empty = crate::ui::panels::editor::level_label(&m).is_some_and(|l| l.empty);
        let (_, cat_id, _) = level_category(&m, empty);
        let place: String = m.chars().take(4).collect();
        let ck = format!("levels/{cat_id}");
        let pk = format!("{ck}/{place}");
        shell.expanded.insert("levels".into());
        shell.expanded.insert(ck);
        shell.expanded.insert(pk.clone());
        let key = format!("{pk}/{m}");
        shell.current = Some(key.clone());
        shell.force_rebuild();
        rebuild(app, shell);
        if let Some(pos) = shell.rows.iter().position(|r| r.key == key) {
            shell.cursor = pos;
            shell.scroll_to_cursor = true;
        }
    }
    ui.add_space(4.0);
    // Compact header with utility buttons: Locate Active, Collapse All, Expand, Close
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Project").size(13.5).strong().color(theme::TEXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if crate::ui::dock::collapse_button(ui, crate::ui::dock::Side::Left, "Project  (Ctrl+B)") {
                shell.toggle_project(app.section);
            }
            if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Plus, true, "Expand visible folders").clicked() {
                if shell.project_scope == ProjectScope::All {
                    for s in ["levels", "maps", "models", "textures", "audio", "layouts", "tables", "scripts"] {
                        shell.expanded.insert(s.into());
                    }
                } else {
                    let folders: Vec<String> = shell
                        .rows
                        .iter()
                        .filter(|r| r.depth == 0)
                        .filter_map(|r| r.folder.clone())
                        .collect();
                    for f in folders {
                        shell.expanded.insert(f);
                    }
                }
                shell.force_rebuild();
            }
            if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Minus, true, "Collapse all folders").clicked() {
                shell.expanded.clear();
                shell.force_rebuild();
            }
            if icons::icon_button_sized(
                ui,
                Icon::Focus,
                Vec2::new(22.0, 20.0),
                false,
                shell.current.is_some(),
                None,
                "Locate active item in tree",
            )
            .clicked()
                && let Some(cur_key) = shell.current.clone() {
                    // open every folder on the way (levels nest category / place / room)
                    for (i, c) in cur_key.char_indices() {
                        if c == '/' {
                            shell.expanded.insert(cur_key[..i].to_string());
                        }
                    }
                    shell.project_scope = ProjectScope::All;
                    shell.force_rebuild();
                    rebuild(app, shell);
                    if let Some(pos) = shell.rows.iter().position(|r| r.key == cur_key) {
                        shell.cursor = pos;
                        shell.scroll_to_cursor = true;
                    }
                }
        });
    });
    ui.add_space(3.0);

    // Search bar with clear button
    if asset_chrome::search_bar(ui, &mut shell.filter, "Filter files…") {
        shell.force_rebuild();
    }
    if std::mem::take(&mut shell.palette_fresh) {
        // palette closed: nothing to do, kept so the field exists for later focus requests
    }
    ui.add_space(4.0);

    // The Level Editor's dock lists levels only (no chips); other sections get the scope chips back.
    let levels_only = app.section == Section::Editor;
    if levels_only {
        if shell.project_scope != ProjectScope::Levels {
            shell.scope_before_editor = Some(shell.project_scope);
            shell.project_scope = ProjectScope::Levels;
            shell.force_rebuild();
        }
    } else if let Some(prev) = shell.scope_before_editor.take() {
        shell.project_scope = prev;
        shell.force_rebuild();
    }

    // Scope filter chips
    if !levels_only {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(3.0, 3.0);
        for (sc, label, col) in [
            (ProjectScope::All, "All", theme::ACCENT),
            (ProjectScope::Levels, "Levels", scope_color("levels")),
            (ProjectScope::Models, "Models", scope_color("models")),
            (ProjectScope::Textures, "Textures", scope_color("textures")),
            (ProjectScope::Layouts, "Layouts", scope_color("layouts")),
            (ProjectScope::Audio, "Audio", scope_color("audio")),
            (ProjectScope::Data, "Data", theme::INFO),
        ] {
            if asset_chrome::category_chip(ui, label, col, shell.project_scope == sc).clicked() {
                shell.project_scope = sc;
                shell.cursor = 0;
                shell.scroll_to_cursor = true;
                shell.force_rebuild();
            }
        }
    });
    }

    let sig = signature(app, shell);
    if sig != shell.signature {
        shell.signature = sig;
        rebuild(app, shell);
        shell.cursor = shell.cursor.min(shell.rows.len().saturating_sub(1));
    }
    ui.add_space(3.0);
    ui.separator();

    // Keyboard navigation when hovering the dock
    let hovered = ui.rect_contains_pointer(ui.max_rect()) && !ui.ctx().egui_wants_keyboard_input();
    let mut activate: Option<usize> = None;
    if hovered && !shell.rows.is_empty() {
        let (up, down, page_up, page_down, home, end, left, right, enter) = ui.ctx().input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::PageUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::PageDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Home),
                i.consume_key(egui::Modifiers::NONE, egui::Key::End),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            )
        });
        let last = shell.rows.len() - 1;
        if up {
            shell.cursor = shell.cursor.saturating_sub(1);
            shell.scroll_to_cursor = true;
        }
        if down {
            shell.cursor = (shell.cursor + 1).min(last);
            shell.scroll_to_cursor = true;
        }
        if page_up {
            shell.cursor = shell.cursor.saturating_sub(15);
            shell.scroll_to_cursor = true;
        }
        if page_down {
            shell.cursor = (shell.cursor + 15).min(last);
            shell.scroll_to_cursor = true;
        }
        if home {
            shell.cursor = 0;
            shell.scroll_to_cursor = true;
        }
        if end {
            shell.cursor = last;
            shell.scroll_to_cursor = true;
        }
        let row = &shell.rows[shell.cursor.min(last)];
        let folder = row.folder.clone();
        let open = folder.as_ref().is_some_and(|f| shell.expanded.contains(f));
        if right && folder.is_some() && !open {
            activate = Some(shell.cursor);
        }
        if left {
            if let Some(f) = folder.filter(|_| open) {
                shell.toggle(&f);
            } else {
                let depth = row.depth;
                if depth > 0
                    && let Some(p) = (0..shell.cursor).rev().find(|i| shell.rows[*i].depth < depth) {
                        shell.cursor = p;
                        shell.scroll_to_cursor = true;
                    }
            }
        }
        if enter {
            activate = Some(shell.cursor);
        }
    }

    let total = shell.rows.len();
    let cursor = shell.cursor;
    let mut clicked: Option<usize> = None;
    let scroll_row = std::mem::take(&mut shell.scroll_to_cursor).then_some(cursor);
    crate::ui::show_rows_scrolled(ui, "project_tree", 22.0, 1.0, total, scroll_row, |ui, range| {
        for i in range {
            let row = &shell.rows[i];
            let selected = shell.current.as_deref() == Some(row.key.as_str());
            let is_top_group = row.depth == 0 && row.folder.is_some();
            let is_unsaved = matches!(&row.target, Some(Target::Level(id)) if unsaved_levels.contains(id));

            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), egui::Sense::click_and_drag());
            if let Some(Target::Model(name)) = &row.target {
                if response.drag_started() {
                    response.dnd_set_drag_payload(name.clone());
                }
                if response.dragged()
                    && let Some(p) = ui.ctx().pointer_latest_pos() {
                        let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("dnd_ghost"));
                        ui.ctx().layer_painter(layer).text(
                            p + Vec2::new(12.0, 12.0),
                            egui::Align2::LEFT_TOP,
                            name,
                            egui::FontId::proportional(12.0),
                            theme::ACCENT,
                        );
                    }
            }

            if ui.is_rect_visible(rect) {
                let painter = ui.painter();
                let bg = if selected {
                    theme::BG_SELECT
                } else if response.hovered() || i == cursor {
                    theme::BG_HOVER
                } else if is_top_group {
                    theme::BG_RAISED
                } else {
                    Color32::TRANSPARENT
                };
                if bg != Color32::TRANSPARENT {
                    painter.rect_filled(rect, 3.5, bg);
                }
                if selected {
                    let bar = Rect::from_min_max(rect.left_top(), Pos2::new(rect.left() + 3.0, rect.bottom()));
                    painter.rect_filled(bar, 1.5, row.section_color);
                } else if is_top_group {
                    let bar = Rect::from_min_max(
                        Pos2::new(rect.left(), rect.top() + 3.0),
                        Pos2::new(rect.left() + 2.5, rect.bottom() - 3.0),
                    );
                    painter.rect_filled(bar, 1.0, row.section_color);
                }

                let mid = rect.center().y;
                let mut right_reserve = 6.0;
                if let Some(n) = row.count {
                    let txt = human_count(n);
                    let cg = painter.layout_no_wrap(txt, egui::FontId::proportional(10.5), theme::TEXT_FAINT);
                    let cw = cg.size().x;
                    painter.galley(
                        Pos2::new(rect.right() - cw - 6.0, mid - cg.size().y * 0.5),
                        cg,
                        theme::TEXT_FAINT,
                    );
                    right_reserve = cw + 12.0;
                }
                if is_unsaved {
                    painter.circle_filled(Pos2::new(rect.right() - right_reserve - 4.0, mid), 3.0, theme::ACCENT);
                    right_reserve += 10.0;
                }
                if let Some(k) = row.tag {
                    // category pill; the dot is red where monsters can appear, green in safe zones
                    let tg = painter.layout_no_wrap(k.name.to_string(), egui::FontId::proportional(9.5), k.color);
                    let w = tg.size().x + 15.0;
                    let pill = Rect::from_min_max(
                        Pos2::new(rect.right() - right_reserve - w, mid - 7.5),
                        Pos2::new(rect.right() - right_reserve, mid + 7.5),
                    );
                    painter.rect_filled(pill, 7.5, k.color.gamma_multiply(0.16));
                    let dot = if k.monsters { Color32::from_rgb(235, 90, 80) } else { Color32::from_rgb(110, 200, 120) };
                    painter.circle_filled(Pos2::new(pill.left() + 6.5, mid), 2.6, dot);
                    painter.galley(Pos2::new(pill.left() + 11.0, mid - tg.size().y * 0.5), tg, k.color);
                    right_reserve += w + 4.0;
                }

                let x = rect.left() + 8.0 + row.depth as f32 * 13.0;
                if let Some(id) = &row.folder {
                    let open = shell.filter.is_empty() && shell.expanded.contains(id) || !shell.filter.is_empty();
                    let c = theme::TEXT_DIM;
                    if open {
                        painter.add(egui::Shape::convex_polygon(
                            vec![Pos2::new(x, mid - 2.0), Pos2::new(x + 8.0, mid - 2.0), Pos2::new(x + 4.0, mid + 3.0)],
                            c,
                            Stroke::NONE,
                        ));
                    } else {
                        painter.add(egui::Shape::convex_polygon(
                            vec![Pos2::new(x + 1.0, mid - 4.0), Pos2::new(x + 1.0, mid + 4.0), Pos2::new(x + 6.0, mid)],
                            c,
                            Stroke::NONE,
                        ));
                    }
                }

                let mut text_x = x + if row.folder.is_some() { 13.0 } else { 4.0 };
                let clip = Rect::from_min_max(
                    Pos2::new(text_x, rect.top()),
                    Pos2::new((rect.right() - right_reserve).max(text_x + 12.0), rect.bottom()),
                );
                let rp = painter.with_clip_rect(clip);
                if let Some(code) = &row.code {
                    let code_col = if selected { theme::TEXT } else { theme::MONO };
                    let cg = rp.layout_no_wrap(code.clone(), egui::FontId::monospace(11.0), code_col);
                    let cw = cg.size().x;
                    rp.galley(Pos2::new(text_x, mid - cg.size().y * 0.5), cg, code_col);
                    text_x += cw + 6.0;
                }
                let text_col = if selected || is_top_group {
                    theme::TEXT
                } else if row.folder.is_some() {
                    Color32::from_rgb(220, 224, 232)
                } else {
                    theme::TEXT_DIM
                };
                let font = egui::FontId::proportional(if is_top_group { 12.2 } else { 11.8 });
                let lg = rp.layout_no_wrap(row.label.clone(), font, text_col);
                let lw = lg.size().x;
                rp.galley(Pos2::new(text_x, mid - lg.size().y * 0.5), lg, text_col);
                if let Some(d) = &row.detail {
                    let dg = rp.layout_no_wrap(d.clone(), egui::FontId::proportional(10.8), theme::TEXT_FAINT);
                    rp.galley(Pos2::new(text_x + lw + 7.0, mid - dg.size().y * 0.5), dg, theme::TEXT_FAINT);
                }
            }

            let tip = if matches!(&row.target, Some(Target::Model(_))) {
                format!("{}\nDrag onto 3D viewport to place", row.full_tooltip)
            } else {
                row.full_tooltip.clone()
            };
            if response.on_hover_text(tip).clicked() {
                clicked = Some(i);
            }
        }
    });

    if shell.rows.is_empty() {
        ui.label(theme::faint_label("No matching items."));
    }

    let pick = clicked.or(activate);
    if let Some(i) = pick {
        shell.cursor = i;
        let (folder, target, key) = {
            let r = &shell.rows[i];
            (r.folder.clone(), r.target.clone(), r.key.clone())
        };
        if let Some(f) = folder {
            if shell.filter.is_empty() {
                shell.toggle(&f);
            }
        } else if let Some(t) = target {
            shell.current = Some(key);
            app.open_target(&t);
        }
    }
}

// ---------------------------------------------------------------------------
// output dock
// ---------------------------------------------------------------------------

fn output_dock(shell: &mut Shell, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(theme::heading("Output"));
        ui.label(theme::faint_label(format!("{} messages", shell.output.len())));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if crate::ui::widgets::btn(ui, "Clear").clicked() {
                shell.output.clear();
            }
            if crate::ui::widgets::btn(ui, "Copy").clicked() {
                let text: Vec<String> = shell.output.iter().map(|(t, m)| format!("[{}] {m}", clock(*t))).collect();
                ui.ctx().copy_text(text.join("\n"));
            }
        });
    });
    ui.separator();
    let lines = shell.output.len();
    egui::ScrollArea::vertical()
        .id_salt("output_dock")
        .stick_to_bottom(true)
        .auto_shrink([false, false])
        .show_rows(ui, 16.0, lines, |ui, range| {
            for i in range {
                let (t, m) = &shell.output[i];
                ui.horizontal(|ui| {
                    ui.label(theme::mono(format!("[{}]", clock(*t))));
                    let lower = m.to_lowercase();
                    let color = if lower.contains("fail") || lower.contains("error") {
                        theme::ERR
                    } else if lower.contains("warn") {
                        theme::WARN
                    } else {
                        theme::TEXT_DIM
                    };
                    ui.label(egui::RichText::new(m).color(color).size(12.0));
                });
            }
        });
}

fn clock(seconds: f64) -> String {
    let s = seconds as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

// ---------------------------------------------------------------------------
// Quick Open
// ---------------------------------------------------------------------------

fn search_palette(app: &ViewerApp, query: &str, scope: &str) -> Vec<Hit> {
    let mut hits: Vec<Hit> = Vec::new();
    if let Some(rest) = query.trim_start().strip_prefix('>') {
        let q = rest.trim().to_lowercase();
        for (id, title, keys) in commands() {
            if q.is_empty() || title.to_lowercase().contains(&q) {
                hits.push(Hit { kind: "command", label: title, detail: keys.to_string(), target: Some(Target::Command(id)) });
            }
        }
        return hits;
    }
    let q = query.trim().to_lowercase();
    let Some(d) = app.data.as_deref() else { return hits };
    if q.is_empty() {
        return hits;
    }
    let text_hit = || Hit {
        kind: "text",
        label: format!("Search everywhere for \u{201c}{}\u{201d}", query.trim()),
        detail: "every file, dialogue line and engine function".into(),
        target: None,
    };
    let per_kind: usize = if scope.is_empty() { 9 } else { 80 };
    fn take<'a>(
        hits: &mut Vec<Hit>,
        (kind, scope, per_kind): (&'static str, &str, usize),
        q: &str,
        items: impl Iterator<Item = (String, String, Target)> + 'a,
    ) {
        if !scope.is_empty() && scope != kind {
            return;
        }
        let mut found: Vec<(bool, String, String, Target)> = Vec::new();
        for (label, detail, target) in items {
            let l = label.to_lowercase();
            if l.contains(q) || detail.to_lowercase().contains(q) {
                found.push((!l.starts_with(q), label, detail, target));
                if found.len() >= 400 {
                    break;
                }
            }
        }
        found.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.len().cmp(&b.1.len())));
        for (_, label, detail, target) in found.into_iter().take(per_kind) {
            hits.push(Hit { kind, label, detail, target: Some(target) });
        }
    }
    let k = |kind: &'static str| (kind, scope, per_kind);
    let place = |c: &str| d.areas.display_name(c).map(str::to_string);
    take(&mut hits, k("level"), &q, app.panels.editor.maps().iter().map(|m| {
        // the same words as the Project tree: "Heliodor Castle · Interior 2 (version C)"
        (crate::ui::panels::level_kind::readable_level(m, false), m.clone(), Target::Level(m.clone()))
    }));
    take(&mut hits, k("model"), &q, d.models.items.iter().map(|m| {
        (m.display_name.clone().unwrap_or_else(|| m.name.clone()), m.name.clone(), Target::Model(m.name.clone()))
    }));
    take(&mut hits, k("texture"), &q, d.textures.items.iter().map(|t| (t.name.clone(), String::new(), Target::Texture(t.name.clone()))));
    take(&mut hits, k("audio"), &q, d.audio.streams.iter().map(|s| {
        let title = if s.title.is_empty() { s.name.clone() } else { s.title.clone() };
        let detail = if title == s.name { String::new() } else { s.name.clone() };
        (title, detail, Target::Audio(s.name.clone()))
    }));
    take(&mut hits, k("table"), &q, d.tables.items.iter().map(|t| (t.name.clone(), String::new(), Target::Table(t.name.clone()))));
    take(&mut hits, k("script"), &q, d.scripts.items.iter().map(|s| {
        let raw = d.scripts.area_meta(&s.area).map(|m| m.title.clone()).filter(|t| !t.is_empty());
        let label = match raw {
            Some(raw) => crate::data::scripts::readable_title(&raw, &place),
            None => s.area.clone(),
        };
        (label, s.area.clone(), Target::Script(s.area.clone()))
    }));
    take(&mut hits, k("layout"), &q, d.layouts.items.iter().map(|l| {
        (l.display_name.clone(), format!("{} \u{b7} {}", l.stem, l.pack), Target::Layout(l.rel.clone()))
    }));
    take(&mut hits, k("area"), &q, d.areas.areas.iter().map(|a| {
        let label = crate::ui::panels::maps::area_title(d, a).unwrap_or_else(|| a.clone());
        (label, a.clone(), Target::Area(a.clone()))
    }));
    // always offered last: the full results page, which also reads dialogue and engine code
    hits.push(text_hit());
    hits
}

/// One result of the search box: name, the id it was found by (faint), what kind of thing it is.
fn palette_row(ui: &mut egui::Ui, hit: &Hit, selected: bool, scroll_to: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 3.0, theme::BG_SELECT);
        if scroll_to {
            response.scroll_to_me(None);
        }
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 3.0, theme::BG_HOVER);
    }
    let is_text = hit.target.is_none();
    let kind = match hit.kind {
        "audio" => "sound",
        "text" => "Shift+Enter",
        "command" if !hit.detail.is_empty() => "",
        k => k,
    };
    let p = ui.painter();
    let kind_w = p
        .text(rect.right_center() - egui::vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, kind, egui::FontId::proportional(11.0), theme::TEXT_FAINT)
        .width();
    let label = p.text(
        rect.left_center() + egui::vec2(8.0, 0.0),
        egui::Align2::LEFT_CENTER,
        crate::utils::elide(&hit.label, 56),
        egui::FontId::proportional(13.0),
        if is_text { theme::ACCENT } else { theme::TEXT },
    );
    // the id it was found by, faint, when there is room between the name and the kind
    let room = rect.right() - 8.0 - kind_w - 16.0 - (label.right() + 12.0);
    if !hit.detail.is_empty() && room > 40.0 {
        let chars = ((room / 6.5) as usize).max(4);
        p.text(
            egui::pos2(label.right() + 12.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            crate::utils::elide(&hit.detail, chars),
            egui::FontId::proportional(11.0),
            theme::TEXT_FAINT,
        );
    }
    response
}

impl Shell {
    /// The search box with nothing but levels, for whatever needs an open one.
    pub fn pick_level(&mut self) {
        self.palette_open = true;
        self.palette_scope = "level";
        self.palette_query.clear();
        self.palette_sig = usize::MAX;
    }
}

/// Opens the one search box in a scope ("" = everything, "text" = game text).
fn open_palette(shell: &mut Shell, app: &ViewerApp, scope: &'static str) {
    shell.palette_open = true;
    shell.palette_scope = scope;
    shell.palette_hits = search_palette(app, &shell.palette_query, scope);
    shell.palette_selected = 0;
}

fn palette(app: &mut ViewerApp, shell: &mut Shell, ctx: &egui::Context) {
    // Ctrl+F opens the box too, except on the Search page (which has its own field)
    if app.focus_search && app.section != Section::Search {
        app.focus_search = false;
        open_palette(shell, app, "");
    }
    // screenshots: DQXI_START_PALETTE="scope|query" opens the box once the indexes are loaded
    static START: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if app.data.is_some()
        && !START.load(std::sync::atomic::Ordering::Relaxed)
        && let Ok(v) = std::env::var("DQXI_START_PALETTE")
        && !v.is_empty()
    {
        START.store(true, std::sync::atomic::Ordering::Relaxed);
        let (scope, query) = v.split_once('|').unwrap_or(("", v.as_str()));
        let scope = SCOPES.iter().find(|(k, _)| *k == scope).map(|(k, _)| *k).unwrap_or("");
        shell.palette_query = query.to_string();
        open_palette(shell, app, scope);
    }
    if !shell.palette_open {
        return;
    }
    let mut open = true;
    let mut chosen: Option<Option<Target>> = None;
    const W: f32 = 660.0;
    let screen = ctx.content_rect();
    // under the top bar's search field, its right edges lined up; centred when the field is hidden
    let pos = match shell.palette_anchor {
        Some(r) => egui::pos2((r.right() - W).clamp(screen.left() + 8.0, (screen.right() - W - 8.0).max(8.0)), r.bottom() + 6.0),
        None => egui::pos2(screen.center().x - W / 2.0, 70.0),
    };
    egui::Window::new("Search")
        .title_bar(false)
        .fixed_pos(pos)
        .fixed_size(egui::vec2(W, 0.0))
        .frame(
            egui::Frame::new()
                .fill(theme::BG_RAISED)
                .stroke(egui::Stroke::new(1.0, theme::BORDER_LIGHT))
                .corner_radius(8.0)
                .shadow(egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: egui::Color32::from_black_alpha(130) })
                .inner_margin(egui::Margin::same(10)),
        )
        .show(ctx, |ui| {
            // read the keys first: the text field swallows Enter, Tab and the arrows
            let (down, up, enter, text_enter, tab, back_tab, esc) = ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                    i.consume_key(egui::Modifiers::SHIFT, egui::Key::Enter),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
                    i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab),
                    i.key_pressed(egui::Key::Escape),
                )
            });
            let hint = match shell.palette_scope {
                "" => "Open a level, model, sound, table, script\u{2026} by name or id",
                _ => "Type a name or id\u{2026}",
            };
            let entry = ui.add(
                egui::TextEdit::singleline(&mut shell.palette_query)
                    .hint_text(hint)
                    .desired_width(f32::INFINITY)
                    .margin(egui::vec2(8.0, 6.0)),
            );
            if !entry.has_focus() {
                entry.request_focus();
            }
            // scope chips: where to look (Tab / Shift+Tab step through them)
            let mut scope_changed = false;
            let at = SCOPES.iter().position(|(k, _)| *k == shell.palette_scope).unwrap_or(0);
            if tab || back_tab {
                let n = SCOPES.len();
                shell.palette_scope = SCOPES[if tab { (at + 1) % n } else { (at + n - 1) % n }].0;
                scope_changed = true;
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (key, title) in SCOPES {
                    let on = shell.palette_scope == key;
                    let chip = egui::Button::new(egui::RichText::new(title).size(11.5).color(if on { theme::TEXT } else { theme::TEXT_DIM }))
                        .fill(if on { theme::BG_SELECT } else { egui::Color32::TRANSPARENT })
                        .stroke(egui::Stroke::new(1.0, if on { theme::BORDER_LIGHT } else { theme::BORDER }))
                        .corner_radius(10.0)
                        .min_size(egui::vec2(0.0, 20.0));
                    if ui.add(chip).clicked() && !on {
                        shell.palette_scope = key;
                        scope_changed = true;
                    }
                }
            });
            // indexes still loading when the box opened: refresh the results as each one arrives
            let sig = app.data.as_deref().map(|d| {
                d.models.items.len() + d.textures.items.len() + d.audio.streams.len() + d.tables.items.len()
                    + d.scripts.items.len() + d.layouts.items.len() + d.areas.areas.len()
            }).unwrap_or(0) + app.panels.editor.maps().len();
            let loaded = std::mem::replace(&mut shell.palette_sig, sig) != sig;
            let query_changed = entry.changed() || scope_changed || loaded;
            if query_changed {
                shell.palette_hits = search_palette(app, &shell.palette_query, shell.palette_scope);
                shell.palette_selected = 0;
            }
            let n = shell.palette_hits.len();
            if text_enter && !shell.palette_query.trim().is_empty() {
                chosen = Some(None);
            } else if n > 0 {
                if down {
                    shell.palette_selected = (shell.palette_selected + 1).min(n - 1);
                }
                if up {
                    shell.palette_selected = shell.palette_selected.saturating_sub(1);
                }
                if enter {
                    chosen = Some(shell.palette_hits[shell.palette_selected].target.clone());
                }
            }
            let scroll_to_sel = query_changed || down || up;
            if esc {
                open = false;
            }
            ui.add_space(6.0);
            // the list, then "Search everywhere" pinned under it so it is always in reach
            let last = shell.palette_hits.len().saturating_sub(1);
            let pinned = shell.palette_hits.last().is_some_and(|h| h.target.is_none());
            egui::ScrollArea::vertical().max_height(360.0).auto_shrink([false, true]).min_scrolled_height(240.0).show(ui, |ui| {
                for (i, hit) in shell.palette_hits.iter().enumerate() {
                    if pinned && i == last {
                        continue;
                    }
                    if palette_row(ui, hit, i == shell.palette_selected, scroll_to_sel).clicked() {
                        chosen = Some(hit.target.clone());
                    }
                }
                if shell.palette_hits.len() <= 1 && !shell.palette_query.trim().is_empty() && !shell.palette_query.trim_start().starts_with('>') {
                    ui.add_space(4.0);
                    ui.label(theme::faint_label("  No level, model, sound or file by that name"));
                }
            });
            if pinned {
                ui.add_space(2.0);
                let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
                ui.painter().hline(r.x_range(), r.center().y, egui::Stroke::new(1.0, theme::BORDER));
                ui.add_space(2.0);
                let hit = &shell.palette_hits[last];
                if palette_row(ui, hit, shell.palette_selected == last, false).clicked() {
                    chosen = Some(None);
                }
            }
            ui.add_space(4.0);
            ui.label(theme::faint_label(
                "\u{2191}\u{2193} pick  \u{b7}  Enter open  \u{b7}  Tab where to look  \u{b7}  Shift+Enter search everywhere  \u{b7}  > commands  \u{b7}  Esc close",
            ));
        });
    match chosen {
        Some(Some(target)) => {
            app.open_target(&target);
            open = false;
        }
        Some(None) => {
            let q = shell.palette_query.trim().to_string();
            app.open_search(&q);
            open = false;
        }
        None => {}
    }
    if !open {
        shell.palette_open = false;
        shell.palette_query.clear();
        shell.palette_hits.clear();
        shell.palette_scope = "";
        shell.palette_fresh = true;
    }
}

// ---------------------------------------------------------------------------
// menu bar, workspace tabs
// ---------------------------------------------------------------------------

fn menu_item(ui: &mut egui::Ui, label: &str, keys: &str, enabled: bool) -> bool {
    crate::ui::widgets::menu_row(ui, label, keys, None, false, enabled)
}

fn menu_item_indented(ui: &mut egui::Ui, label: &str, keys: &str, enabled: bool) -> bool {
    crate::ui::widgets::menu_row_aligned(ui, label, keys, None, true, false, enabled)
}

fn menu_check(ui: &mut egui::Ui, label: &str, keys: &str, checked: bool) -> bool {
    crate::ui::widgets::menu_row(ui, label, keys, Some(checked), false, true)
}

pub fn menu_bar(app: &mut ViewerApp, shell: &mut Shell, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        let (logo_rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), egui::Sense::hover());
        crate::ui::widgets::paint_app_logo(ui.painter(), logo_rect);
        ui.add_space(4.0);
        crate::ui::widgets::menu_button(ui, "file", "File", 280.0, |ui| {
            if menu_item(ui, "Search or open\u{2026}", "Ctrl+P", true) {
                open_palette(shell, app, "");
                ui.close();
            }
            if menu_item(ui, "Command palette\u{2026}", "Ctrl+Shift+P", true) {
                shell.palette_open = true;
                shell.palette_query = ">".into();
                shell.palette_hits = search_palette(app, ">", "");
                shell.palette_selected = 0;
                ui.close();
            }
            use crate::ui::widgets::menu_row_about as entry;
            if entry(ui, "Projects\u{2026}", "Switch to another mod or start a new one", "", true) {
                app.show_projects();
                ui.close();
            }
            ui.separator();
            if entry(ui, "Save this page", "Puts what you changed here into your mod", "Ctrl+S", app.section.saves()) {
                shell.save_due = Some(Save::Page(app.section));
                ui.close();
            }
            if entry(ui, "Save everything", "The same for all pages and levels at once", "Ctrl+Shift+S", !app.not_in_mod().is_empty()) {
                shell.save_due = Some(Save::All);
                ui.close();
            }
            if entry(ui, "See my changes\u{2026}", "Everything your mod changes, with Undo", "", true) {
                app.show_changes();
                ui.close();
            }
            ui.separator();
            if entry(ui, "Export for 3DS or emulator\u{2026}", "Makes the files that are needed to play your mod", "", true) {
                app.go(Section::Playtest);
                app.panels.playtest.show_run();
                ui.close();
            }
            if entry(ui, "Share with other modders\u{2026}", "Makes a small .zip to add in their DQXI Studio", "", true) {
                app.share_mod();
                ui.close();
            }
            if entry(ui, "Add someone else's mod\u{2026}", "Brings their changes into your mod", "", true) {
                app.add_mod();
                ui.close();
            }
            ui.separator();
            if menu_item(ui, "Open project folder", "", true) {
                let _ = std::process::Command::new("explorer").arg(&app.dirs.root).spawn();
                ui.close();
            }
        });
        crate::ui::widgets::menu_button(ui, "edit", "Edit", 220.0, |ui| {
            if menu_item(ui, "Undo", "Ctrl+Z", app.can_undo_active()) {
                app.undo_active();
                ui.close();
            }
            if menu_item(ui, "Redo", "Ctrl+Y", app.can_redo_active()) {
                app.redo_active();
                ui.close();
            }
            ui.separator();
            if menu_item(ui, "Preferences\u{2026}", "", true) {
                shell.prefs_open = true;
                ui.close();
            }
            ui.separator();
            if menu_item(ui, "Search everywhere\u{2026}", "Ctrl+F", true) {
                app.focus_search = true;
                ui.close();
            }
        });
        crate::ui::widgets::menu_button(ui, "view", "View", 252.0, |ui| {
            let proj_vis = shell.project_visible(app.section);
            if menu_check(ui, "Project dock", "Ctrl+B", proj_vis) {
                shell.toggle_project(app.section);
                ui.close();
            }
            if menu_check(ui, "Output dock", "Ctrl+J", shell.show_output) {
                shell.show_output = !shell.show_output;
                ui.close();
            }
            if menu_item_indented(ui, "Reset layout", "", true) {
                shell.reset_project_docks();
                shell.show_output = false;
                shell.ui_scale = 1.0;
                app.panels.editor.show_scene_dock = true;
                app.panels.editor.show_inspector_dock = true;
                ui.ctx().set_zoom_factor(1.0);
                ui.close();
            }
            ui.separator();
            if menu_item_indented(ui, "Next workspace", "Ctrl+Tab", true) {
                app.cycle_section(true);
                ui.close();
            }
            if menu_item_indented(ui, "Previous workspace", "Ctrl+Shift+Tab", true) {
                app.cycle_section(false);
                ui.close();
            }
        });
        crate::ui::widgets::menu_button(ui, "go", "Go", 260.0, |ui| {
            if menu_item(ui, "Back", "Alt+Left", !app.nav_back.is_empty()) {
                app.nav_go_back();
                ui.close();
            }
            if menu_item(ui, "Forward", "Alt+Right", !app.nav_forward.is_empty()) {
                app.nav_go_forward();
                ui.close();
            }
            ui.separator();
            for ws in WORKSPACES {
                for section in ws.sections() {
                    if menu_item(ui, &format!("{}  \u{203a}  {}", ws.title(), section.title()), "", true) {
                        app.go(*section);
                        ui.close();
                    }
                }
            }
        });
        crate::ui::widgets::menu_button(ui, "help", "Help", 190.0, |ui| {
            if menu_item(ui, "Tour", "", true) {
                app.tour.start();
                ui.close();
            }
            if menu_item(ui, "Setup wizard", "", !dqxi_formats::projects::is_linked(&app.dirs.root)) {
                app.setup.start();
                ui.close();
            }
            if menu_item(ui, "Keyboard shortcuts", "", true) {
                shell.keys_open = true;
                ui.close();
            }
            ui.separator();
            if menu_item(ui, "Guides", "", true) {
                crate::ui::widgets::open_in_browser(&crate::updates::doc_url("README.md"));
                ui.close();
            }
            if menu_item(ui, "Search for updates", "", true) {
                let root = app.dirs.root.clone();
                app.updates.ask(&root);
                ui.close();
            }
            if menu_item(ui, "About and credits", "", true) {
                app.about_open = true;
                ui.close();
            }
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.label(theme::faint_label(format!("DQXI Studio {}", crate::updates::VERSION)));
            });
        });
        // the menus are commands, the categories are places: a line and a framed strip with icons keep them apart
        ui.add_space(8.0);
        crate::ui::icons::vsep(ui);
        ui.add_space(8.0);
        workspace_strip(app, ui);
        // what is left after the menus and workspace tabs: the right-hand tools shrink instead of
        // drawing over the tabs in a narrow window (search and Quick Open stay on Ctrl+P / the Home page)
        let room = ui.available_width();
        let (show_search, show_quick, show_version, short_version) = (room > 640.0, room > 500.0, room > 300.0, room < 760.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let place = app.panels.editor.open_place();
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.menu_button("\u{25BC}", |ui| {
                let here = place.as_ref().map_or("Where I am editing (no level open)".to_string(), |p| format!("Where I am editing: {p}"));
                if ui.add_enabled(place.is_some(), egui::Button::new(here)).clicked() {
                    app.play_here();
                    ui.close();
                }
                if ui.button("Title screen").clicked() {
                    app.start_run_at(true, None);
                    ui.close();
                }
            })
            .response
            .on_hover_text("Choose where the game starts");
            let starting = app.panels.playtest.running();
            let tip = match place.filter(|_| app.panels.playtest.starts_in_level()) {
                Some(p) => format!("Starts the game with your mod in {p}: next to the selected object, or where the view points"),
                None => "Starts the game with your mod at the title screen. With a level open in the Level Editor it starts there".into(),
            };
            if crate::ui::widgets::btn_primary(ui, if starting { "Starting\u{2026}" } else { "Play" }, Some(Icon::Play), None, !starting)
                .on_hover_text(tip)
                .clicked()
            {
                app.start_run(true);
            }
            ui.spacing_mut().item_spacing.x = 8.0;
            if crate::ui::widgets::btn_secondary(ui, "Export", None, true)
                .on_hover_text("Validate the mod workspace, then write the selected target")
                .clicked()
            {
                app.start_run(false);
            }
            // one search box: opens anything by name, or finds words in game text (Tab picks where to look)
            shell.palette_anchor = None;
            if show_quick {
                let field = search_field(ui, if room > 900.0 { 280.0 } else if show_search { 190.0 } else { 120.0 });
                shell.palette_anchor = Some(field.rect);
                if field.clicked() {
                    open_palette(shell, app, "");
                }
            }
            if show_version {
                version_menu(app, ui, short_version);
            }
        });
    });
}

/// Home, World, Assets… as one framed switch; the open one is raised.
fn workspace_strip(app: &mut ViewerApp, ui: &mut egui::Ui) {
    const H: f32 = 28.0;
    let current = app.section.workspace();
    let font = egui::FontId::proportional(12.5);
    // in a narrow window the names alone have to do
    let icon_w = if ui.ctx().content_rect().width() > 1200.0 { 19.0 } else { 0.0 };
    let widths = WORKSPACES.map(|ws| ui.painter().layout_no_wrap(ws.title().to_string(), font.clone(), theme::TEXT).size().x + icon_w + 20.0);
    let (strip, _) = ui.allocate_exact_size(Vec2::new(widths.iter().sum::<f32>() + 4.0, H), egui::Sense::hover());
    ui.painter().rect(strip, 7.0, theme::BG, Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
    let mut left = strip.left() + 2.0;
    for (ws, w) in WORKSPACES.into_iter().zip(widths) {
        let rect = egui::Rect::from_min_size(Pos2::new(left, strip.top() + 2.0), Vec2::new(w, H - 4.0));
        left += w;
        let selected = ws == current;
        let response = ui.interact(rect, ui.scope_id().with(("workspace", ws.title())), egui::Sense::click());
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if selected {
            ui.painter().rect(rect, 5.0, theme::BG_HOVER, Stroke::new(1.0, theme::BORDER_LIGHT), egui::StrokeKind::Inside);
        } else if response.hovered() {
            ui.painter().rect_filled(rect, 5.0, theme::BG_RAISED);
        }
        let ink = if selected { theme::ACCENT } else { theme::TEXT };
        if icon_w > 0.0 {
            ws.sections()[0].paint_icon(ui.painter(), Pos2::new(rect.left() + 16.0, rect.center().y), ink);
        }
        ui.painter().text(Pos2::new(rect.left() + 10.0 + icon_w, rect.center().y), egui::Align2::LEFT_CENTER, ws.title(), font.clone(), ink);
        if response.clicked() && !selected {
            app.go(ws.sections()[0]);
        }
    }
}

/// The top bar's search box: looks like a field, opens the search pop-up.
fn search_field(ui: &mut egui::Ui, width: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 26.0), egui::Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }
    let p = ui.painter();
    p.rect(
        rect,
        5.0,
        theme::BG_INPUT,
        egui::Stroke::new(1.0, if hovered { theme::BORDER_LIGHT } else { theme::BORDER }),
        egui::StrokeKind::Inside,
    );
    let icon = egui::Rect::from_center_size(egui::pos2(rect.left() + 15.0, rect.center().y), egui::vec2(13.0, 13.0));
    crate::ui::icons::paint(p, icon, crate::ui::icons::Icon::Search, theme::TEXT_FAINT);
    let keys = p.text(rect.right_center() - egui::vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, "Ctrl+P", egui::FontId::proportional(10.5), theme::TEXT_FAINT);
    if rect.width() > 150.0 {
        let hint = if rect.width() > 220.0 { "Search or open\u{2026}" } else { "Search\u{2026}" };
        p.text(egui::pos2(rect.left() + 28.0, rect.center().y), egui::Align2::LEFT_CENTER, hint, egui::FontId::proportional(12.0), theme::TEXT_DIM);
    }
    let _ = keys;
    resp.on_hover_text("Open a level, model, sound, table\u{2026} by name, or search everywhere, dialogue and code included")
}

const PATCH_PICK: &str = "game_patch_file";

/// "Game: <version>" picker: the retail game or a patched one (tools/game_version.py).
fn version_menu(app: &mut ViewerApp, ui: &mut egui::Ui, short: bool) {
    let busy = app.version_job.running();
    let label = if busy {
        format!("Game: {}\u{2026}", app.version_job.label)
    } else if short {
        app.versions.active_label().to_string()
    } else {
        // a drop-down, not a sentence with a link in brackets
        format!("{}  \u{25BC}", app.versions.active_label())
    };
    let color = if app.versions.is_patched() { theme::ACCENT } else { theme::TEXT_DIM };
    let outdated = app.versions.list.iter().any(|v| v.newer.is_some());
    let response = ui.menu_button(egui::RichText::new(label).color(color), |ui| {
        ui.set_max_width(430.0);
        ui.label(theme::faint_label("Which game the whole project reads and edits"));
        if dqxi_formats::projects::is_linked(&app.dirs.root) {
            ui.label(theme::dim_label("All your projects share the game files. Open the main project (File > Projects) to switch or update the version."));
        }
        let unsaved = app.unsaved();
        if !unsaved.is_empty() {
            ui.label(theme::dim_label(format!("Save or close {} unsaved document(s) first.", unsaved.len())));
        }
        if let Some(to) = app.versions.unfinished.clone() {
            ui.label(theme::dim_label(format!("A switch to {} was interrupted: pick it again to finish.", app.versions.label(&to))));
        }
        let free = !busy && unsaved.is_empty() && !dqxi_formats::projects::is_linked(&app.dirs.root);
        for v in app.versions.list.clone() {
            ui.separator();
            let current = v.name == app.versions.active;
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(v.installed && free, egui::Button::selectable(current, v.label.clone()))
                    .on_hover_text(v.summary.clone())
                    .clicked()
                {
                    app.switch_version(&v.name);
                    ui.close();
                }
                if let Some(kind) = dqxi_formats::game_version::made_by(&v.name) {
                    ui.label(egui::RichText::new(kind).size(11.0).color(if v.name == dqxi_formats::wtt::NAME { theme::OK } else { theme::ACCENT }));
                }
                if v.name != "original" {
                    let (text, tip) = match (v.installed, &v.newer) {
                        (true, Some(tag)) if !tag.is_empty() => (format!("Update to {tag}\u{2026}"), "See what is new and get it. Your edits are carried over"),
                        (true, Some(_)) => ("Update".into(), "The patch file changed since it was imported: import it again"),
                        (true, None) => ("Re-import".into(), "Read the patch again and rebuild this version"),
                        (false, _) if v.online => ("Download and use".into(), "Downloads the newest patch from its maker's GitHub page"),
                        (false, _) => ("Import".into(), "Read the patch file and build this version"),
                    };
                    if ui.add_enabled_ui(free, |ui| crate::ui::widgets::btn_small(ui, &text)).inner.on_hover_text(tip).clicked() {
                        // a newer release shows its changes first
                        if v.newer.as_ref().is_some_and(|t| !t.is_empty()) {
                            app.updates.patch = Some(v.name.clone());
                        } else {
                            app.import_version(&v.name, None);
                        }
                        ui.close();
                    }
                }
            });
            if let Some(o) = dqxi_formats::game_version::origin(&v.name) {
                ui.label(theme::faint_label(o));
            }
            if v.name == dqxi_formats::wtt::NAME && ui.link("World Tree Translation on GitHub").clicked() {
                crate::ui::widgets::open_in_browser(dqxi_formats::wtt::PAGE);
            }
            if v.installed && !v.detail.is_empty() {
                ui.label(theme::faint_label(v.detail.clone()));
            }
            if v.report.is_some() && ui.link("What the last update did with your edits").clicked() {
                app.patch_report = Some(v.name.clone());
                ui.close();
            }
        }
        ui.separator();
        if ui.add_enabled(free, egui::Button::new("Import another patch\u{2026}")).on_hover_text("A LayeredFS .zip, .dq11patch, .dqxipatch or patched .3ds on your PC").clicked() {
            let filter = "Game patches (*.zip;*.dqxipatch;*.dq11patch;*.3ds;*.cci)|*.zip;*.dqxipatch;*.dq11patch;*.3ds;*.cci";
            crate::ui::file_pick::open(ui.ctx(), PATCH_PICK, "Choose the patch file", crate::ui::file_pick::Pick::File(filter));
            ui.close();
        }
        ui.label(theme::faint_label("Edits in mod/ belong to the version they were made on."));
    });
    if let Some(file) = crate::ui::file_pick::take(PATCH_PICK) {
        let stem = std::path::Path::new(&file).file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
        let name: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        // never over a built-in version
        app.import_version(&format!("file_{}", name.trim_matches('_')), Some(&file));
    }
    if outdated {
        response.response.on_hover_text("A newer translation patch is available: open to update");
    } else {
        response.response.on_hover_text("Game version the project reads and edits. Click to switch.");
    }
}

/// Section tabs of the active workspace, cleanly painted with icon + bottom accent bar.
pub fn section_tabs(app: &mut ViewerApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let ws: Workspace = app.section.workspace();
        for section in ws.sections() {
            let selected = *section == app.section;
            let title = section.title();
            let ink = if selected { theme::TEXT } else { theme::TEXT_DIM };
            let galley = ui.painter().layout_no_wrap(title.to_string(), egui::FontId::proportional(12.5), ink);
            let w = 28.0 + galley.size().x + 12.0;
            let (rect, response) = ui.allocate_exact_size(Vec2::new(w, 28.0), egui::Sense::click());
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if ui.is_rect_visible(rect) {
                if !selected && response.hovered() {
                    ui.painter().rect_filled(
                        rect.shrink2(Vec2::new(0.0, 2.0)),
                        6.0,
                        theme::BG_HOVER,
                    );
                }
                if selected {
                    ui.painter().line_segment(
                        [Pos2::new(rect.left() + 6.0, rect.bottom() - 1.0), Pos2::new(rect.right() - 6.0, rect.bottom() - 1.0)],
                        Stroke::new(2.0, theme::ACCENT),
                    );
                }
                let icon_col = if selected {
                    theme::ACCENT
                } else if response.hovered() {
                    theme::TEXT
                } else {
                    theme::TEXT_DIM
                };
                section.paint_icon(ui.painter(), Pos2::new(rect.left() + 14.0, rect.center().y), icon_col);
                let text_col = if selected || response.hovered() { theme::TEXT } else { theme::TEXT_DIM };
                let draw_g = if text_col == ink {
                    galley
                } else {
                    ui.painter().layout_no_wrap(title.to_string(), egui::FontId::proportional(12.5), text_col)
                };
                ui.painter().galley(
                    Pos2::new(rect.left() + 27.0, rect.center().y - draw_g.size().y * 0.5),
                    draw_g,
                    text_col,
                );
            }
            if response.clicked() {
                app.go(*section);
            }
        }
    });
}

/// Open documents: unified tab pills with kind color dot, unsaved pip, and integrated close `×`.
fn document_tabs(app: &mut ViewerApp, shell: &mut Shell, ui: &mut egui::Ui) {
    let unsaved_levels = app.panels.editor.unsaved_levels();
    let mut reopen: Option<usize> = None;
    let mut close: Option<usize> = None;
    egui::ScrollArea::horizontal().id_salt("doc_tabs_scroll").auto_shrink([false, true]).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (i, doc) in shell.docs.iter().enumerate() {
                let active = shell.current_doc == Some(i);
                let is_unsaved = matches!(doc, Target::Level(n) if unsaved_levels.iter().any(|(id, _)| id == n));
                let title = match doc {
                    Target::Level(n) => crate::utils::elide(&crate::ui::panels::level_kind::readable_level(n, false), 32),
                    _ => format!("{}  {}", doc.kind(), crate::utils::elide(doc.name(), 20)),
                };
                let kind_col = match doc {
                    Target::Level(_) | Target::Area(_) => scope_color("levels"),
                    Target::Model(_) => scope_color("models"),
                    Target::Texture(_) => scope_color("textures"),
                    Target::Layout(_) => scope_color("layouts"),
                    Target::Audio(_) => scope_color("audio"),
                    _ => theme::INFO,
                };
                let ink = if active { theme::TEXT } else { theme::TEXT_DIM };
                let galley = ui.painter().layout_no_wrap(title, egui::FontId::proportional(12.0), ink);
                let unsaved_w = if is_unsaved { 10.0 } else { 0.0 };
                let tab_w = 18.0 + galley.size().x + unsaved_w + 22.0;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(tab_w, 24.0), egui::Sense::click());
                let close_rect = Rect::from_center_size(Pos2::new(rect.right() - 11.0, rect.center().y), Vec2::splat(16.0));
                let hover_pos = ui.input(|inp| inp.pointer.hover_pos());
                let over_close = hover_pos.is_some_and(|p| close_rect.contains(p));
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }

                if ui.is_rect_visible(rect) {
                    let fill = if active {
                        theme::BG_RAISED
                    } else if resp.hovered() {
                        theme::BG_HOVER
                    } else {
                        Color32::TRANSPARENT
                    };
                    if fill != Color32::TRANSPARENT {
                        ui.painter().rect_filled(rect, 6.0, fill);
                    }
                    // Kind color dot
                    ui.painter().circle_filled(Pos2::new(rect.left() + 9.0, rect.center().y), 3.0, kind_col);
                    // Title
                    ui.painter().galley(
                        Pos2::new(rect.left() + 17.0, rect.center().y - galley.size().y * 0.5),
                        galley,
                        ink,
                    );
                    if is_unsaved {
                        ui.painter().circle_filled(Pos2::new(close_rect.left() - 6.0, rect.center().y), 2.8, theme::WARN);
                    }
                    // Integrated close × (shown on hover or when active)
                    if active || resp.hovered() {
                        if over_close {
                            ui.painter().rect_filled(close_rect, 4.0, Color32::from_rgba_unmultiplied(255, 255, 255, 22));
                        }
                        let x_col = if over_close { theme::TEXT } else { theme::TEXT_DIM };
                        icons::paint(ui.painter(), close_rect.shrink(3.5), Icon::Close, x_col);
                    }
                }

                if resp.middle_clicked() || (resp.clicked() && over_close) {
                    close = Some(i);
                } else if resp.clicked() {
                    reopen = Some(i);
                }
                resp.on_hover_text("Click to open \u{b7} middle-click or \u{d7} to close");
            }
        });
    });
    if let Some(i) = close {
        shell.docs.remove(i);
        shell.current_doc = None;
    } else if let Some(i) = reopen {
        let target = shell.docs[i].clone();
        shell.current_doc = Some(i);
        app.open_target(&target);
        // re-opening should not reorder the strip
        app.opened.clear();
    }
}

/// Ctrl+S / Ctrl+Shift+S, also while typing. A field that is being typed in lets go of the cursor for one frame first,
/// because some only take over what was typed then; the save follows in the next frame, or when an older one is done.
fn save_when_due(app: &mut ViewerApp, shell: &mut Shell, ctx: &egui::Context) {
    let ready = match shell.save_due {
        Some(Save::All) => !app.saving(),
        Some(Save::Page(section)) => !app.page_busy(section),
        None => false,
    };
    if ready {
        match shell.save_due.take() {
            Some(Save::Page(section)) => app.save_page(section),
            _ => app.save_all(),
        }
        shell.save_running = app.saving();
        shell.level_save = app.panels.editor.saving();
    } else if shell.save_running && !app.saving() {
        shell.save_running = false;
        let mut errors = app.page_errors();
        if shell.level_save {
            errors.extend(app.panels.editor.mod_save_errors());
        }
        app.status = if errors.is_empty() { "Saved to the mod".into() } else { format!("Saving did not work: {}", errors.join("; ")) };
    }
    if let Some(id) = shell.typed_in.take() {
        ctx.memory_mut(|m| m.request_focus(id));
    }
    if app.quit.open() {
        return;
    }
    let key = ctx.input(|i| (i.modifiers.command && i.key_pressed(egui::Key::S)).then_some(i.modifiers.shift));
    if let Some(all) = key {
        shell.save_due = Some(if all { Save::All } else { Save::Page(app.section) });
        if let Some(id) = ctx.memory(|m| m.focused()) {
            ctx.memory_mut(|m| m.surrender_focus(id));
            shell.typed_in = Some(id);
        }
        ctx.request_repaint();
    }
}

/// Everything around the central panel. Call once per frame from `App::ui`.
pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let mut shell = std::mem::take(&mut app.shell);
    shell.init(&app.dirs.root.clone());
    app.panels.editor.ensure_maps(&app.dirs.root.clone());
    app.panels.editor.check_unsaved(&ctx, &app.dirs.root.clone());
    let now = ctx.input(|i| i.time);
    shell.record_status(now, &app.status.clone());

    // global shortcuts
    if app.saving() {
        app.poll_saves(&ctx);
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
    }
    save_when_due(app, &mut shell, &ctx);
    for target in std::mem::take(&mut app.opened) {
        let key = (target.kind(), target.name().to_string());
        shell.docs.retain(|d| (d.kind(), d.name().to_string()) != key);
        shell.docs.push(target);
        if shell.docs.len() > 14 {
            shell.docs.remove(0);
        }
        shell.current_doc = Some(shell.docs.len() - 1);
    }
    let (quick, project, output, undo, redo) = ctx.input(|i| {
        let c = i.modifiers.command;
        (
            c && !i.modifiers.shift && i.key_pressed(egui::Key::P),
            c && i.key_pressed(egui::Key::B),
            c && i.key_pressed(egui::Key::J),
            c && !i.modifiers.shift && i.key_pressed(egui::Key::Z),
            c && (i.key_pressed(egui::Key::Y) || (i.modifiers.shift && i.key_pressed(egui::Key::Z))),
        )
    });
    if quick {
        if shell.palette_open {
            shell.palette_open = false;
        } else {
            open_palette(&mut shell, app, "");
        }
    }
    let commands_key = ctx.input(|i| i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::P));
    if commands_key {
        shell.palette_open = true;
        shell.palette_query = ">".into();
        shell.palette_hits = search_palette(app, ">", "");
        shell.palette_selected = 0;
    }
    if project {
        shell.toggle_project(app.section);
    }
    if output {
        shell.show_output = !shell.show_output;
    }
    // the Tables page reads these keys itself, around its cell editor
    if !ctx.egui_wants_keyboard_input() && app.section != Section::Tables {
        if undo {
            app.undo_active();
        }
        if redo {
            app.redo_active();
        }
    }

    egui::Panel::top("menubar")
        .frame(egui::Frame::new().fill(theme::BG_RAISED).inner_margin(egui::Margin::symmetric(10, 5)))
        .show(ui, |ui| menu_bar(app, &mut shell, ui));
    if app.section.workspace().sections().len() > 1 {
        egui::Panel::top("section_tabs")
            .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin { left: 10, right: 10, top: 0, bottom: 0 }))
            .show(ui, |ui| section_tabs(app, ui));
    }
    if !shell.docs.is_empty() {
        egui::Panel::top("doc_tabs")
            .frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::symmetric(10, 2)))
            .show(ui, |ui| document_tabs(app, &mut shell, ui));
    }
    egui::Panel::bottom("status")
        .frame(egui::Frame::new().fill(theme::BG_RAISED).inner_margin(egui::Margin::symmetric(12, 4)))
        .show(ui, |ui| app.status_bar_ui(ui, &mut shell));
    if shell.show_output {
        egui::Panel::bottom("output")
            .resizable(true)
            .default_size(150.0)
            .min_size(70.0)
            .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(8)))
            .show(ui, |ui| output_dock(&mut shell, ui));
    }
    if shell.project_visible(app.section) {
        let unsaved_levels: HashSet<String> = app.panels.editor.unsaved_levels().into_iter().map(|(id, _)| id).collect();
        let boot_label = app.boot_label_pub();
        let progress = app.boot_progress();
        egui::Panel::left("project")
            .resizable(true)
            .default_size(260.0)
            .min_size(180.0)
            .max_size(460.0)
            .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::symmetric(8, 4)))
            .show(ui, |ui| {
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    if progress < 1.0 {
                        ui.add_space(4.0);
                        ui.label(theme::faint_label(&boot_label));
                        ui.add(egui::ProgressBar::new(progress).desired_height(4.0));
                    } else {
                        ui.add_space(2.0);
                        ui.label(theme::faint_label(format!(
                            "{} rows · Ctrl+P Quick Open",
                            human_count(shell.rows.len())
                        )))
                        .on_hover_text(boot_label);
                    }
                    ui.separator();
                    ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                        project_dock(app, &mut shell, ui, &unsaved_levels);
                    });
                });
            });
    } else if crate::ui::dock::edge_tab(ui, "project_tab", crate::ui::dock::Side::Left, Icon::Folder, "Project") {
        shell.toggle_project(app.section);
    }
    palette(app, &mut shell, &ctx);
    let dirty = !app.unsaved().is_empty();
    let title = format!(
        "{}DQXI Studio - {}",
        if dirty { "\u{25cf} " } else { "" },
        app.section.title()
    );
    if title != shell.window_title {
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
        shell.window_title = title;
    }
    shell.persist_layout(&app.dirs.root.clone());
    if shell.ui_scale < 0.5 {
        shell.ui_scale = 1.0;
    }
    if (ctx.zoom_factor() - shell.ui_scale).abs() > 0.001 && !shell.prefs_open {
        ctx.set_zoom_factor(shell.ui_scale);
    }
    if shell.keys_open {
        let mut open = true;
        crate::ui::window::AppWindow::modal("shell_keyboard_shortcuts", "Keyboard shortcuts").width(560.0).dismiss_outside(true).show(&ctx, &mut open, |ui| {
            let groups: [(&str, &[(&str, &str)]); 4] = [
                ("Everywhere", &[
                    ("Ctrl+P", "Quick Open (any level, model, texture, sound, table, script)"),
                    ("Ctrl+Shift+P", "Command palette"),
                    ("Ctrl+F", "Search everywhere"),
                    ("Ctrl+B / Ctrl+J", "Show or hide the Project dock / Output"),
                    ("Ctrl+S / Ctrl+Shift+S", "Save this page / everything to the mod"),
                    ("Ctrl+Z / Ctrl+Y", "Undo / Redo in the front editor"),
                    ("Ctrl+Tab / Ctrl+Shift+Tab", "Next / previous section"),
                    ("Alt+Left / Mouse Back", "Go back to previous section"),
                    ("Alt+Right / Mouse Fwd", "Go forward to next section"),
                ]),
                ("Level Editor (3D)", &[
                    ("F2", "Switch between 3D and 2D mode"),
                    ("1 2 3 4", "Select / Move / Rotate / Scale"),
                    ("W A S D", "Fly forward / left / back / right"),
                    ("Space / Shift", "Fly up / down"),
                    ("Right-drag", "Free-look camera"),
                    ("Middle-drag / Alt+Right-drag", "Pan camera"),
                    ("Wheel", "Zoom (also scales fly speed)"),
                    ("X / G", "Toggle Snap / Grid"),
                    ("P", "Pause / resume preview animations"),
                    ("F", "Focus the selection"),
                    ("Esc", "Deselect"),
                    ("Ctrl+D / Delete", "Duplicate / delete the selection"),
                    ("Drag (Select tool) or Shift+drag", "Box select"),
                    ("Shift+click", "Add or remove a node from the selection"),
                ]),
                ("Level Editor (2D)", &[
                    ("F2", "Switch between 2D and 3D mode"),
                    ("1 / 2 / 3", "Objects / Tiles / Collision mode"),
                    ("F", "Fit map to view"),
                    ("G / L / C", "Toggle tile grid / labels / walk grid overlay"),
                    ("B / E / I / M", "Tiles: Paint / Erase / Pick / Select & Move"),
                    ("Alt+click", "Tiles: quick-pick tile under pointer"),
                    ("P / S / [ ]", "Tiles: Palette / Solo layer / prev & next layer"),
                    ("Ctrl+C / Delete / Esc", "Tiles: Copy to brush / Clear / Deselect"),
                    ("B / E", "Collision: paint Blocked / Walkable"),
                    ("Ctrl+D / Delete / Esc", "Objects: Duplicate / Delete / Deselect"),
                ]),
                ("Scene tree", &[
                    ("Up / Down", "Move the selection"),
                    ("Double-click", "Select and focus"),
                    ("Right-click", "Focus, Duplicate, Delete"),
                ]),
            ];
            for (title, rows) in groups {
                ui.label(egui::RichText::new(title).strong());
                egui::Grid::new(("keys", title)).num_columns(2).spacing([16.0, 3.0]).show(ui, |ui| {
                    for (key, what) in rows {
                        ui.label(theme::mono(*key));
                        ui.label(theme::dim_label(*what));
                        ui.end_row();
                    }
                });
                ui.add_space(6.0);
            }
        });
        if !open {
            shell.keys_open = false;
        }
    }
    if shell.prefs_open {
        let mut open = true;
        let mut close_clicked = false;
        let root = app.dirs.root.clone();
        crate::ui::window::AppWindow::modal("shell_preferences", "Preferences")
            .width(490.0)
            .show(&ctx, &mut open, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;

                // -- Interface --
                egui::Frame::group(ui.style())
                    .fill(theme::BG_PANEL)
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label(egui::RichText::new("Interface").strong().color(theme::TEXT));
                        ui.add_space(2.0);
                        egui::Grid::new("prefs_interface_grid")
                            .num_columns(2)
                            .spacing([14.0, 6.0])
                            .show(ui, |ui| {
                                ui.label("UI scale");
                                ui.horizontal(|ui| {
                                    let resp = ui.add(
                                        egui::Slider::new(&mut shell.ui_scale, 0.75..=2.0)
                                            .fixed_decimals(2)
                                            .custom_formatter(|v, _| format!("{}%", (v * 100.0).round() as i32)),
                                    );
                                    if resp.drag_stopped() || resp.lost_focus() {
                                        ctx.set_zoom_factor(shell.ui_scale);
                                    }
                                    for (lbl, val) in [("100%", 1.0), ("125%", 1.25), ("150%", 1.5)] {
                                        let active = (shell.ui_scale - val).abs() < 0.01;
                                        if ui.selectable_label(active, lbl).clicked() {
                                            shell.ui_scale = val;
                                            ctx.set_zoom_factor(val);
                                        }
                                    }
                                });
                                ui.end_row();

                                ui.label("Docks");
                                ui.horizontal_wrapped(|ui| {
                                    ui.checkbox(&mut shell.show_output, "Show Output dock");
                                    if crate::ui::widgets::btn_small(ui, "Reset all docks").clicked() {
                                        shell.reset_project_docks();
                                        shell.show_output = false;
                                        app.panels.editor.show_scene_dock = true;
                                        app.panels.editor.show_inspector_dock = true;
                                        app.panels.editor.swap_docks = false;
                                        app.panels.editor.float_scene = false;
                                        app.panels.editor.float_inspector = false;
                                    }
                                });
                                ui.end_row();
                            });
                    });

                // -- External Editors --
                egui::Frame::group(ui.style())
                    .fill(theme::BG_PANEL)
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label(egui::RichText::new("External Editors").strong().color(theme::TEXT));
                        ui.label(theme::faint_label("Programs used when opening textures, audio, or 3D models externally."));
                        ui.add_space(2.0);
                        crate::ui::external_editor::settings_ui(ui, &root);
                    });

                // -- Level Editor Defaults --
                egui::Frame::group(ui.style())
                    .fill(theme::BG_PANEL)
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        let ed = &mut app.panels.editor;
                        ui.label(egui::RichText::new("Level Editor").strong().color(theme::TEXT));
                        ui.add_space(2.0);
                        egui::Grid::new("prefs_editor_grid")
                            .num_columns(2)
                            .spacing([14.0, 6.0])
                            .show(ui, |ui| {
                                ui.label("Gizmo snapping");
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut ed.snap, "Snap by default");
                                    ui.add_enabled(
                                        ed.snap,
                                        egui::DragValue::new(&mut ed.snap_step)
                                            .speed(0.05)
                                            .range(0.01..=10.0)
                                            .suffix(" m"),
                                    );
                                });
                                ui.end_row();

                                ui.label("Panel layout");
                                ui.horizontal_wrapped(|ui| {
                                    ui.checkbox(&mut ed.swap_docks, "Swap Scene & Inspector");
                                    ui.checkbox(&mut ed.float_scene, "Float Scene");
                                    ui.checkbox(&mut ed.float_inspector, "Float Inspector");
                                });
                                ui.end_row();
                            });
                    });

                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.label(theme::faint_label("Changes save automatically."));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::ui::widgets::btn(ui, "Close").clicked() {
                            close_clicked = true;
                        }
                    });
                });
            });
        if !open || close_clicked {
            shell.prefs_open = false;
        }
    }
    {
        // viewport preferences survive restarts (editor_prefs.json)
        let path = app.dirs.root.join("editor_prefs.json");
        if !shell.prefs_loaded {
            shell.prefs_loaded = true;
            if let Ok(text) = std::fs::read_to_string(&path) {
                app.panels.editor.apply_prefs(&text);
            }
            shell.saved_prefs = app.panels.editor.prefs_json();
        }
        let now = app.panels.editor.prefs_json();
        if now != shell.saved_prefs {
            let _ = std::fs::write(&path, &now);
            shell.saved_prefs = now;
        }
    }
    app.shell = shell;
}
