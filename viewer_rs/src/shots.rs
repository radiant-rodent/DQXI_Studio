//! Debug builds only: pictures of the app without showing it. `DQXI_SHOTS=<folder>` starts the window off the screen and
//! without focus, goes through `DQXI_SHOT_STEPS` (`now;close;changes;code[=<address>];script=<pack>/<part>;share;add=<mod>;pieces;save;open=<level>;select=<n>;2d;page=<name>;shop=<row>/<act>;keeper;keeper=go;lines;item=<row>;sell=<item>;own;board=<who>/<tile|levels>;skillpick;skilltest;skillfight;skillmoment;levels=<who>;newrecipe[=book];newmonster[=delete];importmodel=<file>;backdrops=<filter>;newquest;newtitle;newitem;newlevel[=over];menu=<id>;play;tap=<x>/<y>;type=<text>;drag=<x>/<y>/<x>/<y>;key=<with Ctrl>;wheel=<x>/<y>/<dy>`; the last five are real mouse and keyboard events, `tap=<x>/<y>/now` does not wait for the work to end, and what stands behind a `|` is for the app the folder window starts), saves a picture after each and
//! quits.

use dqxi_formats::paths::Shown;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use eframe::egui;

use crate::app::ViewerApp;

pub fn folder() -> Option<PathBuf> {
    std::env::var_os("DQXI_SHOTS").map(PathBuf::from).filter(|_| cfg!(debug_assertions))
}

pub struct Shots {
    dir: PathBuf,
    steps: Vec<String>,
    at: usize,
    begun: bool,
    /// frames without work since the step began
    calm: u32,
    since: Option<std::time::Instant>,
    /// mouse and keyboard, one entry for each frame
    input: std::collections::VecDeque<Vec<egui::Event>>,
    picture: Arc<Mutex<Option<Arc<egui::ColorImage>>>>,
}

impl Shots {
    pub fn new() -> Option<Shots> {
        let steps = std::env::var("DQXI_SHOT_STEPS").unwrap_or_else(|_| "now".into());
        Some(Shots { dir: folder()?, steps: steps.split('|').next().unwrap_or_default().split(';').map(str::to_string).collect(), at: 0, begun: false, calm: 0, since: None, input: Default::default(), picture: Default::default() })
    }

    pub fn next_input(&mut self) -> Vec<egui::Event> {
        self.input.pop_front().unwrap_or_default()
    }
}

/// "120/340" in points of the picture.
fn point(at: &str) -> egui::Pos2 {
    let mut n = at.split('/').map(|n| n.parse().unwrap_or(0.0));
    egui::pos2(n.next().unwrap_or(0.0), n.next().unwrap_or(0.0))
}

impl Shots {
    /// Saves the picture that is due; the step to do now, if it is time for one. `None` as well when all are done.
    fn advance(&mut self, ctx: &egui::Context, busy: bool) -> Option<String> {
        ctx.request_repaint();
        let picture = self.picture.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(p) = picture {
            let path = self.dir.join(format!("{:02}.png", self.at));
            let _ = std::fs::create_dir_all(&self.dir);
            if let Err(e) = image::save_buffer(&path, p.as_raw(), p.width() as u32, p.height() as u32, image::ColorType::Rgba8) {
                eprintln!("{}: {e}", path.shown());
            }
            (self.at, self.begun, self.calm, self.since) = (self.at + 1, false, 0, None);
        }
        let Some(step) = self.steps.get(self.at).cloned() else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return None;
        };
        self.calm = if busy { 0 } else { self.calm + 1 };
        if !self.begun && self.calm > 20 {
            (self.begun, self.calm) = (true, 0);
            match step.split_once('=').unwrap_or((&step, "")) {
                ("tap", at) => {
                    let pos = point(at);
                    let press = |pressed| vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }];
                    self.input.extend([vec![egui::Event::PointerMoved(pos)], vec![], press(true), press(false)]);
                    // "tap=1/2/now": a picture in the middle of the work this starts
                    self.since = at.ends_with("/now").then(std::time::Instant::now);
                }
                ("wheel", at) => {
                    let dy = at.rsplit('/').next().and_then(|n| n.parse().ok()).unwrap_or(-300.0);
                    self.input.extend([
                        vec![egui::Event::PointerMoved(point(at))],
                        vec![],
                        vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, dy), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Default::default() }],
                    ]);
                }
                // "drag=<x>/<y>/<x>/<y>"
                ("drag", at) => {
                    let (from, to) = (point(at), point(at.splitn(3, '/').nth(2).unwrap_or("")));
                    let press = |pos, pressed| vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }];
                    self.input.extend([vec![egui::Event::PointerMoved(from)], vec![], press(from, true)]);
                    self.input.extend((1..=6).map(|k| vec![egui::Event::PointerMoved(from + (to - from) * (k as f32 / 6.0))]));
                    self.input.extend([vec![], press(to, false)]);
                }
                // with Ctrl: "key=Z"
                ("key", name) => {
                    if let Some(key) = egui::Key::from_name(name) {
                        let press = |pressed| vec![egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::COMMAND }];
                        self.input.extend([press(true), press(false)]);
                    }
                }
                // in place of what the field holds
                ("type", text) => {
                    let all = |pressed| egui::Event::Key { key: egui::Key::A, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::COMMAND };
                    self.input.extend([vec![all(true), all(false)], vec![egui::Event::Text(text.to_string())]]);
                }
                _ => return Some(step),
            }
        } else if self.begun && self.since.is_some_and(|t| t.elapsed().as_secs() >= 8) {
            self.since = None;
            self.photo(ctx);
        } else if self.begun && self.calm == 20 {
            self.photo(ctx);
        }
        None
    }

    fn photo(&self, ctx: &egui::Context) {
        let to = self.picture.clone();
        ctx.request_screenshot(move |p| *to.lock().unwrap_or_else(|e| e.into_inner()) = Some(p));
    }
}

/// The window that asks for the project folder only knows the mouse and the keyboard.
pub fn tick_folder(shots: &mut Option<Shots>, ctx: &egui::Context) {
    if let Some(s) = shots {
        s.advance(ctx, false);
    }
}

/// The app that starts after that window goes on with what stands behind "|".
pub fn hand_on(cmd: &mut std::process::Command) {
    if let Some(dir) = folder() {
        let steps = std::env::var("DQXI_SHOT_STEPS").unwrap_or_default();
        cmd.env("DQXI_SHOT_STEPS", steps.split_once('|').map_or("now", |s| s.1)).env("DQXI_SHOTS", dir.join("next"));
    }
}

pub fn tick(app: &mut ViewerApp, ctx: &egui::Context) {
    let Some(mut s) = app.shots.take() else { return };
    let busy = if app.setup.open { app.setup.busy() } else { !app.booted() || app.changes.busy() || app.changes.code.busy() || app.changes.code.making_c() || app.changes.merge.making_c() || app.panels.code.finding() || app.panels.code.prepare.running() || app.saving() || app.projects.making() || app.panels.editor.opening() || app.making_shopkeeper() || app.panels.playtest.running() };
    if let Some(step) = s.advance(ctx, busy) {
        let real_input = ["tap=", "type=", "wheel=", "drag=", "key=", "pieces"].iter().any(|s| step.starts_with(s));
        app.changes.close_windows(step != "now" && !real_input);
        match step.split_once('=').unwrap_or((&step, "")) {
            ("pieces", _) => app.changes.merge.details = true,
            ("changes", search) => {
                app.show_changes();
                app.changes.search = search.to_string();
            }
            // "code", or "code=0x00102EF8"; "script=script/x.pack/y.cnut"
            ("code", at) => {
                let root = app.dirs.root.clone();
                let at = u32::from_str_radix(at.trim_start_matches("0x"), 16).ok();
                app.changes.code.show(&root, crate::ui::code_changes::Of::Program(at));
            }
            ("script", at) => {
                let root = app.dirs.root.clone();
                let (file, part) = at.rsplit_once('/').unwrap_or((at, ""));
                app.changes.code.show(&root, crate::ui::code_changes::Of::Script(file.into(), part.into()));
            }
            // "engine=0x00104DC0", then "usages=name", "find=text" in the C, or "prepare"
            ("engine", at) => app.open_code(at),
            ("usages" | "find" | "prepare", text) => app.panels.code.shot(&step, text),
            ("begin", _) => crate::ui::panels::code_prepare::begin(app),
            ("share", _) => app.share_mod(),
            ("projects", name) => {
                app.show_projects();
                app.projects.name = name.to_string();
                app.projects.adding = !name.is_empty();
            }
            ("create", _) => app.create_project(),
            ("add", path) => {
                app.add_mod();
                let root = app.dirs.root.clone();
                if !path.is_empty() {
                    app.changes.compare(&root, std::path::Path::new(path));
                }
            }
            ("save", _) => app.save_all(),
            ("menu", id) => _ = ctx.data_mut(|d| d.insert_temp(egui::Id::unique("shot_menu"), id.to_string())),
            ("open", level) => {
                app.go(crate::app::Section::Editor);
                app.panels.editor.request(&app.dirs.root.clone(), level);
            }
            ("select", n) => app.panels.editor.select_object(n.parse().ok()),
            ("2d", _) => app.panels.editor.view2d.on = true,
            ("page", name) => app.go(crate::app::SECTIONS.into_iter().find(|s| s.title() == name).unwrap_or(crate::app::Section::Playtest)),
            ("shop", at) => {
                use crate::ui::panels::shops::Act;
                let (row, act) = at.split_once('/').unwrap_or((at, "1"));
                app.panels.shops.open(row.parse().unwrap_or(0), [Act::One, Act::Two, Act::Three][act.parse::<usize>().unwrap_or(1).clamp(1, 3) - 1]);
                app.go(crate::app::Section::Shops);
            }
            // on the shop in front: one more item, for 1 G; goods of its own for the act in front
            ("sell", item) => app.panels.shops.shot_sell(item.parse().unwrap_or(0)),
            ("own", _) => app.panels.shops.shot_own(),
            ("item", row) => {
                app.panels.items.request(row);
                app.go(crate::app::Section::Items);
            }
            ("play", _) => app.play_here(),
            ("room", _) => {
                app.level_cannot_play();
                app.use_fitting_room();
            }
            ("spawn", _) => app.add_spawn_point(),
            // the picked character: the window for its shop, then its button
            ("keeper", "") => app.shot_keeper(),
            ("keeper", "2d") => app.shot_twin(),
            ("keeper", _) => app.start_shopkeeper(),
            // own lines for the shop in front
            ("lines", _) => app.panels.shops.shot_lines(),
            // "board=1/12": the character and the tile; "board=1/levels"
            ("board", at) => {
                let (who, tile) = at.split_once('/').unwrap_or((at, "1"));
                app.panels.skills.open(who.parse().unwrap_or(0), tile.parse().unwrap_or(1));
                if tile == "levels" {
                    app.panels.skills.view.tab = crate::ui::panels::skills_view::Tab::Levels;
                }
                app.go(crate::app::Section::Skills);
            }
            ("skillpick", _) => app.panels.skills.shot_pick(),
            ("skillfight", _) => app.panels.skills.shot_fight(),
            ("levels", who) => {
                app.go(crate::app::Section::Skills);
                app.panels.skills.shot_levels(who.parse().unwrap_or(0));
            }
            ("newrecipe", what) => {
                app.go(crate::app::Section::Recipes);
                app.panels.recipes.shot_new(what == "book");
            }
            ("newmonster", what) => {
                app.go(crate::app::Section::Monsters);
                app.panels.monsters.shot_dialog(what == "delete");
            }
            ("importmodel", what) => {
                app.go(crate::app::Section::Monsters);
                let root = app.dirs.root.clone();
                app.panels.monsters.shot_import(&root, what);
            }
            ("backdrops", what) => crate::ui::panels::editor::level_card::shot_gallery(app, what),
            ("newquest", _) => {
                app.go(crate::app::Section::Quests);
                app.panels.quests.shot_new();
            }
            ("newtitle", _) => {
                app.go(crate::app::Section::Titles);
                app.panels.titles.shot_new();
            }
            ("newitem", _) => {
                app.go(crate::app::Section::Items);
                app.panels.items.shot_new();
            }
            // on the open level
            ("newlevel", what) => app.panels.editor.shot_new(what == "over"),
            ("skillmoment", _) => app.panels.skills.shot_moment(),
            ("skilltest", _) => app.panels.skills.shot_test(),
            _ => {}
        }
    }
    app.shots = Some(s);
}
