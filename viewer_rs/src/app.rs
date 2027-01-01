//! Application shell: sidebar navigation, header search, status bar, boot.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use eframe::egui;
use eframe::egui_glow::CallbackFn;

use crate::data::areas::AreaIndex;
use crate::data::audio::AudioIndex;
use crate::data::code::CodeIndex;
use crate::data::dialogues::DialogueDb;
use crate::data::layouts::LayoutIndex;
use crate::data::models::ModelIndex;
use crate::data::scripts::ScriptIndex;
use crate::data::tables::TableIndex;
use crate::data::textures::TextureIndex;
use crate::render::gpu::GlRenderer;
use crate::theme;
use crate::ui::panels;
use crate::utils::{human_count, Dirs, ImageCache, Pool};

// ---------------------------------------------------------------------------
// data bundle
// ---------------------------------------------------------------------------
pub struct Data {
    pub textures: TextureIndex,
    pub models: ModelIndex,
    pub layouts: LayoutIndex,
    pub scripts: ScriptIndex,
    pub tables: TableIndex,
    pub audio: AudioIndex,
    pub code: CodeIndex,
    pub areas: AreaIndex,
    pub dialogues: DialogueDb,
}

/// One finished index, sent from the boot threads to the UI as soon as it is built.
pub enum BootMsg {
    Textures(TextureIndex),
    Models(ModelIndex),
    Layouts(LayoutIndex),
    Scripts(ScriptIndex),
    Tables(TableIndex),
    Audio(AudioIndex),
    Areas(AreaIndex),
}

/// Indexes built in the background: the six asset families plus map areas.
pub const BOOT_STEPS: usize = 7;

impl Data {
    /// Empty indexes; the UI is usable immediately and each section fills in
    /// as its index arrives (see [`Data::spawn_indexers`]).
    fn empty(dirs: &Dirs) -> Data {
        Data {
            textures: TextureIndex::default(),
            models: ModelIndex::default(),
            layouts: LayoutIndex::default(),
            scripts: ScriptIndex::default(),
            tables: TableIndex::default(),
            audio: AudioIndex::default(),
            // Code is large and only needed when the Code section is opened.
            code: CodeIndex::default(),
            areas: AreaIndex::default(),
            dialogues: DialogueDb::new(dirs.dialogue_db.clone()),
        }
    }

    /// Builds every index on its own thread and streams each one to the UI the
    /// moment it is done. Map areas cross-reference all the others, so they are
    /// built last from the boot thread's own copies.
    ///
    /// If `build/viewer_index_cache.json` is present and still valid, loads all six
    /// asset indexes from that single file instead of walking ~70k files on disk.
    fn spawn_indexers(dirs: Dirs, tx: Sender<BootMsg>) {
        std::thread::Builder::new()
            .name("dqxi-boot".into())
            .spawn(move || {
                let (textures, models, scripts, audio) = if let Some(cached) =
                    crate::data::index_cache::load(&dirs)
                {
                    let crate::data::index_cache::CachedIndexes {
                        textures: tex_items,
                        models: mod_items,
                        layouts: lay_items,
                        scripts: scr_items,
                        tables: tab_items,
                        audio_streams,
                        audio_archives,
                        ..
                    } = cached;
                    std::thread::scope(|s| {
                        let textures = s.spawn(|| {
                            let index = TextureIndex::from_items(tex_items);
                            let _ = tx.send(BootMsg::Textures(index.clone()));
                            index
                        });
                        let models = s.spawn(|| {
                            let index = ModelIndex::from_items(mod_items);
                            let _ = tx.send(BootMsg::Models(index.clone()));
                            index
                        });
                        s.spawn(|| {
                            let index = LayoutIndex::from_items(lay_items);
                            let _ = tx.send(BootMsg::Layouts(index));
                        });
                        let scripts = s.spawn(|| {
                            let index = ScriptIndex::from_cached(&dirs, scr_items);
                            let _ = tx.send(BootMsg::Scripts(index.clone()));
                            index
                        });
                        s.spawn(|| {
                            let index = TableIndex::from_cached(&dirs, tab_items);
                            let _ = tx.send(BootMsg::Tables(index));
                        });
                        let audio = s.spawn(|| {
                            let index = AudioIndex::from_cached(audio_streams, audio_archives);
                            let _ = tx.send(BootMsg::Audio(index.clone()));
                            index
                        });
                        (
                            textures.join().unwrap_or_default(),
                            models.join().unwrap_or_default(),
                            scripts.join().unwrap_or_default(),
                            audio.join().unwrap_or_default(),
                        )
                    })
                } else {
                    let (textures, models, layouts_items, scripts, tables_items, audio) =
                        std::thread::scope(|s| {
                            let textures = s.spawn(|| {
                                let mut index = TextureIndex::default();
                                index.ensure(&dirs);
                                let _ = tx.send(BootMsg::Textures(index.clone()));
                                index
                            });
                            let models = s.spawn(|| {
                                let mut index = ModelIndex::default();
                                index.ensure(&dirs);
                                let _ = tx.send(BootMsg::Models(index.clone()));
                                index
                            });
                            let layouts = s.spawn(|| {
                                let mut index = LayoutIndex::default();
                                index.ensure(&dirs);
                                let items = index.items.clone();
                                let _ = tx.send(BootMsg::Layouts(index));
                                items
                            });
                            let scripts = s.spawn(|| {
                                let mut index = ScriptIndex::default();
                                index.ensure(&dirs);
                                let _ = tx.send(BootMsg::Scripts(index.clone()));
                                index
                            });
                            let tables = s.spawn(|| {
                                let mut index = TableIndex::default();
                                index.ensure(&dirs);
                                let items = index.items.clone();
                                let _ = tx.send(BootMsg::Tables(index));
                                items
                            });
                            let audio = s.spawn(|| {
                                let mut index = AudioIndex::default();
                                index.ensure(&dirs);
                                let _ = tx.send(BootMsg::Audio(index.clone()));
                                index
                            });
                            (
                                textures.join().unwrap_or_default(),
                                models.join().unwrap_or_default(),
                                layouts.join().unwrap_or_default(),
                                scripts.join().unwrap_or_default(),
                                tables.join().unwrap_or_default(),
                                audio.join().unwrap_or_default(),
                            )
                        });
                    // Save the cache on a detached background thread so it adds 0 ms to startup.
                    let cache_dirs = dirs.clone();
                    let tex_items = textures.items.clone();
                    let mod_items = models.items.clone();
                    let scr_items = scripts.items.clone();
                    let aud_streams = audio.streams.clone();
                    let aud_archives = audio.archives.clone();
                    let _ = std::thread::Builder::new()
                        .name("dqxi-index-cache-save".into())
                        .spawn(move || {
                            crate::data::index_cache::save(
                                &cache_dirs,
                                tex_items,
                                mod_items,
                                layouts_items,
                                scr_items,
                                tables_items,
                                aud_streams,
                                aud_archives,
                            );
                        });
                    (textures, models, scripts, audio)
                };
                let mut dialogues = DialogueDb::new(dirs.dialogue_db.clone());
                let mut areas = AreaIndex::default();
                areas.ensure(&dirs, &textures, &scripts, &audio, &models, &mut dialogues);
                let _ = tx.send(BootMsg::Areas(areas));
            })
            .expect("boot thread");
    }

    pub fn summary(&mut self) -> String {
        let mut bits = vec![
            format!("{} textures", human_count(self.textures.items.len())),
            format!("{} models", human_count(self.models.items.len())),
            format!("{} layout files", human_count(self.layouts.items.len())),
            format!("{} scripts", human_count(self.scripts.items.len())),
        ];
        bits.push(format!("{} tables", human_count(self.tables.items.len())));
        bits.push(format!("{} streams", human_count(self.audio.streams.len())));
        bits.push(format!("{} funcs", human_count(self.code.functions.len())));
        if self.dialogues.available() {
            let stats = self.dialogues.stats();
            bits.push(format!("{} dialogues", human_count(stats.sources)));
        }
        bits.push(format!("{} areas", human_count(self.areas.areas.len())));
        bits.join("  \u{b7}  ")
    }
}

// ---------------------------------------------------------------------------
// sections
// ---------------------------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
pub enum Section {
    Overview,
    Search,
    Textures,
    Models,
    Layouts,
    Scripts,
    Items,
    Monsters,
    Quests,
    Recipes,
    Titles,
    Shops,
    Skills,
    Tables,
    Audio,
    Code,
    Dialogues,
    Maps,
    Editor,
    Playtest,
}

pub const SECTIONS: [Section; 20] = [
    Section::Overview,
    Section::Search,
    Section::Textures,
    Section::Models,
    Section::Layouts,
    Section::Scripts,
    Section::Items,
    Section::Monsters,
    Section::Quests,
    Section::Recipes,
    Section::Titles,
    Section::Shops,
    Section::Skills,
    Section::Tables,
    Section::Audio,
    Section::Code,
    Section::Dialogues,
    Section::Maps,
    Section::Editor,
    Section::Playtest,
];

/// Godot-style top-level workspaces; each groups the sections that belong together.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Workspace {
    Home,
    World,
    Assets,
    Data,
    Scripting,
    Play,
}

pub const WORKSPACES: [Workspace; 6] = [
    Workspace::Home,
    Workspace::World,
    Workspace::Assets,
    Workspace::Data,
    Workspace::Scripting,
    Workspace::Play,
];

impl Workspace {
    pub fn title(self) -> &'static str {
        match self {
            Workspace::Home => "Home",
            Workspace::World => "World",
            Workspace::Assets => "Assets",
            Workspace::Data => "Data",
            Workspace::Scripting => "Scripting",
            Workspace::Play => "Play",
        }
    }

    pub fn sections(self) -> &'static [Section] {
        match self {
            Workspace::Home => &[Section::Overview, Section::Search],
            Workspace::World => &[Section::Editor],
            Workspace::Assets => &[Section::Models, Section::Textures, Section::Layouts, Section::Audio],
            Workspace::Data => &[Section::Items, Section::Shops, Section::Skills, Section::Monsters, Section::Quests, Section::Recipes, Section::Titles, Section::Tables],
            Workspace::Scripting => &[Section::Dialogues, Section::Scripts, Section::Code],
            Workspace::Play => &[Section::Playtest],
        }
    }
}

impl Section {
    /// Pages whose edits Ctrl+S writes into the mod.
    pub fn saves(self) -> bool {
        use Section::*;
        matches!(self, Editor | Dialogues | Scripts | Items | Monsters | Quests | Recipes | Titles | Shops | Skills | Tables | Layouts)
    }

    pub fn workspace(self) -> Workspace {
        WORKSPACES
            .iter()
            .copied()
            .find(|w| w.sections().contains(&self))
            .unwrap_or(Workspace::Home)
    }

    pub fn title(self) -> &'static str {
        match self {
            Section::Overview => "Overview",
            Section::Search => "Search",
            Section::Textures => "Textures",
            Section::Models => "Models",
            Section::Layouts => "Layouts",
            Section::Scripts => "Scripts",
            Section::Items => "Items",
            Section::Monsters => "Monsters",
            Section::Quests => "Quests",
            Section::Recipes => "Recipes",
            Section::Titles => "Titles",
            Section::Shops => "Shops",
            Section::Skills => "Skills",
            Section::Tables => "Tables",
            Section::Audio => "Audio",
            Section::Code => "Engine Code",
            Section::Dialogues => "Dialogues",
            Section::Maps => "Maps",
            Section::Editor => "Level Editor",
            Section::Playtest => "Export & Play",
        }
    }

    /// Pages laid out from docked side panels (they draw edge to edge, no outer margin).
    pub fn has_docks(self) -> bool {
        matches!(
            self,
            Section::Editor
                | Section::Textures
                | Section::Models
                | Section::Layouts
                | Section::Scripts
                | Section::Items
                | Section::Monsters
                | Section::Quests
                | Section::Recipes
                | Section::Titles
                | Section::Shops
                | Section::Skills
                | Section::Tables
                | Section::Audio
                | Section::Code
                | Section::Maps
        )
    }

    /// Draws the section's icon as vector shapes centred on `c` (about 14 px).
    /// Painted rather than typed: the egui fonts lack most symbol glyphs, which
    /// rendered as boxes.
    pub fn paint_icon(self, painter: &egui::Painter, c: egui::Pos2, color: egui::Color32) {
        use egui::{pos2, vec2, Rect, Shape, Stroke, StrokeKind};
        let stroke = Stroke::new(1.4, color);
        let r = |x0: f32, y0: f32, x1: f32, y1: f32| Rect::from_min_max(pos2(c.x + x0, c.y + y0), pos2(c.x + x1, c.y + y1));
        let line = |pts: &[(f32, f32)]| {
            Shape::line(pts.iter().map(|(x, y)| pos2(c.x + x, c.y + y)).collect(), stroke)
        };
        match self {
            Section::Overview => {
                for (x, y) in [(-6.0, -6.0), (1.0, -6.0), (-6.0, 1.0), (1.0, 1.0)] {
                    painter.rect_filled(r(x, y, x + 5.0, y + 5.0), 1.0, color);
                }
            }
            Section::Search => {
                painter.circle_stroke(pos2(c.x - 1.5, c.y - 1.5), 4.5, stroke);
                painter.add(line(&[(1.8, 1.8), (6.0, 6.0)]));
            }
            Section::Textures => {
                painter.rect_stroke(r(-6.5, -5.5, 6.5, 5.5), 1.5, stroke, StrokeKind::Inside);
                painter.add(line(&[(-5.0, 4.0), (-1.5, -0.5), (1.0, 2.0), (3.0, 0.0), (5.0, 4.0)]));
                painter.circle_filled(pos2(c.x + 2.5, c.y - 2.5), 1.2, color);
            }
            Section::Models => {
                // isometric cube
                painter.add(line(&[(0.0, -6.5), (6.0, -3.0), (6.0, 3.5), (0.0, 7.0), (-6.0, 3.5), (-6.0, -3.0), (0.0, -6.5)]));
                painter.add(line(&[(-6.0, -3.0), (0.0, 0.5), (6.0, -3.0)]));
                painter.add(line(&[(0.0, 0.5), (0.0, 7.0)]));
            }
            Section::Layouts => {
                painter.rect_stroke(r(-6.5, -6.0, 6.5, 6.0), 1.5, stroke, StrokeKind::Inside);
                painter.rect_filled(r(-4.5, -4.0, 4.5, -1.5), 0.5, color);
                painter.rect_filled(r(-4.5, 0.5, -0.5, 4.0), 0.5, color);
                painter.rect_filled(r(1.0, 0.5, 4.5, 4.0), 0.5, color);
            }
            Section::Scripts => {
                // page with text lines
                painter.add(line(&[(-5.0, -6.5), (2.0, -6.5), (5.0, -3.5), (5.0, 6.5), (-5.0, 6.5), (-5.0, -6.5)]));
                for y in [-2.5, 0.5, 3.5] {
                    painter.add(line(&[(-3.0, y), (3.0, y)]));
                }
            }
            Section::Items => {
                // potion flask / pouch
                painter.add(line(&[(-2.0, -6.0), (2.0, -6.0)]));
                painter.add(line(&[(-1.5, -6.0), (-1.5, -2.5), (-5.5, 2.0), (-4.5, 6.0), (4.5, 6.0), (5.5, 2.0), (1.5, -2.5), (1.5, -6.0)]));
                painter.add(line(&[(-3.5, 2.5), (3.5, 2.5)]));
            }
            Section::Monsters => {
                // smooth rounded slime silhouette with eyes and smile
                painter.add(line(&[
                    (0.0, -6.5),
                    (1.2, -4.0),
                    (3.5, -2.5),
                    (5.6, -0.2),
                    (6.2, 2.2),
                    (5.0, 4.5),
                    (2.5, 5.5),
                    (-2.5, 5.5),
                    (-5.0, 4.5),
                    (-6.2, 2.2),
                    (-5.6, -0.2),
                    (-3.5, -2.5),
                    (-1.2, -4.0),
                    (0.0, -6.5),
                ]));
                painter.circle_filled(pos2(c.x - 2.1, c.y + 0.8), 1.1, color);
                painter.circle_filled(pos2(c.x + 2.1, c.y + 0.8), 1.1, color);
                painter.add(line(&[(-2.0, 3.0), (0.0, 3.8), (2.0, 3.0)]));
            }
            Section::Quests => {
                // scroll / quest mark
                painter.rect_stroke(r(-5.0, -6.0, 5.0, 6.0), 1.5, stroke, StrokeKind::Inside);
                painter.add(line(&[(0.0, -3.5), (0.0, 1.5)]));
                painter.circle_filled(pos2(c.x, c.y + 3.8), 1.1, color);
            }
            Section::Recipes => {
                // forge anvil / hammer
                painter.add(line(&[(-6.0, -1.5), (6.0, -1.5), (4.0, 1.8), (-4.0, 1.8), (-6.0, -1.5)]));
                painter.add(line(&[(-2.5, 1.8), (-4.0, 5.5), (4.0, 5.5), (2.5, 1.8)]));
                painter.add(line(&[(-1.5, -6.0), (2.5, -6.0), (2.5, -3.5), (-1.5, -3.5), (-1.5, -6.0)]));
            }
            Section::Titles => {
                // medal / star ribbon
                painter.circle_stroke(pos2(c.x, c.y - 2.0), 4.2, stroke);
                painter.add(line(&[(-2.2, 2.0), (-3.5, 6.5), (0.0, 4.8), (3.5, 6.5), (2.2, 2.0)]));
            }
            Section::Shops => {
                // market stall: awning over a counter
                painter.add(line(&[(-6.5, -1.5), (-5.0, -6.0), (5.0, -6.0), (6.5, -1.5), (-6.5, -1.5)]));
                painter.add(line(&[(-5.0, -1.5), (-5.0, 6.0), (5.0, 6.0), (5.0, -1.5)]));
                painter.add(line(&[(-5.0, 2.0), (5.0, 2.0)]));
            }
            Section::Skills => {
                // three tiles of a skill panel
                for (x, y) in [(0.0, -3.6), (-3.4, 2.4), (3.4, 2.4)] {
                    let hex: Vec<_> = (0..7).map(|i| (i as f32 * std::f32::consts::FRAC_PI_3).sin_cos()).map(|(s, k)| (x + 3.3 * k, y + 3.3 * s)).collect();
                    painter.add(line(&hex));
                }
            }
            Section::Tables => {
                painter.rect_stroke(r(-6.5, -5.5, 6.5, 5.5), 1.0, stroke, StrokeKind::Inside);
                painter.add(line(&[(-6.5, -1.8), (6.5, -1.8)]));
                painter.add(line(&[(-6.5, 1.8), (6.5, 1.8)]));
                painter.add(line(&[(-1.5, -5.5), (-1.5, 5.5)]));
            }
            Section::Audio => {
                painter.circle_filled(pos2(c.x - 3.5, c.y + 4.0), 2.4, color);
                painter.circle_filled(pos2(c.x + 4.0, c.y + 2.5), 2.4, color);
                painter.add(line(&[(-1.3, 4.0), (-1.3, -5.5), (6.2, -7.0), (6.2, 2.5)]));
            }
            Section::Code => {
                painter.add(line(&[(-2.5, -5.0), (-6.5, 0.0), (-2.5, 5.0)]));
                painter.add(line(&[(2.5, -5.0), (6.5, 0.0), (2.5, 5.0)]));
                painter.add(line(&[(1.0, -6.0), (-1.0, 6.0)]));
            }
            Section::Dialogues => {
                painter.rect_stroke(r(-6.5, -6.0, 6.5, 2.5), 3.0, stroke, StrokeKind::Inside);
                painter.add(Shape::convex_polygon(
                    vec![pos2(c.x - 3.5, c.y + 2.0), pos2(c.x + 0.5, c.y + 2.0), pos2(c.x - 3.5, c.y + 6.5)],
                    color,
                    Stroke::NONE,
                ));
            }
            Section::Maps => {
                // folded map
                painter.add(line(&[(-6.5, -4.5), (-2.0, -6.5), (2.0, -4.5), (6.5, -6.5), (6.5, 4.5), (2.0, 6.5), (-2.0, 4.5), (-6.5, 6.5), (-6.5, -4.5)]));
                painter.add(line(&[(-2.0, -6.5), (-2.0, 4.5)]));
                painter.add(line(&[(2.0, -4.5), (2.0, 6.5)]));
            }
            Section::Editor => {
                // pencil
                let body = [(-4.5, 6.5), (-6.5, 4.5), (3.0, -5.0), (5.0, -3.0)];
                painter.add(Shape::convex_polygon(
                    body.iter().map(|(x, y)| pos2(c.x + x, c.y + y)).collect(),
                    egui::Color32::TRANSPARENT,
                    stroke,
                ));
                painter.add(line(&[(-6.5, 4.5), (-7.0, 7.0), (-4.5, 6.5)]));
                painter.add(line(&[(1.5, -3.5), (3.5, -1.5)]));
                let _ = vec2(0.0, 0.0);
            }
            Section::Playtest => {
                // triangle + launch arrow: export and boot
                painter.add(egui::Shape::convex_polygon(
                    vec![pos2(c.x - 6.0, c.y - 6.5), pos2(c.x - 6.0, c.y + 1.0), pos2(c.x - 0.5, c.y - 2.8)],
                    color,
                    Stroke::NONE,
                ));
                painter.add(line(&[(0.5, 2.5), (6.0, 2.5)]));
                painter.add(line(&[(3.5, 0.0), (6.0, 2.5), (3.5, 5.0)]));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// application
// ---------------------------------------------------------------------------
pub struct ViewerApp {
    pub dirs: Dirs,
    pub pool: Pool,
    pub thumbs: ImageCache,
    pub preview: ImageCache,
    pub layout_tex: ImageCache,
    /// Game font glyph sheets (full size: glyphs are a few pixels each).
    pub font_tex: ImageCache,
    pub data: Option<Box<Data>>,
    pub boot_rx: Receiver<BootMsg>,
    pub boot_step: (usize, &'static str),
    pub boot_error: Option<String>,
    pub panels: panels::Panels,
    pub section: Section,
    pub status: String,
    /// `None` only in tests, which have no window
    gl: Option<Arc<Mutex<GlRenderer>>>,
    pub renderer_error: Option<String>,
    pub focus_search: bool,
    pub tour: crate::ui::tour::Tour,
    /// first-run setup wizard (drawn instead of the editor while open)
    pub setup: crate::ui::setup::Setup,
    pub shell: crate::ui::shell::Shell,
    /// resources opened since the shell last looked (it turns them into document tabs)
    pub opened: Vec<crate::ui::shell::Target>,
    /// closing the window: the unsaved-changes dialog and the wait for running saves
    pub quit: crate::ui::quit::QuitState,
    /// Play waits for the game file or the emulator
    pub no_spot: Option<crate::ui::no_spot::NoSpot>,
    pub shopkeeper: Option<crate::ui::panels::shopkeeper::Dialog>,
    pub play_needs: Option<crate::ui::play_needs::Needs>,
    /// the copy of unsaved edits for after a crash
    pub recovery: crate::ui::recovery::Recovery,
    pub changes: crate::ui::changes::Changes,
    pub forged: crate::ui::forged_items::ForgedItems,
    pub projects: crate::ui::projects::Projects,
    pub shots: Option<crate::shots::Shots>,
    pub updates: crate::updates::Updates,
    pub about_open: bool,
    /// the version whose last update has something to tell about the user's edits
    pub patch_report: Option<String>,
    /// game versions (retail / English patch), see tools/game_version.py
    pub versions: crate::data::versions::GameVersions,
    pub version_job: crate::ui::tool_job::ToolJob,
    /// Title of the progress window while a version switch / import runs and the editor reloads after it.
    pub version_progress: Option<String>,
    /// section navigation history (mouse Back/Forward, Alt+Left/Right)
    pub nav_back: Vec<Section>,
    pub nav_forward: Vec<Section>,
}

impl ViewerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        crate::ui::projects::title(&crate::utils::Dirs::detect().root, &cc.egui_ctx);
        theme::apply(&cc.egui_ctx);
        let dirs = Dirs::detect();
        let setup = crate::ui::setup::Setup::new(&dirs.root);
        let gl = cc
            .gl
            .clone()
            .expect("DQXI Studio needs the glow (OpenGL) backend");
        let renderer = GlRenderer::new(gl).expect("failed to initialise the OpenGL renderer");
        let (tx, boot_rx) = channel();
        Data::spawn_indexers(dirs.clone(), tx);
        if !crate::ui::setup::needed(&dirs.root) {
            let root = dirs.root.clone();
            std::thread::spawn(move || {
                if let Err(e) = dqxi_formats::convert::refresh_models(&root) {
                    eprintln!("could not update older model files: {e}");
                }
            });
        }
        let thumbs = ImageCache::new(Some(176), 700, Some(dirs.thumbs.clone()));
        let section = match std::env::var("DQXI_START_SECTION").unwrap_or_default().as_str() {
            "search" => Section::Search,
            "textures" => Section::Textures,
            "models" => Section::Models,
            "layouts" => Section::Layouts,
            "scripts" => Section::Scripts,
            "items" => Section::Items,
            "monsters" => Section::Monsters,
            "quests" => Section::Quests,
            "recipes" => Section::Recipes,
            "titles" => Section::Titles,
            "shops" => Section::Shops,
            "skills" => Section::Skills,
            "tables" => Section::Tables,
            "audio" => Section::Audio,
            "code" => Section::Code,
            "dialogues" => Section::Dialogues,
            "maps" => Section::Maps,
            "editor" => Section::Editor,
            "playtest" => Section::Playtest,
            _ => Section::Overview,
        };
        let start_query = std::env::var("DQXI_START_QUERY").unwrap_or_default();
        let mut panels = panels::Panels::new();
        if !start_query.is_empty() {
            match section {
                Section::Models => panels.models.request(&start_query),
                Section::Textures => panels.textures.request(&start_query, None),
                Section::Layouts => panels.layouts.request(&start_query),
                Section::Scripts => panels.scripts.request(&start_query),
                Section::Tables => panels.tables.request(&start_query),
                Section::Audio => panels.audio.request(&start_query),
                Section::Code => panels.code.request(&start_query),
                Section::Dialogues => panels.dialogues.request(&start_query, None),
                Section::Maps => panels.maps.request(&start_query),
                Section::Monsters => panels.monsters.request(&start_query),
                Section::Items => panels.items.request(&start_query),
                Section::Editor => panels.editor.request(&dirs.root, &start_query),
                Section::Playtest => {}
                _ => panels.search.request(&start_query),
            }
        }
        Self::with(dirs, boot_rx, setup, thumbs, panels, section, Some(Arc::new(Mutex::new(renderer))))
    }

    /// The app in a project without a window, for tests.
    #[cfg(test)]
    pub fn headless(root: std::path::PathBuf) -> Self {
        let dirs = Dirs::at(root);
        let setup = crate::ui::setup::Setup::new(&dirs.root);
        Self::with(dirs, channel().1, setup, ImageCache::new(None, 1, None), panels::Panels::new(), Section::Overview, None)
    }

    pub fn renderer(&self) -> Arc<Mutex<GlRenderer>> {
        self.gl.clone().expect("the app has a window")
    }

    fn with(dirs: Dirs, boot_rx: Receiver<BootMsg>, setup: crate::ui::setup::Setup, thumbs: ImageCache, panels: panels::Panels, section: Section, gl: Option<Arc<Mutex<GlRenderer>>>) -> Self {
        let root_for_versions = dirs.root.clone();
        let data = Some(Box::new(Data::empty(&dirs)));
        Self {
            thumbs,
            preview: ImageCache::new(None, 8, None),
            layout_tex: ImageCache::new(None, 240, None),
            font_tex: ImageCache::new(None, 8, None),
            dirs,
            pool: Pool::new(6),
            data,
            boot_rx,
            boot_step: (0, "starting"),
            boot_error: None,
            panels,
            section,
            status: "Ready \u{2014} building indexes in the background\u{2026}".into(),
            gl,
            renderer_error: None,
            focus_search: false,
            shell: Default::default(),
            opened: Vec::new(),
            quit: Default::default(),
            no_spot: None,
            shopkeeper: None,
            play_needs: None,
            recovery: Default::default(),
            changes: Default::default(),
            forged: Default::default(),
            projects: Default::default(),
            shots: crate::shots::Shots::new(),
            updates: crate::updates::Updates::new(&root_for_versions),
            about_open: false,
            patch_report: None,
            versions: crate::data::versions::GameVersions::read(&root_for_versions),
            version_job: Default::default(),
            version_progress: None,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            setup,
            tour: crate::ui::tour::Tour {
                step: std::env::var("DQXI_TOUR").ok().filter(|v| v == "1").map(|_| 0),
                ..Default::default()
            },
        }
    }

    pub fn data(&self) -> Option<&Data> {
        self.data.as_deref()
    }

    pub fn data_mut(&mut self) -> Option<&mut Data> {
        self.data.as_mut().map(|d| d.as_mut())
    }

    pub fn poll_boot(&mut self) {
        loop {
            let msg = match self.boot_rx.try_recv() {
                Ok(msg) => msg,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if self.boot_step.0 < BOOT_STEPS && self.boot_error.is_none() {
                        self.boot_error = Some("indexer stopped unexpectedly".into());
                    }
                    break;
                }
            };
            let Some(data) = self.data.as_deref_mut() else { break };
            let label = match msg {
                BootMsg::Textures(index) => {
                    data.textures = index;
                    "textures"
                }
                BootMsg::Models(index) => {
                    data.models = index;
                    "models"
                }
                BootMsg::Layouts(index) => {
                    data.layouts = index;
                    "layouts"
                }
                BootMsg::Scripts(index) => {
                    data.scripts = index;
                    "scripts"
                }
                BootMsg::Tables(index) => {
                    data.tables = index;
                    "tables"
                }
                BootMsg::Audio(index) => {
                    data.audio = index;
                    "audio"
                }
                BootMsg::Areas(index) => {
                    data.areas = index;
                    "map areas"
                }
            };
            self.boot_step = (self.boot_step.0 + 1, label);
            // global search results may now include the new family
            self.panels.search.dirty = true;
            if self.booted() {
                self.status = "Ready".into();
            }
        }
    }

    /// Switches the project to another game version (swaps the files on disk), then reloads.
    pub fn switch_version(&mut self, name: &str) {
        if self.version_job.running() || name == self.versions.active {
            return;
        }
        let label = self.versions.label(name);
        self.status = format!("switching to {label}\u{2026}");
        self.version_progress = Some(format!("Switching to {label}"));
        dqxi_formats::game_version::clear_progress();
        let root = self.dirs.root.clone();
        self.version_job
            .start(&root, &format!("switch to {label}"), "tools.game_version", vec!["use".into(), name.into(), "--set-aside".into()], None);
    }

    /// (Re)imports a patched version, then switches to it: from `file`, else from its patch file or newest release.
    pub fn import_version(&mut self, name: &str, file: Option<&str>) {
        if self.version_job.running() {
            return;
        }
        self.status = format!("importing {}\u{2026} (a few minutes)", self.versions.label(name));
        self.version_progress = Some(format!("Importing {}", self.versions.label(name)));
        dqxi_formats::game_version::clear_progress();
        let root = self.dirs.root.clone();
        self.version_job.start(
            &root,
            &format!("import {name}"),
            "tools.game_version",
            ["import", name, "--use"].into_iter().chain(file.into_iter().flat_map(|f| ["--from", f])).map(String::from).collect(),
            None,
        );
    }

    fn poll_version_job(&mut self) {
        let Some(result) = self.version_job.poll() else { return };
        dqxi_formats::game_version::clear_progress();
        self.versions = crate::data::versions::GameVersions::read(&self.dirs.root);
        if result.ok {
            // the progress window stays open while the editor re-reads everything, then closes by itself
            self.reload_all();
            let label = self.versions.active_label();
            let aside = result.stdout.lines().filter(|l| l.contains("changed by hand, copied to")).count();
            let carried = result.stdout.lines().filter(|l| l.contains("your edits: carried over")).count();
            self.status = match (aside, carried) {
                (0, 0) => format!("Now on {label}"),
                (0, n) => format!("Now on {label}. {n} edited file(s) got the new patch's changes"),
                (n, _) => format!("Now on {label}. {n} file(s) changed outside the editor were copied to versions/<version>/changed_by_hand"),
            };
            if self.version_job.label.starts_with("import") {
                self.patch_report = self.versions.list.iter().find(|v| v.name == self.versions.active && v.report.is_some()).map(|v| v.name.clone());
            }
        } else {
            self.version_progress = None;
            self.status = format!("{} failed: {}", self.version_job.label, result.summary());
        }
    }

    /// Blocking progress window for a version switch / import and the reload after it.
    fn version_progress_ui(&mut self, ctx: &egui::Context) {
        let Some(title) = self.version_progress.clone() else { return };
        if !self.version_job.running() && (self.booted() || self.boot_error.is_some()) {
            self.version_progress = None;
            return;
        }
        let (phase, frac) = if self.version_job.running() {
            match dqxi_formats::game_version::progress() {
                Some((phase, done, total)) if total > 0 => {
                    (format!("{phase}  ({} / {})", done, total), Some(done as f32 / total as f32))
                }
                Some((phase, _, _)) => (phase, None),
                None => ("Starting".to_string(), None),
            }
        } else {
            let (step, _) = self.boot_step;
            (format!("Reloading the editor  ({step} / {BOOT_STEPS})"), Some(step as f32 / BOOT_STEPS as f32))
        };
        let mut open = true;
        crate::ui::window::AppWindow::modal("version_progress", title)
            .width(440.0)
            .closable(false)
            .close_on_esc(false)
            .show(ctx, &mut open, |ui| {
                ui.add_space(4.0);
                ui.label(egui::RichText::new(&phase).color(crate::theme::TEXT));
                ui.add_space(8.0);
                match frac {
                    Some(f) => {
                        ui.add(egui::ProgressBar::new(f).desired_height(8.0));
                    }
                    None => {
                        ui.add(egui::ProgressBar::new(0.0).animate(true).desired_height(8.0));
                    }
                }
                ui.add_space(8.0);
                ui.label(crate::theme::dim_label(
                    "The editor swaps the game files on disk and then reloads. This can take a minute or two.",
                ));
            });
    }

    /// Drops every index and cached view and rebuilds them from disk (after a version switch).
    pub fn reload_all(&mut self) {
        crate::data::index_cache::invalidate(&self.dirs);
        // caches of files in game_assets/ that a version switch rewrote (names, talks, donors, ...)
        crate::data::reload_cell::reset_all();
        crate::ui::panels::editor::reset_item_names();
        crate::ui::panels::editor::level_events::reset_flag_names();
        crate::ui::panels::retail_events::reset_level_cache();
        crate::data::new_ids::reset_cache();
        crate::ui::panels::encounters_ui::reload(&self.dirs.root);
        crate::ui::panels::loot_ui::reload(&self.dirs.root);
        self.changes.look_for_drafts();
        self.versions = crate::data::versions::GameVersions::read(&self.dirs.root);
        let (tx, rx) = channel();
        Data::spawn_indexers(self.dirs.clone(), tx);
        self.boot_rx = rx;
        self.boot_step = (0, "starting");
        self.boot_error = None;
        self.data = Some(Box::new(Data::empty(&self.dirs)));
        // the level in front opens again from the new files once the editor has re-read them
        let open_level = self.panels.editor.open_map().map(str::to_string);
        self.panels = panels::Panels::new();
        if let Some(level) = open_level {
            self.panels.editor.request(&self.dirs.root, &level);
        }
        self.opened.clear();
        self.thumbs = ImageCache::new(Some(176), 700, Some(self.dirs.thumbs.clone()));
        self.preview = ImageCache::new(None, 8, None);
        self.layout_tex = ImageCache::new(None, 240, None);
        self.font_tex = ImageCache::new(None, 8, None);
    }

    /// True once every background index has arrived.
    pub fn booted(&self) -> bool {
        self.boot_step.0 >= BOOT_STEPS
    }

    fn boot_label(&mut self) -> String {
        if let Some(err) = &self.boot_error {
            return format!("indexing failed: {err}");
        }
        if self.booted()
            && let Some(data) = self.data.as_deref_mut() {
                return data.summary();
            }
        let (step, label) = self.boot_step;
        if step == 0 {
            return format!("indexing\u{2026}  (0 / {BOOT_STEPS})");
        }
        format!("indexed {label}\u{2026}  ({step} / {BOOT_STEPS})")
    }

    // -- navigation ------------------------------------------------------
    pub fn set_section(&mut self, section: Section) {
        if self.section != section {
            if self.nav_back.last() != Some(&self.section) {
                self.nav_back.push(self.section);
                if self.nav_back.len() > 64 {
                    self.nav_back.remove(0);
                }
            }
            self.nav_forward.clear();
            self.section = section;
        }
    }

    pub fn nav_go_back(&mut self) -> bool {
        if let Some(prev) = self.nav_back.pop() {
            self.nav_forward.push(self.section);
            self.section = prev;
            true
        } else {
            false
        }
    }

    pub fn nav_go_forward(&mut self) -> bool {
        if let Some(next) = self.nav_forward.pop() {
            self.nav_back.push(self.section);
            self.section = next;
            true
        } else {
            false
        }
    }

    pub fn go(&mut self, section: Section) {
        self.set_section(section);
    }

    pub fn open_textures(&mut self, query: &str, pack: Option<&str>) {
        self.panels.textures.request(query, pack);
        self.set_section(Section::Textures);
    }

    pub fn open_model(&mut self, name: &str) {
        self.panels.models.request(name);
        self.set_section(Section::Models);
    }

    pub fn open_layout(&mut self, query: &str) {
        self.panels.layouts.request(query);
        self.set_section(Section::Layouts);
    }

    pub fn open_scripts(&mut self, query: &str) {
        self.panels.scripts.request(query);
        self.set_section(Section::Scripts);
    }

    pub fn open_script_at(&mut self, area: &str, line: usize, symbol: &str) {
        self.panels.scripts.open_at(area, line, symbol);
        self.set_section(Section::Scripts);
    }

    pub fn open_tables(&mut self, query: &str) {
        self.panels.tables.request(query);
        self.set_section(Section::Tables);
    }

    pub fn open_monster(&mut self, row: usize) {
        self.panels.monsters.request(&row.to_string());
        self.set_section(Section::Monsters);
    }

    pub fn open_audio(&mut self, query: &str) {
        self.panels.audio.request(query);
        self.set_section(Section::Audio);
    }

    pub fn open_code(&mut self, query: &str) {
        self.panels.code.request(query);
        self.set_section(Section::Code);
    }

    /// The function at this address with the instructions the mod gives it.
    pub fn open_code_as_changed(&mut self, address: u32) {
        self.open_code(&format!("0x{address:08X}"));
        self.panels.code.show_assembly();
    }

    pub fn open_dialogues(&mut self, query: &str, file: Option<&str>) {
        self.panels.dialogues.request(query, file);
        self.set_section(Section::Dialogues);
    }

    pub fn open_area(&mut self, area: &str) {
        // The old Maps browser is gone from the UI; a global search for the area code lists the
        // same textures, models, scripts, dialogues and audio with a jump button on each.
        self.open_search(area);
    }

    pub fn open_search(&mut self, query: &str) {
        self.panels.search.request(query);
        self.set_section(Section::Search);
    }

    // -- shell helpers -----------------------------------------------------
    pub fn boot_label_pub(&mut self) -> String {
        self.boot_label()
    }

    pub fn boot_progress(&self) -> f32 {
        self.boot_step.0.min(BOOT_STEPS) as f32 / BOOT_STEPS as f32
    }

    /// Next / previous section in workspace order (Ctrl+Tab).
    pub fn cycle_section(&mut self, forward: bool) {
        let all: Vec<Section> = WORKSPACES.iter().flat_map(|w| w.sections().iter().copied()).collect();
        let at = all.iter().position(|s| *s == self.section).unwrap_or(0);
        let to = if forward { (at + 1) % all.len() } else { (at + all.len() - 1) % all.len() };
        self.go(all[to]);
    }

    pub fn status_bar_ui(&mut self, ui: &mut egui::Ui, shell: &mut crate::ui::shell::Shell) {
        ui.horizontal(|ui| {
            ui.label(theme::dim_label(self.status.clone()));
            if let Some(s) = self.panels.code.prepare.status() {
                ui.label(theme::accent(s));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let unsaved = self.unsaved();
                if !unsaved.is_empty() {
                    let lbl = format!("\u{25cf} {} unsaved", unsaved.len());
                    let btn = crate::ui::widgets::button(
                        ui,
                        crate::ui::widgets::BtnKind::Tinted,
                        &lbl,
                        None,
                        None,
                        false,
                        true,
                        true,
                    );
                    let id = egui::Id::unique("unsaved_list");
                    #[cfg(debug_assertions)]
                    if ui.ctx().data(|d| d.get_temp::<String>(egui::Id::unique("shot_menu"))).as_deref() == Some("unsaved") {
                        egui::Popup::open_id(ui.ctx(), id);
                    }
                    let btn = if egui::Popup::is_id_open(ui.ctx(), id) { btn } else { btn.on_hover_text("Show what is not saved") };
                    let mut save = false;
                    egui::Popup::menu(&btn).id(id).gap(4.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                        ui.set_width(380.0);
                        ui.label(theme::dim_label("Not saved yet"));
                        for line in &unsaved {
                            ui.add(egui::Label::new(egui::RichText::new(line).color(theme::TEXT)).wrap());
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.add(theme::filled_button("Save everything", theme::ACCENT)).on_hover_text("Ctrl+Shift+S").clicked() {
                                save = true;
                                ui.close();
                            }
                        });
                    });
                    if save {
                        self.save_all();
                    }
                }
                let output_lbl = if shell.show_output { "Output (hide)" } else { "Output" };
                if crate::ui::widgets::button(
                    ui,
                    crate::ui::widgets::BtnKind::Secondary,
                    output_lbl,
                    None,
                    None,
                    false,
                    true,
                    true,
                )
                .on_hover_text("Toggle Output dock (Ctrl+J)")
                .clicked()
                {
                    shell.show_output = !shell.show_output;
                }
                let right = if self.section == Section::Search {
                    self.panels.search.summary()
                } else if self.data.is_some() {
                    self.section_detail()
                } else {
                    String::new()
                };
                if !right.is_empty() {
                    ui.label(egui::RichText::new(right).color(theme::TEXT_DIM).size(12.0));
                }
            });
        });
    }

    fn section_detail(&mut self) -> String {
        if self.section == Section::Playtest {
            return self.panels.playtest.summary();
        }
        if self.section == Section::Editor {
            return format!("{} levels", human_count(self.panels.editor.map_count()));
        }
        let Some(data) = self.data.as_deref_mut() else {
            return String::new();
        };
        match self.section {
            Section::Textures => format!("{} textures", human_count(data.textures.items.len())),
            Section::Models => format!(
                "{} models \u{b7} {} categories",
                human_count(data.models.items.len()),
                data.models.categories().len()
            ),
            Section::Layouts => format!("{} files", human_count(data.layouts.items.len())),
            Section::Scripts => format!("{} packs", human_count(data.scripts.items.len())),
            Section::Tables => format!("{} tables", human_count(data.tables.items.len())),
            Section::Audio => format!("{} streams", human_count(data.audio.streams.len())),
            Section::Code => format!("{} functions", human_count(data.code.functions.len())),
            Section::Dialogues => format!("{} entries", human_count(data.dialogues.stats().sources)),
            Section::Maps => format!("{} areas", human_count(data.areas.areas.len())),
            Section::Editor => format!("{} levels", human_count(data.areas.areas.len())),
            _ => String::new(),
        }
    }
}

impl eframe::App for ViewerApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(s) = self.shots.as_mut() {
            raw.events.extend(s.next_input());
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_boot();
        self.poll_version_job();
        self.version_progress_ui(&ctx);
        if self.updates.poll(&ctx) && !self.version_job.running() {
            self.versions = crate::data::versions::GameVersions::read(&self.dirs.root);
            self.updates.offer_patch(&self.versions);
        }
        if !self.setup.busy() && self.version_progress.is_none() {
            crate::ui::about::show(self, &ctx);
        }
        if (!self.booted() && self.boot_error.is_none()) || self.version_job.running() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if self.thumbs.poll(&ctx) | self.preview.poll(&ctx) | self.layout_tex.poll(&ctx) | self.font_tex.poll(&ctx) {
            // new images arrived; a repaint is already queued
        }

        // a fresh clone has no game data: the setup wizard takes the whole window until it closes
        if self.setup.open {
            if !self.setup.show(ui) {
                if std::mem::take(&mut self.setup.reload) {
                    self.reload_all();
                }
                if std::mem::take(&mut self.setup.prepare_c) {
                    self.panels.code.prepare.wanted = true;
                }
                if std::mem::take(&mut self.setup.tour) {
                    self.tour.start();
                }
            }
            crate::shots::tick(self, &ctx);
            return;
        }

        crate::ui::projects::show(self, &ctx);
        crate::ui::quit::show(self, &ctx);
        crate::ui::play_needs::show(self, &ctx);
        crate::ui::no_spot::show(self, &ctx);
        crate::ui::panels::shopkeeper::show(self, &ctx);
        if !self.version_job.running() {
            crate::ui::recovery::tick(self, &ctx);
            crate::ui::changes::tick(self, &ctx);
            crate::ui::forged_items::show(self, &ctx);
            crate::shots::tick(self, &ctx);
            match self.panels.playtest.poll(&ctx) {
                Some(Ok(text)) => self.status = text,
                Some(Err(text)) => {
                    self.status = text;
                    self.go(Section::Playtest);
                }
                None => {}
            }
        }

        // shortcuts (disabled while the quit confirmation modal is open)
        if !self.quit.open() {
            if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F)) {
                self.focus_search = true;
            }
            if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
                self.panels.refresh(self.section);
            }
            {
                let (next, prev) = ctx.input(|i| {
                    let ctrl = i.modifiers.command;
                    (
                        ctrl && !i.modifiers.shift && (i.key_pressed(egui::Key::Tab) || i.key_pressed(egui::Key::PageDown)),
                        ctrl && (i.key_pressed(egui::Key::PageUp) || (i.modifiers.shift && i.key_pressed(egui::Key::Tab))),
                    )
                });
                if next || prev {
                    self.cycle_section(next);
                }
            }
            for (index, section) in SECTIONS.iter().enumerate() {
                let key = match index {
                    0 => egui::Key::Num1,
                    1 => egui::Key::Num2,
                    2 => egui::Key::Num3,
                    3 => egui::Key::Num4,
                    4 => egui::Key::Num5,
                    5 => egui::Key::Num6,
                    6 => egui::Key::Num7,
                    7 => egui::Key::Num8,
                    8 => egui::Key::Num9,
                    _ => continue,
                };
                if ctx.input(|i| i.modifiers.command && i.key_pressed(key)) {
                    self.go(*section);
                }
            }
        }

        crate::ui::shell::show(self, ui);

        // Pages built from docks (side lists, inspectors, viewports) fill the area edge to edge;
        // their docks bring their own padding, and an outer margin leaves a stray frame around them.
        let margin = if self.section.has_docks() { 0 } else { 8 };
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::same(margin)))
            .show(ui, |ui| {
                self.central(ui);
            });
        // Global mouse Back/Forward (and Alt+Left/Right) across sections when the active panel did not consume it
        let nav_consumed = ctx.data_mut(|d| {
            let id = egui::Id::NULL.with("code_view_nav_consumed");
            let v: bool = d.get_temp(id).unwrap_or(false);
            d.insert_temp(id, false);
            v
        });
        if !self.quit.open() && !nav_consumed {
            let text_focus = ctx.egui_wants_keyboard_input();
            let (nav_back, nav_fwd) = ctx.input(|i| {
                (
                    i.pointer.button_pressed(egui::PointerButton::Extra1)
                        || (!text_focus && i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft)),
                    i.pointer.button_pressed(egui::PointerButton::Extra2)
                        || (!text_focus && i.modifiers.alt && i.key_pressed(egui::Key::ArrowRight)),
                )
            });
            if nav_back {
                self.nav_go_back();
            } else if nav_fwd {
                self.nav_go_forward();
            }
        }
        self.tour.show(&ctx, &mut self.section);
        panels::code_prepare::tick(self, &ctx);

        if let Some(renderer) = self.renderer().lock().ok().and_then(|r| r.error.clone()) {
            self.renderer_error = Some(renderer);
        }
        if self.thumbs.is_pending() {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
    }
}

impl ViewerApp {
    fn central(&mut self, ui: &mut egui::Ui) {
        match self.section {
            Section::Overview => panels::overview::show(self, ui),
            Section::Search => panels::search::show(self, ui),
            Section::Textures => panels::textures::show(self, ui),
            Section::Models => panels::models::show(self, ui),
            Section::Layouts => panels::layouts::show(self, ui),
            Section::Scripts => panels::scripts::show(self, ui),
            Section::Items => panels::items::show(self, ui),
            Section::Monsters => panels::monsters::show(self, ui),
            Section::Quests => panels::quests::show(self, ui),
            Section::Recipes => panels::recipes::show(self, ui),
            Section::Titles => panels::titles::show(self, ui),
            Section::Shops => panels::shops::show(self, ui),
            Section::Skills => panels::skills::show(self, ui),
            Section::Tables => panels::tables::show(self, ui),
            Section::Audio => panels::audio::show(self, ui),
            Section::Code => panels::code::show(self, ui),
            Section::Dialogues => panels::dialogues::show(self, ui),
            Section::Maps => panels::maps::show(self, ui),
            Section::Editor => panels::editor::show(self, ui),
            Section::Playtest => panels::playtest::show(self, ui),
        }
    }
}

/// Helper used by panels that draw a GPU viewport, with an optional animated
/// vertex set (a nonzero serial plus a full GPU vertex array) drawn in place of
/// the uploaded vertices.
pub fn paint_mesh_viewport_posed(
    ui: &mut egui::Ui,
    renderer: Arc<Mutex<GlRenderer>>,
    camera: &crate::render::camera::Camera,
    opts: crate::render::gpu::RenderOptions,
    mesh: Option<(u64, Arc<crate::render::mesh::Mesh>)>,
    pose: Option<crate::data::rig::PoseFrame>,
) -> egui::Response {
    paint_mesh_viewport_scene(ui, renderer, camera, opts, mesh, pose, None, true)
}

/// Models to draw besides the main mesh: new ones to upload, and this frame's placements,
/// plus animated material/visibility/skeletal overrides for the map and placed models.
#[derive(Default)]
pub struct Instances {
    pub uploads: Vec<(String, Arc<crate::render::mesh::Mesh>)>,
    pub draws: Vec<(String, [f32; 16])>,
    /// animated vertex sets for uploaded models: (key, serial, vertices)
    pub poses: Vec<(String, u64, Arc<Vec<f32>>)>,
    /// animated material overrides for the main 3D map mesh
    pub map_mats: Option<std::collections::HashMap<(String, String), crate::render::gpu::MatAnimOverride>>,
    /// animated visibility overrides for the main 3D map mesh
    pub map_vis: Option<std::collections::HashMap<String, bool>>,
    /// animated skeletal vertices for the main 3D map mesh (when the map BCH has skeletal_anims)
    pub map_pose: Option<(u64, Arc<Vec<f32>>)>,
    /// animated material overrides for placed 3D props/gimmicks
    pub model_mats: std::collections::HashMap<String, std::collections::HashMap<(String, String), crate::render::gpu::MatAnimOverride>>,
    /// animated visibility overrides for placed 3D props/gimmicks
    pub model_vis: std::collections::HashMap<String, std::collections::HashMap<String, bool>>,
    /// collision wireframe for the GPU overlay: (content key, `OVERLAY_STRIDE` floats per vertex)
    pub overlay: Option<(u64, Arc<Vec<f32>>)>,
}

pub fn paint_mesh_viewport_scene(
    ui: &mut egui::Ui,
    renderer: Arc<Mutex<GlRenderer>>,
    camera: &crate::render::camera::Camera,
    opts: crate::render::gpu::RenderOptions,
    mesh: Option<(u64, Arc<crate::render::mesh::Mesh>)>,
    pose: Option<crate::data::rig::PoseFrame>,
    instances: Option<Instances>,
    keep_clear_texels: bool,
) -> egui::Response {
    let size = ui.available_size();
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    let camera = *camera;
    ui.painter().add(egui::PaintCallback {
        rect,
        callback: Arc::new(CallbackFn::new(move |info, _painter| {
            let vp = info.viewport_in_pixels();
            let Ok(mut r) = renderer.lock() else { return };
            // the mesh is offered every frame; the renderer uploads it once, on a
            // frame that is actually painted (UI passes and paints are not 1:1)
            if let Some((id, mesh)) = &mesh {
                if *id != r.uploaded_id {
                    r.keep_clear_texels = keep_clear_texels;
                    match r.upload(*id, mesh) {
                        Ok(()) => r.error = None,
                        Err(e) => r.error = Some(e),
                    }
                }
            } else if r.uploaded_id != 0 {
                // unload the previous panel's mesh when switching to a view with no mesh loaded yet
                r.clear_mesh();
            }
            if let Some(inst) = &instances {
                for (key, m) in &inst.uploads {
                    if !r.has_model(key) {
                        if let Err(e) = r.upload_model(key, m) {
                            eprintln!("upload_model {key}: {e}");
                        }
                        if std::env::var("DQXI_DEBUG_MODELS").is_ok() {
                            eprintln!("uploaded {key}: {} verts floats, {} idx, {} groups", m.vertices.len(), m.indices.len(), m.groups.len());
                        }
                    }
                }
                if std::env::var("DQXI_DEBUG_MODELS").is_ok() && !inst.draws.is_empty() {
                    eprintln!("draws {} first {:?}", inst.draws.len(), inst.draws[0].1);
                }
                for (key, serial, vertices) in &inst.poses {
                    r.update_model_vertices(key, *serial, vertices);
                }
                r.set_overlay(inst.overlay.as_ref().map(|(k, v)| (*k, v.as_slice())));
                r.set_instances(inst.draws.clone());
                r.set_mat_overrides(inst.map_mats.as_ref());
                r.set_model_anim_overrides(inst.model_mats.clone(), inst.model_vis.clone());
            } else {
                // the renderer is shared by every 3D view: a view without placed models
                // (Models, Maps) must not draw the level editor's last actors
                r.set_instances(Vec::new());
                r.set_overlay(None);
                r.set_mat_overrides(None);
                r.set_model_anim_overrides(Default::default(), Default::default());
            }
            if let Some(p) = &pose {
                if p.serial != r.pose_serial {
                    r.update_vertices(p.serial, &p.vertices);
                }
                r.set_vis_overrides(Some(&p.vis));
            } else if let Some(inst) = &instances {
                if let Some((serial, verts)) = &inst.map_pose {
                    if *serial != r.pose_serial {
                        r.update_vertices(*serial, verts);
                    }
                } else if r.pose_serial != 0
                    && let Some((_, m)) = &mesh
                {
                    r.update_vertices(0, &m.vertices);
                }
                r.set_vis_overrides(inst.map_vis.as_ref());
            } else {
                r.set_vis_overrides(None);
            }
            r.paint([vp.left_px, vp.from_bottom_px, vp.width_px, vp.height_px], &camera, &opts);
        })),
    });
    response
}

#[cfg(test)]
mod boot_bench {
    use super::*;
    use std::time::Instant;

    #[test]
    #[ignore]
    fn bench_boot_indexers() {
        let dirs = Dirs::detect();
        let cache = crate::data::index_cache::cache_path(&dirs);
        let _ = std::fs::remove_file(&cache);

        let run_once = |label: &str| {
            let t_all = Instant::now();
            let (tx, rx) = channel();
            Data::spawn_indexers(dirs.clone(), tx);
            let mut counts = [0usize; 7];
            for _ in 0..BOOT_STEPS {
                let msg = rx.recv().expect("boot msg");
                let dt = t_all.elapsed().as_secs_f64() * 1000.0;
                match msg {
                    BootMsg::Textures(i) => { counts[0] = i.items.len(); println!("[{label}] textures: {:>7.1} ms  ({} items)", dt, counts[0]); }
                    BootMsg::Models(i)   => { counts[1] = i.items.len(); println!("[{label}] models:   {:>7.1} ms  ({} items)", dt, counts[1]); }
                    BootMsg::Layouts(i)  => { counts[2] = i.items.len(); println!("[{label}] layouts:  {:>7.1} ms  ({} items)", dt, counts[2]); }
                    BootMsg::Scripts(i)  => { counts[3] = i.items.len(); println!("[{label}] scripts:  {:>7.1} ms  ({} items)", dt, counts[3]); }
                    BootMsg::Tables(i)   => { counts[4] = i.items.len(); println!("[{label}] tables:   {:>7.1} ms  ({} items)", dt, counts[4]); }
                    BootMsg::Audio(i)    => { counts[5] = i.streams.len(); println!("[{label}] audio:    {:>7.1} ms  ({} streams, {} archives)", dt, counts[5], i.archives.len()); }
                    BootMsg::Areas(i)    => { counts[6] = i.areas.len(); println!("[{label}] areas:    {:>7.1} ms  ({} areas)", dt, counts[6]); }
                }
            }
            println!("[{label}] TOTAL:    {:>7.1} ms", t_all.elapsed().as_secs_f64() * 1000.0);
            counts
        };

        let c1 = run_once("uncached");
        // wait briefly for background cache save thread to finish
        for _ in 0..100 {
            if cache.is_file() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(cache.is_file(), "cache file should have been written");
        let cache_kb = std::fs::metadata(&cache).map(|m| m.len() / 1024).unwrap_or(0);
        println!("cache size: {} KB", cache_kb);
        let c2 = run_once("cached");
        assert_eq!(c1, c2, "cached counts must match uncached counts");
    }
}



