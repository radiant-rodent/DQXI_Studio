//! Level events without code (docs/agents/EDITOR_LEVEL_EVENTS_PLAN.md EV4-EV7): cutscene steps, triggers, "visible while" rules,
//! exits that only work after a flag, and the level's battle stage / music.
//!
//! The events of a level are kept in `editor_projects/events/<level>.json` (saved as you edit) and compiled into the area
//! script by `tools/level_events.py` when the level is saved to the mod; battle stage and music go through
//! `tools/level_music.py`. Flags get names in `editor_projects/flags.json`, shared by all levels.
//!
//! UI: a large "Events" window (event list on the left, a When / Only if / Then editor on the right, plus Rules and
//! Flags tabs), short summaries in the inspector of a selected character or exit, and badges over them in the viewport.

use std::collections::{BTreeMap, HashMap, HashSet};

use eframe::egui;
use crate::ui::history::History;
use serde_json::{json, Value};

use super::*;

#[derive(Clone, Default)]
pub struct Bgm {
    pub id: i64,
    /// "Town · Heliodor, Gallopolis"
    pub name: String,
    pub file: String,
    /// the track to decode for listening (tools/preview_cache.py music), None = no preview (ambient sounds)
    pub wav: Option<String>,
    pub secs: Option<f64>,
    /// town, field, battle ... ("" = ambient)
    pub kind: String,
    /// every place that plays it by default
    pub places: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ScenInfo {
    pub stage: i64,
    pub bgm: i64,
    pub monsters: Vec<(u16, u8)>,
}

fn parse_scen_monsters_json(v: &Value) -> Vec<(u16, u8)> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    let m = x["monster"].as_i64()?.clamp(0, 65535) as u16;
                    let c = x["count"].as_i64().unwrap_or(1).clamp(1, 8) as u8;
                    Some((m, c))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn monsters_to_json(mobs: &[(u16, u8)]) -> Value {
    json!(mobs.iter().map(|&(m, c)| json!({"monster": m, "count": c})).collect::<Vec<_>>())
}

pub(super) fn format_monsters_arg(mobs: &[(u16, u8)]) -> String {
    mobs.iter().map(|&(m, c)| format!("{m}:{c}")).collect::<Vec<_>>().join(",")
}

#[derive(Clone, Default)]
struct BossForm {
    actor: i64,
    exit: Option<(i64, i64)>,
    scenario: i64,
}

#[derive(Default)]
pub struct LevelEvents {
    pub(super) for_level: String,
    pub(super) doc: Option<Value>,
    /// what editor_projects/events/<level>.json holds (the doc is saved there as it changes)
    on_disk: Option<Value>,
    /// the doc as last compiled into mod/ (editor_projects/events/<level>.built.json)
    pub(super) built: Option<Value>,
    building: Option<Value>,
    pub(super) catalog: Option<Value>,
    pub(super) bgm: Vec<Bgm>,
    pub(super) stages: Vec<(i64, String)>,
    pub(super) battle: Option<Value>,
    pub(super) battle_pick: i64,
    /// 2D-mode backdrops (tools/level_music.py bg2d-list): (index, readable name, file name)
    pub(super) bg2d: Vec<(i64, String, String)>,
    /// 3D stage -> its level code (t031_003a ...)
    pub(super) stages_level: HashMap<i64, String>,
    /// 3D stage -> the 2D backdrop the game pairs with it
    pub(super) stage_bg2d: HashMap<i64, i64>,
    /// the level's 2D backdrop as edited (-1 = none / unknown)
    pub(super) bg2d_pick: i64,
    /// scenario battle row -> (stage, bgm, monsters) as the mod has it
    pub(super) scen: HashMap<i64, ScenInfo>,
    scen_asked: HashSet<i64>,
    pub(super) music: Option<Value>,
    pub(super) mus_day: i64,
    /// -1 = same as day
    pub(super) mus_night: i64,
    pub(super) mus_story: bool,
    pub(super) job: crate::ui::tool_job::ToolJob,
    pub(super) job_kind: String,
    pub(super) queue: Vec<(String, String, String, Vec<String>)>,
    pub(super) msg: String,
    /// decoding a track to listen to (tools/preview_cache.py music): its name
    pub(super) music_loading: Option<String>,
    music_job: crate::ui::tool_job::ToolJob,
    /// the Music browser window
    pub(super) music_window: bool,
    pub(super) music_filter: String,
    pub(super) music_kind: String,
    /// the Events window
    pub(super) window: bool,
    pub(super) sel: Option<usize>,
    /// Selected real in-game script event index (from `retail_events::for_level`)
    retail_sel: Option<usize>,
    /// False = show only in-game events relevant to this level; true = all events in shared area scripts
    show_all_area_events: bool,
    /// Search filter in Flags tab
    flag_filter: String,
    /// Show live generated Squirrel preview on custom events
    show_code_preview: bool,
    /// 0 events, 1 rules, 2 flags
    pub(super) tab: u8,
    /// WAV being previewed
    pub(super) playing: Option<String>,
    boss: Option<BossForm>,
    confirm_delete: Option<usize>,
    /// undo steps of the open level's events, and of the levels opened before
    history: History<Value>,
    histories: HashMap<String, History<Value>>,
    /// undo steps of the level itself at the last look
    level_steps: usize,
}

/// The events with every setting a step and a rule can have, as the editor writes them.
fn filled(doc: &Value, steps: &Value) -> Value {
    fn fill(list: &mut Value, steps: &Value) {
        for s in list.as_array_mut().into_iter().flatten().filter(|s| s.is_object()) {
            let spec = &steps[s["do"].as_str().unwrap_or("")];
            for (k, field) in spec["fields"].as_object().into_iter().flatten() {
                if s.get(k).is_none() {
                    s[k] = field[1].clone();
                }
            }
            for b in spec["branches"].as_array().into_iter().flatten().filter_map(|b| b.as_str()) {
                if !s[b].is_array() {
                    s[b] = json!([]);
                }
                fill(&mut s[b], steps);
            }
        }
    }
    let mut doc = doc.clone();
    for e in doc["events"].as_array_mut().into_iter().flatten() {
        fill(&mut e["steps"], steps);
    }
    for (list, conds) in [("events", "only_if"), ("conditions", "visible_if"), ("exits", "works_if")] {
        for e in doc[list].as_array_mut().into_iter().flatten().filter(|e| !e[conds].is_array()) {
            e[conds] = json!([]);
        }
    }
    doc
}

impl LevelEvents {
    /// Looks for an edit of the events since the last call; true if there was one. `level_steps`: undo steps of the level itself.
    pub(super) fn note(&mut self, control: Option<egui::Id>, level_steps: usize) -> bool {
        if level_steps > std::mem::replace(&mut self.level_steps, level_steps) {
            self.history.clear_redo();
        }
        let Self { history, doc: Some(doc), .. } = self else { return false };
        // drawing a step fills in what its file leaves out
        let steps = self.catalog.as_ref().map_or(&Value::Null, |c| &c["steps"]);
        if history.is_at(|d| d != doc && filled(d, steps) == filled(doc, steps)) {
            history.settle(doc.clone());
        }
        history.note(|d| d == doc, || doc.clone(), control, level_steps)
    }

    /// The level's undo step after which the newest event edit was made.
    pub(super) fn undo_at(&self) -> Option<usize> {
        self.history.undo_at()
    }

    pub(super) fn redo_at(&self) -> Option<usize> {
        self.history.redo_at()
    }

    pub(super) fn step(&mut self, back: bool) {
        let Some(doc) = self.history.step(back) else { return };
        let n = doc["events"].as_array().map_or(0, |a| a.len());
        self.doc = Some(doc);
        self.sel = self.sel.filter(|i| *i < n);
        self.confirm_delete = None;
        self.msg.clear();
    }

    /// The level's own undo went one step back or on.
    pub(super) fn level_stepped(&mut self, level_steps: usize) {
        self.level_steps = level_steps;
    }
}

fn events_file(root: &std::path::Path, level: &str) -> std::path::PathBuf {
    root.join("editor_projects").join("events").join(format!("{level}.json"))
}

fn built_file(root: &std::path::Path, level: &str) -> std::path::PathBuf {
    root.join("editor_projects").join("events").join(format!("{level}.built.json"))
}

fn empty_doc() -> Value {
    json!({"events": [], "conditions": [], "exits": []})
}

fn is_empty_doc(v: &Value) -> bool {
    ["events", "conditions", "exits"].iter().all(|k| v[*k].as_array().is_none_or(|a| a.is_empty()))
}

fn read_doc(path: &std::path::Path) -> Option<Value> {
    let mut v = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok())?;
    for k in ["events", "conditions", "exits"] {
        if !v[k].is_array() {
            v[k] = json!([]);
        }
    }
    Some(v)
}

pub(super) fn queue(le: &mut LevelEvents, kind: &str, label: &str, module: &str, args: Vec<String>) {
    le.queue.push((kind.into(), label.into(), module.into(), args));
}

pub(super) fn mod_dir(root: &std::path::Path) -> String {
    root.join("mod").to_string_lossy().into_owned()
}

pub(super) fn busy(le: &LevelEvents) -> bool {
    le.job.running() || !le.queue.is_empty()
}

/// Events of the level that are not compiled into mod/ yet.
pub(super) fn events_pending(le: &LevelEvents) -> bool {
    le.doc.is_some() && le.doc != le.built
}

/// Battle steps whose stage / music / monster roster differ from the mod's scenario_battle rows.
pub(super) fn scenario_changes(le: &LevelEvents) -> Vec<(i64, i64, i64, Option<Vec<(u16, u8)>>)> {
    let mut out: Vec<(i64, i64, i64, Option<Vec<(u16, u8)>>)> = Vec::new();
    fn walk(v: &Value, f: &mut dyn FnMut(&Value)) {
        if let Some(a) = v.as_array() {
            for s in a {
                f(s);
                for b in ["yes", "no", "then", "else"] {
                    walk(&s[b], f);
                }
            }
        }
    }
    if let Some(doc) = &le.doc {
        for e in doc["events"].as_array().into_iter().flatten() {
            walk(&e["steps"], &mut |s| {
                if s["do"] != "battle" {
                    return;
                }
                let row = s["scenario"].as_i64().unwrap_or(304);
                let Some(info) = le.scen.get(&row) else { return };
                let (ns, nb) = (s["stage"].as_i64().unwrap_or(info.stage), s["bgm"].as_i64().unwrap_or(info.bgm));
                let nm = if s.get("monsters").is_some() {
                    let parsed = parse_scen_monsters_json(&s["monsters"]);
                    if !parsed.is_empty() && parsed != info.monsters {
                        Some(parsed)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if ((ns, nb) != (info.stage, info.bgm) || nm.is_some()) && !out.iter().any(|o| o.0 == row) {
                    out.push((row, ns, nb, nm));
                }
            });
        }
    }
    out
}

pub(super) fn poll(app: &mut ViewerApp, ctx: &egui::Context) {
    let root = app.dirs.root.clone();
    app.panels.editor.note_events(crate::ui::history::control(ctx));
    let le = &mut app.panels.editor.level_events;
    // the doc is the project file: keep it on disk as it changes
    if !le.for_level.is_empty() && le.doc.is_some() && le.doc != le.on_disk {
        let path = events_file(&root, &le.for_level);
        if let Some(p) = path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        if std::fs::write(&path, serde_json::to_string_pretty(le.doc.as_ref().unwrap_or(&Value::Null)).unwrap_or_default()).is_ok() {
            le.on_disk = le.doc.clone();
        }
    }
    if let Some(res) = le.music_job.poll() {
        let last = res.stdout.lines().rev().find(|l| l.trim_start().starts_with('{')).unwrap_or("").to_string();
        let v: Value = serde_json::from_str(&last).unwrap_or(Value::Null);
        let want = le.music_loading.take();
        match v["wav"].as_str() {
            Some(w) if res.ok && want.as_deref() == v["name"].as_str() => {
                if !crate::ui::panels::audio::preview_play(std::path::Path::new(w)) {
                    le.playing = None;
                }
            }
            _ => {
                if want.is_some() {
                    le.msg = format!("Failed: could not decode {}", want.unwrap_or_default());
                }
                le.playing = None;
            }
        }
    }
    if le.music_job.running() {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    } else if le.playing.is_some() {
        if crate::ui::panels::audio::preview_playing() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        } else {
            le.playing = None;
        }
    }
    if le.job.running() {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    } else if !le.queue.is_empty() {
        let (kind, label, module, args) = le.queue.remove(0);
        le.job_kind = kind;
        le.job.start(&root, &label, &module, args, None);
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    let Some(res) = le.job.poll() else { return };
    let kind = std::mem::take(&mut le.job_kind);
    if !res.ok {
        let why = res.stderr.lines().rev().find(|l| !l.trim().is_empty()).map(str::to_string).unwrap_or_else(|| res.summary());
        le.msg = format!("Failed: {why}");
        if kind == "build" || kind == "check" {
            le.building = None;
        }
        return;
    }
    let last = res.stdout.lines().rev().find(|l| l.trim_start().starts_with('{') || l.trim_start().starts_with('[')).unwrap_or("").to_string();
    let Ok(v) = serde_json::from_str::<Value>(&last) else { return };
    match kind.as_str() {
        "catalog" => le.catalog = Some(v),
        "bgm" => {
            le.bgm = v.as_array().map(|a| a.iter().map(bgm_entry).collect()).unwrap_or_default();
            // two tracks with the same name (a town's day and night tune): add the track code
            let names: Vec<String> = le.bgm.iter().map(|b| b.name.clone()).collect();
            for b in le.bgm.iter_mut() {
                if names.iter().filter(|n| **n == b.name).count() > 1 {
                    b.name = format!("{} \u{b7} {}", b.name, b.file.trim_start_matches("BGM_"));
                }
            }
        }
        "bg2d" => {
            let stages = le.stages.clone();
            le.bg2d = v
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|b| {
                            let id = b["id"].as_i64().unwrap_or(0);
                            let file = b["name"].as_str().unwrap_or("").to_string();
                            let paired = b["stages"].as_array().and_then(|s| s.first()).and_then(|x| x.as_i64());
                            let place = b["place"].as_str().map(str::to_string)
                                .or_else(|| paired.and_then(|st| stages.iter().find(|s| s.0 == st)).map(|s| s.1.clone()));
                            let none = b["files"].as_array().is_none_or(|f| f.is_empty());
                            let name = match (id, place) {
                                (0, _) => "No backdrop".to_string(),
                                (_, Some(p)) => format!("{p}{}", if none { " (no picture file)" } else { "" }),
                                (_, None) => format!("Backdrop {file}{}", if none { " (no picture file)" } else { "" }),
                            };
                            (id, name, file)
                        })
                        .collect()
                })
                .unwrap_or_default();
            // the same place twice: add the file name
            let names: Vec<String> = le.bg2d.iter().map(|b| b.1.clone()).collect();
            for b in le.bg2d.iter_mut() {
                if names.iter().filter(|n| **n == b.1).count() > 1 {
                    b.1 = format!("{} \u{b7} {}", b.1, b.2);
                }
            }
        }
        "stages" => {
            le.stages_level = v.as_array().into_iter().flatten().filter_map(|s| Some((s["id"].as_i64()?, s["level"].as_str()?.to_string()))).collect();
            le.stage_bg2d = v.as_array().into_iter().flatten().filter_map(|s| Some((s["id"].as_i64()?, s["bg2d"].as_i64()?))).collect();
            le.stages = v
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|s| {
                            let lv = s["level"].as_str().unwrap_or("");
                            // a battle background is a level of its own with no place name: name it after where it is seen
                            let places: Vec<&str> = s["places"].as_array().map(|a| a.iter().filter_map(|p| p.as_str()).take(2).collect()).unwrap_or_default();
                            let name = if places.is_empty() { crate::ui::panels::level_kind::readable_level(lv, false) } else { places.join(", ") };
                            (s["id"].as_i64().unwrap_or(0), name)
                        })
                        .collect::<Vec<(i64, String)>>()
                })
                .unwrap_or_default();
            // the same place twice: tell them apart by the level they come from
            let levels: HashMap<i64, String> = v.as_array().into_iter().flatten().filter_map(|s| Some((s["id"].as_i64()?, s["level"].as_str()?.to_string()))).collect();
            let names: Vec<String> = le.stages.iter().map(|s| s.1.clone()).collect();
            for (id, name) in le.stages.iter_mut() {
                if names.iter().filter(|n| *n == name).count() > 1
                    && let Some(l) = levels.get(id) {
                        *name = format!("{name} \u{b7} {}", crate::ui::panels::level_kind::readable_level(l, true));
                    }
            }
        }
        "battle" | "battle_set" => {
            le.battle_pick = v["stage"].as_i64().unwrap_or(0);
            le.bg2d_pick = v["bg2d"].as_i64().filter(|b| *b != 255).unwrap_or(-1);
            if kind == "battle_set" {
                le.msg = "Battle stage saved.".into();
                app.panels.editor.collision_for.clear();
            }
            app.panels.editor.level_events.battle = Some(v);
        }
        "scen" | "scen_set" => {
            if let Some(row) = v["row"].as_i64() {
                le.scen.insert(
                    row,
                    ScenInfo {
                        stage: v["stage"].as_i64().unwrap_or(0),
                        bgm: v["bgm"].as_i64().unwrap_or(0),
                        monsters: parse_scen_monsters_json(&v["monsters"]),
                    },
                );
            }
            if kind == "scen_set" {
                le.msg = format!("Battle #{} saved.", v["row"]);
            }
        }
        "music" | "music_set" => {
            le.mus_day = v["bgm"].as_i64().unwrap_or(0);
            le.mus_night = v["night"].as_i64().unwrap_or(-1);
            if kind == "music_set" {
                le.msg = "Level music saved.".into();
            }
            le.music = Some(v);
        }
        "build" | "check" => {
            let n = v["events"].as_i64().unwrap_or(0);
            if v["staged"].as_bool() == Some(true) {
                if let Some(b) = le.building.take() {
                    let _ = std::fs::write(built_file(&root, &le.for_level), serde_json::to_string_pretty(&b).unwrap_or_default());
                    le.built = Some(b);
                }
                le.msg = format!("Events saved into the game ({n} in this area).");
                crate::ui::panels::retail_events::invalidate();
            } else {
                le.building = None;
                le.msg = format!("Check passed: the area script compiles with {n} event{}.", if n == 1 { "" } else { "s" });
            }
        }
        _ => {}
    }
}

pub(crate) fn bgm_entry(t: &Value) -> Bgm {
    let file = t["file"].as_str().unwrap_or("?").to_string();
    let kind = t["kind"].as_str().unwrap_or("");
    let places: Vec<String> = t["places"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_string)).take(2).collect()).unwrap_or_default();
    let mut kind_name = match kind {
        "" => String::new(),
        k => {
            let mut c = k.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    };
    if kind_name == "Event" {
        kind_name = "Cutscene".into();
    }
    let name = match (kind_name.is_empty(), places.is_empty()) {
        // background ambience (seAmb006): no tune, just birds, wind, water...
        (true, _) if file.starts_with("seAmb") => {
            let n = file.trim_start_matches("seAmb").trim_start_matches('0');
            if places.is_empty() { format!("Ambient sound {n}") } else { format!("Ambient sound \u{b7} {}", places.join(", ")) }
        }
        (true, _) => file.trim_start_matches("BGM_").to_string(),
        (false, true) => format!("{kind_name} {}", file.trim_start_matches("BGM_").trim_start_matches(|c: char| c.is_ascii_alphabetic())),
        (false, false) => format!("{kind_name} \u{b7} {}", places.join(", ")),
    };
    let all: Vec<String> = t["places"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let wav = file.starts_with("BGM_").then(|| file.clone()).or_else(|| file.starts_with("ME_").then(|| file.clone()));
    Bgm { id: t["id"].as_i64().unwrap_or(0), name, file, wav, secs: t["seconds"].as_f64(), kind: kind.to_string(), places: all }
}

// ------------------------------------------------------------------------------------------------------------ flags
static FLAGS: std::sync::Mutex<Option<BTreeMap<i64, String>>> = std::sync::Mutex::new(None);

/// Forgets the flag-name cache (after a game version switch).
pub(crate) fn reset_flag_names() {
    if let Ok(mut g) = FLAGS.lock() {
        *g = None;
    }
}

fn flags_path(root: &std::path::Path) -> std::path::PathBuf {
    root.join("editor_projects").join("flags.json")
}

/// Names the user gave to game flags (editor_projects/flags.json), shared by every level.
pub(crate) fn flag_names(root: &std::path::Path) -> BTreeMap<i64, String> {
    let mut g = FLAGS.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        let m = std::fs::read_to_string(flags_path(root))
            .ok()
            .and_then(|t| serde_json::from_str::<BTreeMap<String, String>>(&t).ok())
            .map(|m| m.into_iter().filter_map(|(k, v)| Some((k.parse().ok()?, v))).collect())
            .unwrap_or_default();
        *g = Some(m);
    }
    g.clone().unwrap_or_default()
}

pub(crate) fn set_flag_name(root: &std::path::Path, id: i64, name: &str) {
    let mut m = flag_names(root);
    if name.trim().is_empty() {
        m.remove(&id);
    } else {
        m.insert(id, name.to_string());
    }
    let out: BTreeMap<String, String> = m.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
    let _ = std::fs::create_dir_all(root.join("editor_projects"));
    let _ = std::fs::write(flags_path(root), serde_json::to_string_pretty(&out).unwrap_or_default());
    *FLAGS.lock().unwrap_or_else(|e| e.into_inner()) = Some(m);
}

/// A flag no retail script uses and no other named flag has, named `name`.
pub(crate) fn new_flag(root: &std::path::Path, name: &str) -> i64 {
    let names = flag_names(root);
    let used = flags_in_events(root);
    let id = free_flags(root).into_iter().find(|f| !names.contains_key(f) && !used.contains(f)).unwrap_or(900);
    set_flag_name(root, id, name);
    id
}

/// Flags the events of any level already use (editor_projects/events/*.json), named or not.
fn flags_in_events(root: &std::path::Path) -> HashSet<i64> {
    fn walk(v: &Value, out: &mut HashSet<i64>) {
        match v {
            Value::Object(o) => {
                for k in ["flag", "win_flag"] {
                    if let Some(f) = o.get(k).and_then(|x| x.as_i64()) {
                        out.insert(f);
                    }
                }
                o.values().for_each(|x| walk(x, out));
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut out = HashSet::new();
    for e in std::fs::read_dir(root.join("editor_projects").join("events")).into_iter().flatten().flatten() {
        if let Some(v) = std::fs::read_to_string(e.path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            walk(&v, &mut out);
        }
    }
    out
}

/// game_assets/maps/free_flags.json (tools/free_flags.py): flag ids no retail script reads or writes, highest first.
pub(crate) fn free_flags(root: &std::path::Path) -> Vec<i64> {
    static CACHE: crate::data::reload_cell::ReloadCell<Vec<i64>> = crate::data::reload_cell::ReloadCell::new();
    CACHE
        .get_or_init(|| {
            std::fs::read_to_string(root.join("game_assets/maps/free_flags.json"))
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .and_then(|v| v["free"].as_array().map(|a| a.iter().filter_map(|x| x.as_i64()).collect()))
                .unwrap_or_default()
        })
        .clone()
}

// -------------------------------------------------------------------------------------------------------- pickers
/// Names for pickers: the level's characters (entity id -> label), exits (map, locator, label), music, stages, flags.
pub(super) struct Ctx {
    pub(super) actors: Vec<(i64, String)>,
    pub(super) exits: Vec<(i64, i64, String)>,
    pub(super) bgm: Vec<Bgm>,
    pub(super) stages: Vec<(i64, String)>,
    steps: Value,
    free: Vec<i64>,
    pub(super) flags: BTreeMap<i64, String>,
    root: std::path::PathBuf,
    scen: HashMap<i64, ScenInfo>,
    /// scenario rows a battle step shows that are not read yet
    need_scen: std::cell::RefCell<Vec<i64>>,
    playing: std::cell::RefCell<Option<Option<String>>>,
    now_playing: Option<String>,
    music_loading: Option<String>,
}

pub(super) fn scene_ctx(le: &LevelEvents, scene: &Scene, root: &std::path::Path) -> Ctx {
    let mut actors: Vec<(i64, String)> = vec![(0, "Hero".into())];
    let mut exits = Vec::new();
    for (i, o) in scene.objects.iter().enumerate() {
        if o.deleted {
            continue;
        }
        let p = |n: &str| o.props.iter().find(|p| p.name == n).map(|p| p.value);
        if o.kind == "actor" {
            if let Some(id) = p("entity id")
                && !actors.iter().any(|(a, _)| *a == id) {
                    actors.push((id, object_label(i, o)));
                }
        } else if o.kind == "exit"
            && let (Some(m), Some(l)) = (p("destination map"), p("locator")) {
                exits.push((m, l, object_label(i, o)));
            }
    }
    Ctx {
        actors,
        exits,
        bgm: le.bgm.clone(),
        stages: le.stages.clone(),
        steps: le.catalog.as_ref().map(|c| c["steps"].clone()).unwrap_or(Value::Null),
        free: free_flags(root),
        flags: flag_names(root),
        root: root.to_path_buf(),
        scen: le.scen.clone(),
        need_scen: Default::default(),
        playing: Default::default(),
        now_playing: le.playing.clone(),
        music_loading: le.music_loading.clone(),
    }
}

/// After drawing with a Ctx: read battle rows it needed, start / stop music previews.
fn after_ctx(le: &mut LevelEvents, ctx: Ctx) {
    let root = ctx.root.clone();
    for row in ctx.need_scen.take() {
        if le.scen_asked.insert(row) {
            queue(le, "scen", "Reading battle", "tools.level_music", vec!["scenario-get".into(), row.to_string(), "--mod".into(), mod_dir(&root)]);
        }
    }
    if let Some(p) = ctx.playing.take() {
        play(le, &root, p);
    }
}

/// Listen to a track (`Some(name)`, e.g. BGM_T03) or stop (`None`). The track is decoded from the game files on demand
/// (mod/ first) by tools/preview_cache.py into build/previews/music/ and played when ready.
pub(super) fn play(le: &mut LevelEvents, root: &std::path::Path, wav: Option<String>) {
    crate::ui::panels::audio::preview_stop();
    le.playing = None;
    le.music_loading = None;
    if let Some(name) = wav {
        let cached = root.join("build/previews/music").join(format!("{name}.wav"));
        // the tool only decodes when the source is newer than the cache; skip it when this session decoded it already
        static DONE: std::sync::Mutex<Option<HashSet<String>>> = std::sync::Mutex::new(None);
        let known = DONE.lock().map(|g| g.as_ref().is_some_and(|s| s.contains(&name))).unwrap_or(false);
        if known && cached.is_file() && crate::ui::panels::audio::preview_play(&cached) {
            le.playing = Some(name);
            return;
        }
        if let Ok(mut g) = DONE.lock() {
            g.get_or_insert_with(HashSet::new).insert(name.clone());
        }
        le.playing = Some(name.clone());
        le.music_loading = Some(name.clone());
        le.music_job.start(root, "Decoding music", "tools.preview_cache", vec!["music".into(), name, "--mod".into(), mod_dir(root), "--out".into(), root.join("build").join("previews").to_string_lossy().into_owned()], None);
    }
}

pub(super) fn actor_name(ctx: &Ctx, id: i64) -> String {
    ctx.actors.iter().find(|(a, _)| *a == id).map(|(_, n)| n.clone()).unwrap_or_else(|| format!("character {id}"))
}

fn exit_name(ctx: &Ctx, m: i64, l: i64) -> String {
    ctx.exits.iter().find(|(em, el, _)| *em == m && *el == l).map(|(_, _, n)| n.clone()).unwrap_or_else(|| {
        let to = map_name(m).map(|n| crate::ui::panels::level_kind::readable_level(&n, false)).unwrap_or_else(|| format!("map {m}"));
        format!("exit to {to}")
    })
}

pub(super) fn flag_label(ctx: &Ctx, id: i64) -> String {
    ctx.flags.get(&id).cloned().unwrap_or_else(|| format!("flag {id}"))
}

/// The flag's name inside a sentence, in quotes.
fn flag_q(ctx: &Ctx, id: i64) -> String {
    match ctx.flags.get(&id) {
        Some(n) => format!("\u{201c}{n}\u{201d}"),
        None => format!("flag {id}"),
    }
}

pub(super) fn bgm_name(bgm: &[Bgm], id: i64) -> String {
    bgm.iter().find(|b| b.id == id).map(|b| b.name.clone()).unwrap_or_else(|| format!("music {id}"))
}

pub(super) fn bg2d_name(le: &LevelEvents, id: i64) -> String {
    le.bg2d.iter().find(|b| b.0 == id).map(|b| b.1.clone()).unwrap_or_else(|| if id < 0 { "None".into() } else { format!("2D backdrop {id}") })
}

pub(super) fn stage_name(stages: &[(i64, String)], id: i64) -> String {
    if id == 65535 {
        return "no battles".into();
    }
    stages.iter().find(|(i, _)| *i == id).map(|(_, n)| n.clone()).unwrap_or_else(|| format!("stage {id}"))
}

fn secs(frames: &Value) -> String {
    let f = frames.as_f64().unwrap_or(0.0) / 30.0;
    if f >= 10.0 {
        format!("{f:.0} s")
    } else {
        format!("{f:.1} s")
    }
}

fn label_cell(ui: &mut egui::Ui, text: &str) {
    ui.allocate_ui_with_layout(egui::vec2(96.0, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(96.0);
        ui.label(theme::dim_label(text));
    });
}

/// A searchable pick list in a popup. `items` = (id, label, tooltip).
fn search_pick(ui: &mut egui::Ui, salt: impl std::hash::Hash + std::fmt::Debug, selected: String, width: f32, items: &[(i64, String, String)], cur: &mut i64) -> bool {
    let mut changed = false;
    let id = ui.make_persistent_id(("search_pick", &salt));
    egui::ComboBox::from_id_salt(("sp", salt)).selected_text(selected).width(width).height(320.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
        let mut q: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
        let r = ui.add(egui::TextEdit::singleline(&mut q).hint_text("Search\u{2026}").desired_width(f32::INFINITY));
        if q.is_empty() {
            r.request_focus();
        }
        let ql = q.to_lowercase();
        for (v, label, tip) in items {
            if !ql.is_empty() && !label.to_lowercase().contains(&ql) && !tip.to_lowercase().contains(&ql) {
                continue;
            }
            let mut b = ui.selectable_label(*cur == *v, label);
            if !tip.is_empty() {
                b = b.on_hover_text(tip);
            }
            if b.clicked() {
                *cur = *v;
                changed = true;
                ui.close();
            }
        }
        ui.data_mut(|d| d.insert_temp(id, q));
    });
    changed
}

pub(crate) fn search_pick_for(ui: &mut egui::Ui, salt: &str, selected: String, width: f32, items: &[(i64, String, String)], cur: &mut i64) -> bool {
    search_pick(ui, ("card", salt), selected, width, items, cur)
}

pub(super) fn bgm_items(bgm: &[Bgm]) -> Vec<(i64, String, String)> {
    bgm.iter()
        .map(|b| {
            let len = b.secs.map(|s| format!(", {}:{:02}", (s as i64) / 60, (s as i64) % 60)).unwrap_or_default();
            (b.id, b.name.clone(), format!("{}{len}", b.file))
        })
        .collect()
}

/// Music picker with a play / stop button. Returns true when the pick changed.
pub(super) fn bgm_pick(
    ui: &mut egui::Ui,
    bgm: &[Bgm],
    cur: &mut i64,
    salt: &str,
    playing: &Option<String>,
    loading: &Option<String>,
    play: &mut Option<Option<String>>,
) -> bool {
    let changed = search_pick(ui, ("bgm", salt), bgm_name(bgm, *cur), 210.0, &bgm_items(bgm), cur);
    play_button(ui, bgm, *cur, playing, loading, play);
    changed
}

pub(super) fn play_button(
    ui: &mut egui::Ui,
    bgm: &[Bgm],
    cur: i64,
    playing: &Option<String>,
    loading: &Option<String>,
    play: &mut Option<Option<String>>,
) {
    use crate::ui::icons::{icon_button, Icon};
    let wav = bgm.iter().find(|b| b.id == cur).and_then(|b| b.wav.clone());
    let on = wav.is_some() && *playing == wav;
    if on && *loading == wav {
        let resp = ui
            .add_sized([22.0, 22.0], egui::Spinner::new())
            .on_hover_text("Decoding track\u{2026} (click to cancel)");
        if resp.interact(egui::Sense::click()).clicked() {
            *play = Some(None);
        }
        return;
    }
    let tip = if wav.is_none() { "No preview for ambient sounds" } else if on { "Stop" } else { "Listen (the first time takes a few seconds to decode)" };
    if icon_button(ui, if on { Icon::Stop } else { Icon::Play }, on, wav.is_some(), tip).clicked() {
        *play = Some(if on { None } else { wav });
    }
}

fn actor_pick(ui: &mut egui::Ui, ctx: &Ctx, cur: &mut i64, salt: &str) -> bool {
    let items: Vec<(i64, String, String)> = ctx.actors.iter().map(|(id, n)| (*id, n.clone(), if *id == 0 { String::new() } else { format!("character {id}") })).collect();
    search_pick(ui, ("actor", salt), actor_name(ctx, *cur), 200.0, &items, cur)
}

fn exit_pick(ui: &mut egui::Ui, ctx: &Ctx, m: &mut i64, l: &mut i64, salt: &str) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(("exit_pick", salt)).selected_text(exit_name(ctx, *m, *l)).width(220.0).show_ui(ui, |ui| {
        if ctx.exits.is_empty() {
            ui.label(theme::faint_label("This level has no exits."));
        }
        for (em, el, n) in &ctx.exits {
            if ui.selectable_label(*em == *m && *el == *l, n).clicked() {
                (*m, *l) = (*em, *el);
                changed = true;
            }
        }
    });
    changed
}

/// Flag picker: named flags first, "New flag" picks one no retail script uses; the current flag can be renamed in place.
pub(super) fn flag_pick(ui: &mut egui::Ui, ctx: &Ctx, n: &mut i64, salt: &str) -> bool {
    let mut changed = false;
    let r = egui::ComboBox::from_id_salt(("flag_pick", salt))
        .selected_text(egui::RichText::new(flag_label(ctx, *n)).color(if ctx.flags.contains_key(n) { theme::TEXT } else { theme::TEXT_DIM }))
        .width(180.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            ui.set_min_width(240.0);
            if *n > 0 {
                ui.label(theme::dim_label(format!("Name of flag {n}")));
                let mut name = ctx.flags.get(n).cloned().unwrap_or_default();
                if ui.add(egui::TextEdit::singleline(&mut name).hint_text("e.g. Dragon defeated").desired_width(f32::INFINITY)).changed() {
                    set_flag_name(&ctx.root, *n, &name);
                }
                ui.separator();
            }
            if crate::ui::widgets::btn(ui, "+ New flag").on_hover_text("Takes a flag no retail script uses, so story events are not affected").clicked() {
                *n = new_flag(&ctx.root, &format!("New flag {}", ctx.flags.len() + 1));
                changed = true;
            }
            if !ctx.flags.is_empty() {
                ui.add_space(4.0);
                ui.label(theme::faint_label("Your flags"));
                egui::ScrollArea::vertical().max_height(200.0).id_salt(("flag_list", salt)).auto_shrink([false, true]).show(ui, |ui| {
                    for (id, name) in &ctx.flags {
                        if ui.selectable_label(*n == *id, name).on_hover_text(format!("flag {id}")).clicked() {
                            *n = *id;
                            changed = true;
                            ui.close();
                        }
                    }
                });
            }
            ui.add_space(4.0);
            egui::CollapsingHeader::new(theme::faint_label("A game flag by number")).id_salt(("flag_num", salt)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    changed |= ui.add(egui::DragValue::new(n).range(0..=4095).prefix("flag ")).changed();
                    if *n > 0 && !ctx.free.contains(n) && !ctx.flags.contains_key(n) {
                        ui.label(egui::RichText::new("used by the story").small().color(theme::WARN))
                            .on_hover_text("Retail scripts read or write this flag; changing it can change story events");
                    }
                });
            });
        });
    r.response.on_hover_text(format!("flag {n}"));
    changed
}

// ----------------------------------------------------------------------------------------------------- conditions
const COND_MODES: [(&str, &str); 6] = [("on", "is on"), ("off", "is off"), ("eq", "equals"), ("ge", "is at least"), ("lt", "is below"), ("ne", "is not")];

fn cond_mode(c: &Value) -> &'static str {
    let v = c["value"].as_i64().unwrap_or(0);
    match (c["op"].as_str().unwrap_or("=="), v) {
        ("!=", 0) | (">", 0) => "on",
        ("==", 0) => "off",
        ("==", _) => "eq",
        (">=", _) | (">", _) => "ge",
        ("<", _) | ("<=", _) => "lt",
        _ => "ne",
    }
}

fn cond_phrase(ctx: &Ctx, c: &Value) -> String {
    let f = flag_q(ctx, c["flag"].as_i64().unwrap_or(0));
    let v = c["value"].as_i64().unwrap_or(0);
    match cond_mode(c) {
        "on" => format!("{f} is on"),
        "off" => format!("{f} is off"),
        "eq" => format!("{f} = {v}"),
        "ge" => format!("{f} \u{2265} {v}"),
        "lt" => format!("{f} < {v}"),
        _ => format!("{f} \u{2260} {v}"),
    }
}

pub(super) fn cond_text(ctx: &Ctx, c: &Value) -> String {
    let parts: Vec<String> = c.as_array().map(|a| a.iter().map(|x| cond_phrase(ctx, x)).collect()).unwrap_or_default();
    if parts.is_empty() {
        "always".into()
    } else {
        parts.join(" and ")
    }
}

/// "[flag] [is on]" on one line.
fn cond_row(ui: &mut egui::Ui, ctx: &Ctx, c: &mut Value, salt: &str) -> bool {
    let mut changed = false;
    let mut f = c["flag"].as_i64().unwrap_or(0);
    changed |= flag_pick(ui, ctx, &mut f, salt);
    c["flag"] = json!(f);
    let mode = cond_mode(c);
    let mut pick = mode;
    egui::ComboBox::from_id_salt(("cond_mode", salt)).selected_text(COND_MODES.iter().find(|m| m.0 == mode).map(|m| m.1).unwrap_or("")).width(84.0).show_ui(ui, |ui| {
        for (k, label) in COND_MODES {
            ui.selectable_value(&mut pick, k, label);
        }
    });
    if pick != mode {
        let v = c["value"].as_i64().unwrap_or(0).max(1);
        let (op, val) = match pick {
            "on" => ("!=", 0),
            "off" => ("==", 0),
            "eq" => ("==", v),
            "ge" => (">=", v),
            "lt" => ("<", v),
            _ => ("!=", v),
        };
        c["op"] = json!(op);
        c["value"] = json!(val);
        changed = true;
    }
    if !matches!(pick, "on" | "off") {
        let mut v = c["value"].as_i64().unwrap_or(0);
        changed |= ui.add(egui::DragValue::new(&mut v).range(0..=255)).changed();
        c["value"] = json!(v);
    }
    changed
}

/// Conditions joined by "and"; `empty` is shown when there are none.
pub(super) fn conds_ui(ui: &mut egui::Ui, ctx: &Ctx, conds: &mut Value, salt: &str, empty: &str) -> bool {
    use crate::ui::icons::{icon_button, Icon};
    if !conds.is_array() {
        *conds = json!([]);
    }
    let mut changed = false;
    let n = conds.as_array().map(|a| a.len()).unwrap_or(0);
    let mut del = None;
    if n == 0 {
        ui.label(theme::faint_label(empty));
    }
    for i in 0..n {
        ui.horizontal_wrapped(|ui| {
            if i > 0 {
                ui.label(theme::faint_label("and"));
            }
            changed |= cond_row(ui, ctx, &mut conds[i], &format!("{salt}/c{i}"));
            if icon_button(ui, Icon::Delete, false, true, "Remove this condition").clicked() {
                del = Some(i);
            }
        });
    }
    if let Some(i) = del {
        conds.as_array_mut().map(|a| a.remove(i));
        changed = true;
    }
    if crate::ui::widgets::btn_small(ui, &(if n == 0 { "+ Add a condition" } else { "+ and\u{2026}" })).clicked() {
        let first = ctx.flags.keys().next().copied().unwrap_or(0);
        conds.as_array_mut().map(|a| a.push(json!({"flag": first, "op": "!=", "value": 0})));
        changed = true;
    }
    changed
}

// ---------------------------------------------------------------------------------------------------------- steps
const STEP_GROUPS: &[(&str, &[&str])] = &[
    ("Talk", &["say", "ask"]),
    ("Camera & screen", &["shake", "zoom", "flash", "fade_out", "fade_in", "screen_effect"]),
    ("Sound", &["music", "sound", "stop_music"]),
    ("Characters", &["turn", "show", "hide"]),
    ("Game", &["battle", "set_flag", "give_item", "warp", "wait"]),
    ("Logic", &["if", "script"]),
];

fn step_color(kind: &str) -> egui::Color32 {
    let g = STEP_GROUPS.iter().position(|(_, ks)| ks.contains(&kind)).unwrap_or(5);
    [
        egui::Color32::from_rgb(0x6d, 0xb3, 0xf2),
        egui::Color32::from_rgb(0xc7, 0x92, 0xea),
        egui::Color32::from_rgb(0x5e, 0xc9, 0x8a),
        egui::Color32::from_rgb(0xe8, 0xb8, 0x4b),
        egui::Color32::from_rgb(0xf0, 0x8a, 0x5d),
        egui::Color32::from_rgb(0x9a, 0xa2, 0xb1),
    ][g]
}

fn step_label(kind: &str) -> &'static str {
    match kind {
        "say" => "Character speaks",
        "ask" => "Ask yes or no",
        "shake" => "Shake the camera",
        "zoom" => "Zoom the camera (3D only)",
        "flash" => "Flash the screen white",
        "fade_out" => "Fade to black",
        "fade_in" => "Fade back in",
        "screen_effect" => "Screen effect (sepia)",
        "music" => "Play music",
        "sound" => "Play a sound effect",
        "stop_music" => "Stop the music",
        "turn" => "Turn to face someone",
        "show" => "Show a character",
        "hide" => "Hide a character",
        "battle" => "Start a battle",
        "set_flag" => "Turn a flag on or off",
        "give_item" => "Give an item",
        "warp" => "Go to another level",
        "wait" => "Wait",
        "if" => "If a flag\u{2026} (branch)",
        "script" => "Script line (expert)",
        _ => "Step",
    }
}

fn default_step(ctx: &Ctx, kind: &str) -> Value {
    let mut s = json!({"do": kind});
    if let Some(fields) = ctx.steps[kind]["fields"].as_object() {
        for (k, spec) in fields {
            s[k] = spec[1].clone();
        }
    }
    if let Some(br) = ctx.steps[kind]["branches"].as_array() {
        for b in br.iter().filter_map(|b| b.as_str()) {
            s[b] = json!([]);
        }
    }
    let npc = ctx.actors.get(1).map(|a| a.0).unwrap_or(0);
    match kind {
        "say" | "ask" | "show" | "hide" => s["actor"] = json!(npc),
        "turn" => s["who"] = json!(npc),
        "if" => {
            s["flag"] = json!(ctx.flags.keys().next().copied().unwrap_or(0));
            s["op"] = json!("!=");
            s["value"] = json!(0);
        }
        "set_flag" | "battle" => {
            let k = if kind == "battle" { "win_flag" } else { "flag" };
            s[k] = json!(ctx.flags.keys().next().copied().unwrap_or(0));
        }
        _ => {}
    }
    s
}

/// One readable sentence per step.
fn step_sentence(ctx: &Ctx, s: &Value) -> String {
    let kind = s["do"].as_str().unwrap_or("?");
    let a = |k: &str| actor_name(ctx, s[k].as_i64().unwrap_or(0));
    match kind {
        "say" => match s["block"].as_str().filter(|b| !b.is_empty()) {
            Some(b) => format!("{} says \u{201c}{b}\u{201d}", a("actor")),
            None => format!("{} speaks", a("actor")),
        },
        "ask" => format!("{} asks a yes / no question", a("actor")),
        "shake" => {
            let p = s["power"].as_f64().unwrap_or(0.3);
            let w = if p < 0.2 { "lightly" } else if p < 0.5 { "" } else { "hard" };
            format!("Shake the camera {w} for {}", secs(&s["frames"])).replace("  ", " ")
        }
        "zoom" => format!("Zoom the camera to {} over {} (3D only; 2D mode ignores it)", s["zoom"], secs(&s["frames"])),
        "flash" => "Flash the screen white".into(),
        "fade_out" => format!("Fade to black ({})", secs(&s["frames"])),
        "fade_in" => format!("Fade back in ({})", secs(&s["frames"])),
        "screen_effect" => match s["effect"].as_i64() {
            Some(2) => "Turn the screen sepia".into(),
            Some(0) | Some(255) => "Turn the screen effect off".into(),
            e => format!("Screen effect {}", e.unwrap_or(0)),
        },
        "music" => format!("Play {}", bgm_name(&ctx.bgm, s["bgm"].as_i64().unwrap_or(0))),
        "sound" => format!("Play sound effect {}", s["se"]),
        "stop_music" => format!("Fade the music out ({})", secs(&s["frames"])),
        "turn" => format!("{} turns to {}", a("who"), a("to")),
        "show" => format!("Show {}", a("actor")),
        "hide" => format!("Hide {}", a("actor")),
        "battle" => {
            let w = s["win_flag"].as_i64().unwrap_or(0);
            let tail = if w > 0 { format!(" \u{b7} a win turns {} on", flag_q(ctx, w)) } else { String::new() };
            format!("Fight battle #{}{tail}", s["scenario"])
        }
        "set_flag" => match s["value"].as_i64().unwrap_or(1) {
            0 => format!("Turn {} off", flag_q(ctx, s["flag"].as_i64().unwrap_or(0))),
            1 => format!("Turn {} on", flag_q(ctx, s["flag"].as_i64().unwrap_or(0))),
            v => format!("Set {} to {v}", flag_q(ctx, s["flag"].as_i64().unwrap_or(0))),
        },
        "give_item" => {
            let n = s["count"].as_i64().unwrap_or(1);
            let item = item_name(s["item"].as_i64().unwrap_or(0) as u32);
            if n == 1 {
                format!("Give the hero {item}")
            } else {
                format!("Give the hero {n} \u{d7} {item}")
            }
        }
        "warp" => format!("Go to {}", map_name(s["map"].as_i64().unwrap_or(-1)).map(|n| crate::ui::panels::level_kind::readable_level(&n, false)).unwrap_or_else(|| "another level".into())),
        "wait" => format!("Wait {}", secs(&s["frames"])),
        "if" => format!("If {}", cond_phrase(ctx, s)),
        "script" => format!("Script: {}", s["code"].as_str().unwrap_or("")),
        _ => kind.to_string(),
    }
}

fn field_label(kind: &str, key: &str, fallback: &str) -> String {
    match (kind, key) {
        ("say" | "ask", "actor") => "Who",
        ("say", "block") => "Dialogue block",
        ("turn", "who") => "Who",
        ("turn", "to") => "Faces",
        (_, "frames") if kind == "zoom" => "Over",
        (_, "frames") if kind == "stop_music" => "Fade out over",
        (_, "frames") if kind == "screen_effect" => "Fade over",
        (_, "frames") => "Duration",
        ("shake", "power") => "Strength",
        ("shake", "power2d") => "Strength in 2D",
        ("shake", "speed") => "Speed",
        ("set_flag", "flag") => "Flag",
        ("set_flag", "value") => "Turn it",
        ("give_item", "item") => "Item",
        ("give_item", "count") => "How many",
        ("battle", "scenario") => "Battle #",
        ("battle", "win_flag") => "Winning turns on",
        ("warp", "map") => "Level",
        ("warp", "locator") => "Arrive at",
        ("sound", "se") => "Sound",
        ("music", "bgm") => "Music",
        ("zoom", "zoom") => "Zoom",
        ("screen_effect", "effect") => "Effect",
        _ => fallback,
    }
    .to_string()
}

fn item_items() -> Vec<(i64, String, String)> {
    static CACHE: crate::data::reload_cell::ReloadCell<Vec<(i64, String, String)>> = crate::data::reload_cell::ReloadCell::new();
    CACHE
        .get_or_init(|| {
            let g = ITEM_NAMES.read().ok();
            let mut v: Vec<(i64, String, String)> =
                g.as_ref().and_then(|g| g.as_ref()).map(|m| m.iter().map(|(k, n)| (*k as i64, n.clone(), format!("item {k}"))).collect()).unwrap_or_default();
            v.sort_by_key(|x| x.0);
            v
        })
        .clone()
}

fn recess_widgets(ui: &mut egui::Ui) {
    let w = &mut ui.style_mut().visuals.widgets;
    w.inactive.bg_fill = theme::BG_PANEL;
    w.inactive.weak_bg_fill = theme::BG_PANEL;
    w.inactive.bg_stroke = egui::Stroke::new(1.0, theme::BORDER);
    w.hovered.bg_stroke = egui::Stroke::new(1.0, theme::BORDER_LIGHT);
}

fn step_group_tag(kind: &str) -> &'static str {
    match STEP_GROUPS.iter().position(|(_, ks)| ks.contains(&kind)) {
        Some(0) => "TALK",
        Some(1) => "CAMERA",
        Some(2) => "AUDIO",
        Some(3) => "ACTOR",
        Some(4) => "GAME",
        _ => "LOGIC",
    }
}

fn trigger_color(kind: &str) -> egui::Color32 {
    match kind {
        "talk" => egui::Color32::from_rgb(0x6d, 0xb3, 0xf2),
        "step_on" => egui::Color32::from_rgb(0xf0, 0x8a, 0x5d),
        _ => egui::Color32::from_rgb(0x5e, 0xc9, 0x8a),
    }
}

fn retail_kind_color(kind: crate::ui::panels::retail_events::RetailEventKind) -> egui::Color32 {
    use crate::ui::panels::retail_events::RetailEventKind as K;
    match kind {
        K::Enter => egui::Color32::from_rgb(0x5e, 0xc9, 0x8a),
        K::Setup => egui::Color32::from_rgb(0x7a, 0xa2, 0xf7),
        K::Talk => egui::Color32::from_rgb(0x6d, 0xb3, 0xf2),
        K::Exit | K::Trigger => egui::Color32::from_rgb(0xf0, 0x8a, 0x5d),
        K::BattleEnd => egui::Color32::from_rgb(0xe0, 0x6c, 0x75),
        K::Story => egui::Color32::from_rgb(0xc7, 0x92, 0xea),
    }
}

fn badge_pill(ui: &mut egui::Ui, text: &str, col: egui::Color32) {
    egui::Frame::new()
        .fill(col.linear_multiply(0.18))
        .stroke(egui::Stroke::new(1.0, col.linear_multiply(0.65)))
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).color(col).size(9.5).strong());
        });
}

fn section_card<R>(ui: &mut egui::Ui, badge: &str, title: &str, accent: egui::Color32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            recess_widgets(ui);
            ui.horizontal(|ui| {
                badge_pill(ui, badge, accent);
                ui.label(egui::RichText::new(title).color(theme::TEXT).strong().size(12.5));
            });
            ui.add_space(6.0);
            add(ui)
        })
        .inner
}

/// The editor of one step's values. Returns true when changed.
fn step_fields(ui: &mut egui::Ui, ctx: &Ctx, s: &mut Value, salt: &str) -> bool {
    let kind = s["do"].as_str().unwrap_or("").to_string();
    let mut changed = false;
    if kind == "if" {
        ui.horizontal_wrapped(|ui| {
            label_cell(ui, "If");
            changed |= cond_row(ui, ctx, s, &format!("{salt}/if"));
        });
        return changed;
    }
    let Some(fields) = ctx.steps[&kind]["fields"].as_object().cloned() else { return false };
    let speaker_id = s["actor"].as_i64().unwrap_or(0);
    for (k, spec) in &fields {
        let ty = spec[0].as_str().unwrap_or("int");
        if s.get(k).is_none() {
            s[k] = spec[1].clone();
        }
        if kind == "battle" && k == "win_value" && s[k].as_i64() == Some(1) {
            continue;
        }
        let label = field_label(&kind, k, spec[2].as_str().unwrap_or(k));
        let fs = format!("{salt}/{k}");
        let v = &mut s[k.as_str()];
        ui.horizontal_wrapped(|ui| {
            label_cell(ui, &label);
            if k == "frames" || k == "stop_after" {
                let mut sec = v.as_f64().unwrap_or(0.0) as f32 / 30.0;
                let r = ui.add(egui::DragValue::new(&mut sec).speed(0.05).range(0.0..=60.0).max_decimals(1).suffix(" s"));
                if k == "stop_after" {
                    ui.label(theme::faint_label(if sec <= 0.0 { "(play once)" } else { "(hold & fade-stop)" }));
                }
                if r.changed() {
                    *v = json!((sec * 30.0).round() as i64);
                    changed = true;
                }
                return;
            }
            match (kind.as_str(), k.as_str(), ty) {
                ("shake", "power", _) => {
                    let mut f = v.as_f64().unwrap_or(0.3);
                    if ui.add(egui::Slider::new(&mut f, 0.05..=1.0).show_value(false)).changed() {
                        *v = json!((f * 100.0).round() / 100.0);
                        changed = true;
                    }
                    ui.label(theme::faint_label(if f < 0.2 { "light" } else if f < 0.5 { "medium" } else { "strong" }));
                }
                ("zoom", "zoom", _) => {
                    let mut z = v.as_i64().unwrap_or(28);
                    changed |= ui.add(egui::Slider::new(&mut z, 16..=40)).on_hover_text("The game's normal field of view is 24-32; smaller = closer").changed();
                    *v = json!(z);
                }
                ("screen_effect", "effect", _) => {
                    let mut e = v.as_i64().unwrap_or(2);
                    let lbl = match e {
                        0 | 255 => "Off".to_string(),
                        1 => "Dark / Monochrome (1)".to_string(),
                        2 => "Sepia / Memory (2)".to_string(),
                        3 => "Soft / Dreamy (3)".to_string(),
                        x => format!("Effect #{x}"),
                    };
                    egui::ComboBox::from_id_salt(("fx", &fs)).selected_text(lbl).width(170.0).show_ui(ui, |ui| {
                        changed |= ui.selectable_value(&mut e, 2, "Sepia / Memory (2)").changed();
                        changed |= ui.selectable_value(&mut e, 1, "Dark / Monochrome (1)").changed();
                        changed |= ui.selectable_value(&mut e, 3, "Soft / Dreamy (3)").changed();
                        changed |= ui.selectable_value(&mut e, 0, "Off (0)").changed();
                    });
                    changed |= ui.add(egui::DragValue::new(&mut e).range(0..=255)).on_hover_text("Raw ScreenEffectChange ID").changed();
                    *v = json!(e);
                }
                (_, _, "color") => {
                    let mut c = v.as_i64().unwrap_or(if kind == "flash" { 2 } else { 1 });
                    if let Some(pick) = crate::ui::icons::segmented(
                        ui,
                        &[
                            ("Black", c == 1, true, "Fade / flash to black (color = 1)"),
                            ("White", c == 2, true, "Fade / flash to white (color = 2)"),
                        ],
                    ) {
                        c = if pick == 0 { 1 } else { 2 };
                        changed = true;
                    }
                    *v = json!(c);
                }
                (_, _, "se") => {
                    const COMMON_SE: &[(i64, &str)] = &[
                        (264, "264 · Menu blip"),
                        (265, "265 · Confirm chime"),
                        (266, "266 · Cancel"),
                        (275, "275 · Monster roar"),
                        (276, "276 · Portal / magic chime"),
                        (277, "277 · Earthquake rumble"),
                        (278, "278 · Shatter / impact roar"),
                        (279, "279 · Event fanfare"),
                    ];
                    let mut n = v.as_i64().unwrap_or(264);
                    let preset_lbl = COMMON_SE
                        .iter()
                        .find(|(id, _)| *id == n)
                        .map(|(_, l)| *l)
                        .unwrap_or("Custom SE…");
                    egui::ComboBox::from_id_salt(("se_preset", &fs))
                        .selected_text(preset_lbl)
                        .width(175.0)
                        .show_ui(ui, |ui| {
                            for &(id, name) in COMMON_SE {
                                changed |= ui.selectable_value(&mut n, id, name).changed();
                            }
                        });
                    changed |= ui
                        .add(egui::DragValue::new(&mut n).range(0..=65535))
                        .on_hover_text("Sound effect ID (PlaySE). Pick a verified preset or enter any BCSAR SE ID.")
                        .changed();
                    *v = json!(n);
                }
                ("set_flag", "value", _) => {
                    let mut n = v.as_i64().unwrap_or(1);
                    egui::ComboBox::from_id_salt(("fv", &fs)).selected_text(match n {
                        1 => "on".to_string(),
                        0 => "off".to_string(),
                        x => format!("to {x}"),
                    }).width(70.0).show_ui(ui, |ui| {
                        changed |= ui.selectable_value(&mut n, 1, "on").changed();
                        changed |= ui.selectable_value(&mut n, 0, "off").changed();
                        if ui.selectable_label(n > 1, "a number").clicked() && n <= 1 {
                            n = 2;
                            changed = true;
                        }
                    });
                    if n > 1 {
                        changed |= ui.add(egui::DragValue::new(&mut n).range(0..=255)).changed();
                    }
                    *v = json!(n);
                }
                (_, _, "actor") => {
                    let mut cur = v.as_i64().unwrap_or(0);
                    changed |= actor_pick(ui, ctx, &mut cur, &fs);
                    *v = json!(cur);
                }
                (_, _, "bgm") => {
                    let mut cur = v.as_i64().unwrap_or(0);
                    let mut p = None;
                    changed |= bgm_pick(ui, &ctx.bgm, &mut cur, &fs, &ctx.now_playing, &ctx.music_loading, &mut p);
                    if p.is_some() {
                        *ctx.playing.borrow_mut() = p;
                    }
                    *v = json!(cur);
                }
                (_, _, "flag") => {
                    let mut n = v.as_i64().unwrap_or(0);
                    changed |= flag_pick(ui, ctx, &mut n, &fs);
                    *v = json!(n);
                }
                (_, _, "item") => {
                    let mut n = v.as_i64().unwrap_or(0);
                    changed |= search_pick(ui, ("item", &fs), item_name(n as u32), 200.0, &item_items(), &mut n);
                    *v = json!(n);
                }
                (_, _, "map") => {
                    let mut n = v.as_i64().unwrap_or(0);
                    if super::destination_picker(ui, &mut n, &fs) {
                        changed = true;
                    }
                    *v = json!(n);
                }
                (_, _, "text") => {
                    let mut t = v.as_str().unwrap_or("").to_string();
                    let hint = if k == "block" { "empty = speaker's first line" } else { "Squirrel code" };
                    let w = if k == "code" { (ui.available_width() - 8.0).clamp(180.0, 420.0) } else { 190.0 };
                    changed |= ui.add(egui::TextEdit::singleline(&mut t).desired_width(w).hint_text(hint)).changed();
                    if kind == "say" && k == "block" {
                        let region = super::CUR_REGION.load(std::sync::atomic::Ordering::Relaxed);
                        let blocks = crate::ui::panels::retail_events::speaker_blocks(&ctx.root, region, speaker_id);
                        if !blocks.is_empty() {
                            egui::ComboBox::from_id_salt(("blk_pick", &fs))
                                .selected_text("Pick block")
                                .width(110.0)
                                .show_ui(ui, |ui| {
                                    if ui.selectable_label(t.is_empty(), "(first line)").clicked() {
                                        t.clear();
                                        changed = true;
                                    }
                                    for (lbl, conv) in &blocks {
                                        if ui.selectable_label(t == *lbl, format!("{lbl}  ({conv})")).clicked() {
                                            t = lbl.clone();
                                            changed = true;
                                        }
                                    }
                                });
                        }
                    }
                    *v = json!(t);
                }
                (_, _, "float") => {
                    let mut f = v.as_f64().unwrap_or(0.0);
                    if ui.add(egui::DragValue::new(&mut f).speed(0.05)).changed() {
                        *v = json!(f);
                        changed = true;
                    }
                }
                _ => {
                    let mut n = v.as_i64().unwrap_or(0);
                    let hint = match (kind.as_str(), ty) {
                        (_, "se") => "Sound effect id (PlaySE). The common menu / jingle sounds are 264-279.",
                        ("battle", _) => "Row of gamecmn/scenario_battle: which monsters are fought. 304 is a Slime (checked in the emulator).",
                        ("warp", _) => "Locator of the arrival point in the target level (the exits that lead there show theirs)",
                        _ => "",
                    };
                    let r = ui.add(egui::DragValue::new(&mut n).range(0..=65535));
                    changed |= r.changed();
                    if !hint.is_empty() {
                        r.on_hover_text(hint);
                    }
                    *v = json!(n);
                }
            }
        });
    }
    if kind == "battle" {
        // Enemies, stage and music: the battle row of gamecmn/scenario_battle, written on Save to mod
        let row = s["scenario"].as_i64().unwrap_or(304);
        match ctx.scen.get(&row).cloned() {
            None => {
                ctx.need_scen.borrow_mut().push(row);
                ui.label(theme::faint_label("Reading the battle\u{2026}"));
            }
            Some(info) => {
                let mut stage = s["stage"].as_i64().unwrap_or(info.stage);
                let mut bgm = s["bgm"].as_i64().unwrap_or(info.bgm);
                let mut mobs = if s.get("monsters").is_some() {
                    let parsed = parse_scen_monsters_json(&s["monsters"]);
                    if parsed.is_empty() { info.monsters.clone() } else { parsed }
                } else {
                    info.monsters.clone()
                };
                let mut mobs_changed = false;
                let all_monsters = super::monster_items();

                // Enemies roster card
                ui.add_space(4.0);
                egui::Frame::NONE
                    .fill(theme::BG_PANEL)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(5.0)
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Enemies in this battle").strong().size(12.0));
                            ui.label(theme::faint_label(format!("(scenario_battle #{row})")));
                        });
                        ui.add_space(2.0);
                        let can_remove = mobs.len() > 1;
                        let mut remove_idx: Option<usize> = None;
                        for (mi, (mid, cnt)) in mobs.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                let mut m_i64 = *mid as i64;
                                let sel_lbl = format!("{} (#{m_i64})", super::monster_name(*mid as u32));
                                if search_pick(ui, ("bmob", salt, mi), sel_lbl, 210.0, &all_monsters, &mut m_i64) {
                                    *mid = m_i64.clamp(0, 65535) as u16;
                                    mobs_changed = true;
                                }
                                ui.label(theme::dim_label("\u{00d7}"));
                                let mut c = *cnt as i64;
                                if ui
                                    .add(egui::DragValue::new(&mut c).range(1..=8))
                                    .on_hover_text("Number of enemies in this group (1–8)")
                                    .changed()
                                {
                                    *cnt = c.clamp(1, 8) as u8;
                                    mobs_changed = true;
                                }
                                if can_remove && crate::ui::widgets::btn_small(ui, "\u{00d7}").on_hover_text("Remove enemy group").clicked() {
                                    remove_idx = Some(mi);
                                }
                            });
                        }
                        if let Some(ri) = remove_idx {
                            mobs.remove(ri);
                            mobs_changed = true;
                        }
                        if mobs.len() < 6 && crate::ui::widgets::btn_small(ui, "+ Add enemy group").clicked() {
                            mobs.push((3, 1));
                            mobs_changed = true;
                        }
                    });
                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    label_cell(ui, "Fought in");
                    let items: Vec<(i64, String, String)> = ctx.stages.iter().map(|(i, n)| (*i, n.clone(), format!("battle background {i}"))).collect();
                    changed |= search_pick(ui, ("bst", salt), stage_name(&ctx.stages, stage), 210.0, &items, &mut stage);
                });
                ui.horizontal(|ui| {
                    label_cell(ui, "Battle music");
                    let mut p = None;
                    changed |= bgm_pick(ui, &ctx.bgm, &mut bgm, &format!("{salt}/bbgm"), &ctx.now_playing, &ctx.music_loading, &mut p);
                    if p.is_some() {
                        *ctx.playing.borrow_mut() = p;
                    }
                });
                if mobs_changed || s.get("monsters").is_some() {
                    s["monsters"] = monsters_to_json(&mobs);
                    changed |= mobs_changed;
                }
                if stage != info.stage || s.get("stage").is_some() {
                    s["stage"] = json!(stage);
                }
                if bgm != info.bgm || s.get("bgm").is_some() {
                    s["bgm"] = json!(bgm);
                }
                if (stage, bgm) != (info.stage, info.bgm) || mobs != info.monsters {
                    ui.label(theme::faint_label(format!("Battle #{row} uses these enemies, place and music everywhere it is fought (saved with Save to mod).")));
                }
            }
        }
    }
    changed
}

/// A list of step cards with add / move / delete; branches of "ask" and "if" are nested lists.
fn steps_ui(ui: &mut egui::Ui, ctx: &Ctx, steps: &mut Value, salt: &str) -> bool {
    use crate::ui::icons::{icon_button, Icon};
    if !steps.is_array() {
        *steps = json!([]);
    }
    let mut changed = false;
    let n = steps.as_array().map(|a| a.len()).unwrap_or(0);
    enum StepAct {
        Del(usize),
        Up(usize),
        Down(usize),
        Dup(usize),
    }
    let mut action: Option<StepAct> = None;
    if n == 0 {
        ui.label(theme::faint_label("No steps yet. Click “+ Add step” below to build the sequence."));
    }
    for i in 0..n {
        let s = &mut steps[i];
        let kind = s["do"].as_str().unwrap_or("").to_string();
        let open_id = ui.make_persistent_id(("le_step_open", salt, i));
        let mut open: bool = ui.data(|d| d.get_temp(open_id)).unwrap_or(cfg!(test)); // tests draw every setting
        let color = step_color(&kind);
        egui::Frame::new()
            .fill(if open { theme::BG_PANEL } else { theme::BG_INPUT })
            .stroke(egui::Stroke::new(1.0, if open { color.linear_multiply(0.6) } else { theme::BORDER }))
            .corner_radius(5.0)
            .inner_margin(egui::Margin { left: 10, right: 8, top: 6, bottom: 6 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                recess_widgets(ui);
                let head = ui.horizontal(|ui| {
                    // Chevron + step number + category badge + readable sentence (entire left side toggles expand)
                    let (chev_rect, chev_resp) = ui.allocate_exact_size(egui::vec2(12.0, 16.0), egui::Sense::click());
                    let c = chev_rect.center();
                    let pts = if open {
                        vec![c + egui::vec2(-3.5, -2.0), c + egui::vec2(3.5, -2.0), c + egui::vec2(0.0, 2.5)]
                    } else {
                        vec![c + egui::vec2(-2.0, -3.5), c + egui::vec2(2.5, 0.0), c + egui::vec2(-2.0, 3.5)]
                    };
                    ui.painter().add(egui::Shape::convex_polygon(pts, theme::TEXT_DIM, egui::Stroke::NONE));
                    ui.label(egui::RichText::new(format!("{}.", i + 1)).color(theme::TEXT_FAINT).size(11.5).strong());
                    badge_pill(ui, step_group_tag(&kind), color);

                    let right_btns_w = 104.0;
                    let text_w = (ui.available_width() - right_btns_w).max(80.0);
                    let r = ui.add_sized(
                        [text_w, 18.0],
                        egui::Label::new(egui::RichText::new(step_sentence(ctx, s)).color(theme::TEXT).size(12.5))
                            .truncate()
                            .sense(egui::Sense::click()),
                    );
                    if r.hovered() || chev_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if r.clicked() || chev_resp.clicked() {
                        open = !open;
                    }
                    r.on_hover_text(if open { "Click to collapse step" } else { "Click to edit step" });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if icon_button(ui, Icon::Delete, false, true, "Delete step").clicked() {
                            action = Some(StepAct::Del(i));
                        }
                        if icon_button(ui, Icon::Copy, false, true, "Duplicate step").clicked() {
                            action = Some(StepAct::Dup(i));
                        }
                        if icon_button(ui, Icon::ArrowDown, false, i + 1 < n, "Move step down").clicked() {
                            action = Some(StepAct::Down(i));
                        }
                        if icon_button(ui, Icon::ArrowUp, false, i > 0, "Move step up").clicked() {
                            action = Some(StepAct::Up(i));
                        }
                    });
                });
                let bar = egui::Rect::from_min_size(
                    egui::pos2(head.response.rect.left() - 8.0, head.response.rect.top() - 1.0),
                    egui::vec2(3.0, head.response.rect.height() + 2.0),
                );
                ui.painter().rect_filled(bar, 1.5, color);
                if open {
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(4.0);
                    changed |= step_fields(ui, ctx, s, &format!("{salt}/{i}"));
                }
                if let Some(br) = ctx.steps[&kind]["branches"].as_array() {
                    for b in br.iter().filter_map(|b| b.as_str()) {
                        let b_head = match b {
                            "yes" => "If Yes",
                            "no" => "If No",
                            "then" => "Then",
                            _ => "Otherwise",
                        };
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(b_head).color(theme::INFO).size(11.5).strong());
                        ui.indent(("le_br", salt, i, b), |ui| {
                            changed |= steps_ui(ui, ctx, &mut s[b], &format!("{salt}/{i}/{b}"));
                        });
                    }
                }
            });
        ui.data_mut(|d| d.insert_temp(open_id, open));
        ui.add_space(4.0);
    }
    if let Some(act) = action
        && let Some(a) = steps.as_array_mut()
    {
        match act {
            StepAct::Del(i) => {
                a.remove(i);
            }
            StepAct::Up(i) if i > 0 => a.swap(i, i - 1),
            StepAct::Down(i) if i + 1 < a.len() => a.swap(i, i + 1),
            StepAct::Dup(i) => {
                let clone = a[i].clone();
                a.insert(i + 1, clone);
            }
            _ => {}
        }
        changed = true;
    }
    let mut added = None;
    let add_btn = ui.add(
        egui::Button::new(egui::RichText::new("+ Add step    ").color(theme::ACCENT).strong())
            .fill(theme::BG_RAISED)
            .stroke(egui::Stroke::new(1.0, theme::BORDER)),
    );
    {
        let c = egui::pos2(add_btn.rect.right() - 10.0, add_btn.rect.center().y + 1.0);
        ui.painter().add(egui::Shape::convex_polygon(
            vec![c + egui::vec2(-3.5, -2.0), c + egui::vec2(3.5, -2.0), c + egui::vec2(0.0, 2.5)],
            theme::ACCENT,
            egui::Stroke::NONE,
        ));
    }
    egui::Popup::from_toggle_button_response(&add_btn)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            // side by side, so that every step is in sight without scrolling
            ui.horizontal_top(|ui| {
                for half in [&STEP_GROUPS[..STEP_GROUPS.len() / 2], &STEP_GROUPS[STEP_GROUPS.len() / 2..]] {
                    ui.vertical(|ui| {
                        ui.set_width(210.0);
                        for (group, kinds) in half {
                            ui.label(theme::faint_label(*group));
                            for k in kinds.iter().filter(|k| ctx.steps.get(**k).is_some()) {
                                let (rect, resp) = ui.allocate_exact_size(egui::vec2(210.0, 24.0), egui::Sense::click());
                                let p = ui.painter_at(rect);
                                if resp.hovered() {
                                    p.rect_filled(rect, 3.0, theme::BG_HOVER);
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                p.circle_filled(egui::pos2(rect.left() + 10.0, rect.center().y), 3.5, step_color(k));
                                p.text(egui::pos2(rect.left() + 20.0, rect.center().y), egui::Align2::LEFT_CENTER, step_label(k), egui::FontId::proportional(12.5), theme::TEXT);
                                if resp.clicked() {
                                    added = Some(k.to_string());
                                    ui.close();
                                }
                            }
                            ui.add_space(4.0);
                        }
                    });
                }
            });
        });
    if let Some(k) = added
        && let Some(a) = steps.as_array_mut() {
            a.push(default_step(ctx, &k));
            let open_id = ui.make_persistent_id(("le_step_open", salt, a.len() - 1));
            ui.data_mut(|d| d.insert_temp(open_id, true));
            changed = true;
        }
    changed
}

// -------------------------------------------------------------------------------------------------------- triggers
pub(super) fn trigger_sentence(ctx: &Ctx, t: &Value) -> String {
    match t["kind"].as_str() {
        Some("talk") => {
            let mut names = vec![actor_name(ctx, t["actor"].as_i64().unwrap_or(0))];
            if let Some(extras) = t["extra_actors"].as_array() {
                for ea in extras {
                    if let Some(id) = ea.as_i64() {
                        names.push(actor_name(ctx, id));
                    }
                }
            }
            format!("When the hero talks to {}", names.join(" or "))
        }
        Some("step_on") => format!("When the hero walks into {}", exit_name(ctx, t["map"].as_i64().unwrap_or(-1), t["locator"].as_i64().unwrap_or(-1))),
        _ => "When the level loads".into(),
    }
}

fn trigger_ui(ui: &mut egui::Ui, ctx: &Ctx, t: &mut Value, salt: &str) -> bool {
    if !t.is_object() {
        *t = json!({"kind": "enter"});
    }
    let mut changed = false;
    let mut kind = t["kind"].as_str().unwrap_or("enter").to_string();
    ui.horizontal_wrapped(|ui| {
        if let Some(pick) = crate::ui::icons::segmented(
            ui,
            &[
                ("On level load", kind == "enter", true, "Runs when the hero enters this level"),
                ("Talk to character", kind == "talk", true, "Runs when pressing A on a character or prop"),
                ("Walk into exit / area", kind == "step_on", true, "Runs when stepping into an exit or trigger volume"),
            ],
        ) {
            kind = match pick {
                0 => "enter".into(),
                1 => "talk".into(),
                _ => "step_on".into(),
            };
            changed = true;
        }
    });
    t["kind"] = json!(kind);
    ui.add_space(4.0);
    match kind.as_str() {
        "talk" => {
            if t.get("actor").is_none() {
                t["actor"] = json!(ctx.actors.get(1).map(|a| a.0).unwrap_or(0));
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::dim_label("Character"));
                let mut a = t["actor"].as_i64().unwrap_or(0);
                changed |= actor_pick(ui, ctx, &mut a, &format!("{salt}/ta"));
                t["actor"] = json!(a);
            });
            let mut extras: Vec<i64> = t["extra_actors"]
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_i64()).collect())
                .unwrap_or_default();
            let primary = t["actor"].as_i64().unwrap_or(0);
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::faint_label("Also triggers on:"));
                let mut remove_idx = None;
                for (ei, &id) in extras.iter().enumerate() {
                    if crate::ui::widgets::btn_small(ui, &format!("{} \u{00d7}", actor_name(ctx, id)))
                        .on_hover_text("Click to remove this extra actor from the talk trigger")
                        .clicked()
                    {
                        remove_idx = Some(ei);
                    }
                }
                if let Some(ri) = remove_idx {
                    extras.remove(ri);
                    t["extra_actors"] = json!(extras);
                    changed = true;
                }
                let mut add_id: Option<i64> = None;
                egui::ComboBox::from_id_salt(("le_extra_actor", salt))
                    .selected_text("+ Add actor")
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        for (id, label) in &ctx.actors {
                            if *id == 0 || *id == primary || extras.contains(id) {
                                continue;
                            }
                            if ui.selectable_label(false, label).clicked() {
                                add_id = Some(*id);
                            }
                        }
                    });
                if let Some(id) = add_id {
                    extras.push(id);
                    t["extra_actors"] = json!(extras);
                    changed = true;
                }
            });
            ui.label(theme::faint_label("Replaces the character's normal talk. Add extra actors to share one event across a prop and an invisible talk hitbox."));
        }
        "step_on" => {
            if t.get("map").is_none()
                && let Some((m, l, _)) = ctx.exits.first()
            {
                t["map"] = json!(m);
                t["locator"] = json!(l);
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::dim_label("Exit / area"));
                let (mut m, mut l) = (t["map"].as_i64().unwrap_or(-1), t["locator"].as_i64().unwrap_or(-1));
                if exit_pick(ui, ctx, &mut m, &mut l, salt) {
                    t["map"] = json!(m);
                    t["locator"] = json!(l);
                    changed = true;
                }
            });
            ui.label(theme::faint_label(
                "Runs this event instead of leaving the level. For an invisible trigger zone, add an exit (Add \u{2192} Exit) with a unique locator.",
            ));
        }
        _ => {
            ui.label(theme::faint_label("Runs every time the hero arrives here, after the screen fades in. Add a condition below to play it once."));
        }
    }
    changed
}

// ------------------------------------------------------------------------------------------------------- loading
pub(super) fn ensure(app: &mut ViewerApp, scene: &Scene) {
    let root = app.dirs.root.clone();
    let le = &mut app.panels.editor.level_events;
    if le.catalog.is_none() && le.queue.iter().all(|q| q.0 != "catalog") && le.job_kind != "catalog" {
        queue(le, "catalog", "Reading step list", "tools.level_events", vec!["steps".into()]);
        queue(le, "bgm", "Reading music list", "tools.level_music", vec!["bgm-list".into()]);
        queue(le, "stages", "Reading battle stages", "tools.level_music", vec!["stages".into(), "--mod".into(), mod_dir(&root)]);
        queue(le, "bg2d", "Reading 2D backdrops", "tools.level_music", vec!["bg2d-list".into(), "--mod".into(), mod_dir(&root)]);
    }
    if le.for_level != scene.id {
        le.note(None, 0);
        let left = std::mem::replace(&mut le.for_level, scene.id.clone());
        let history = std::mem::take(&mut le.history);
        le.histories.insert(left, history);
        let doc = read_doc(&events_file(&root, &scene.id)).unwrap_or_else(empty_doc);
        // compiled into mod/ before: as recorded; never compiled: only an empty doc counts as "in the game"
        le.built = read_doc(&built_file(&root, &scene.id)).or_else(|| is_empty_doc(&doc).then(|| doc.clone()));
        // steps from before only fit the file they were made in
        le.history = le.histories.remove(&scene.id).filter(|h| h.is_at(|d| *d == doc)).unwrap_or_default();
        le.level_steps = usize::MAX;
        le.on_disk = Some(doc.clone());
        le.doc = Some(doc);
        le.battle = None;
        le.music = None;
        le.mus_story = true;
        le.sel = None;
        le.retail_sel = None;
        le.boss = None;
        le.msg.clear();
        queue(le, "music", "Reading level music", "tools.level_music", vec!["music-get".into(), scene.id.clone(), "--mod".into(), mod_dir(&root)]);
        queue(le, "battle", "Reading battle stage", "tools.level_music", vec!["get".into(), scene.id.clone(), "--mod".into(), mod_dir(&root)]);
    }
}

/// Compile the events: `stage` = into mod/ (Save to mod), otherwise only check that the script compiles.
pub(super) fn build(le: &mut LevelEvents, root: &std::path::Path, stage: bool) {
    let mut args = vec!["build".into(), le.for_level.clone(), "--mod".into(), mod_dir(root)];
    if stage {
        args.push("--stage".into());
        le.building = le.doc.clone();
    }
    le.msg = if stage { "Saving events\u{2026}" } else { "Checking\u{2026}" }.into();
    queue(le, if stage { "build" } else { "check" }, if stage { "Saving events" } else { "Checking events" }, "tools.level_events", args);
}

/// Back to what the mod has.
pub(super) fn discard(le: &mut LevelEvents) {
    if let Some(b) = le.built.clone() {
        le.doc = Some(b);
    }
    if let Some(m) = &le.music {
        le.mus_day = m["bgm"].as_i64().unwrap_or(0);
        le.mus_night = m["night"].as_i64().unwrap_or(-1);
    }
    if let Some(b) = &le.battle {
        le.battle_pick = b["stage"].as_i64().unwrap_or(0);
        le.bg2d_pick = b["bg2d"].as_i64().filter(|b| *b != 255).unwrap_or(-1);
    }
}

// --------------------------------------------------------------------------------------------------- templates
fn templates_menu(ui: &mut egui::Ui, le: &mut LevelEvents, ctx: &Ctx) {
    let doc = le.doc.as_mut().expect("doc");
    let npc = ctx.actors.get(1).map(|a| a.0);
    let mut new_ev: Option<Value> = None;
    let btn = ui
        .add(
            egui::Button::new(egui::RichText::new("+ New event    ").color(theme::ACCENT).strong())
                .fill(theme::BG_RAISED)
                .stroke(egui::Stroke::new(1.0, theme::BORDER)),
        )
        .on_hover_text("Start from a ready-made event");
    {
        let c = egui::pos2(btn.rect.right() - 10.0, btn.rect.center().y + 1.0);
        ui.painter().add(egui::Shape::convex_polygon(
            vec![c + egui::vec2(-3.5, -2.0), c + egui::vec2(3.5, -2.0), c + egui::vec2(0.0, 2.5)],
            theme::ACCENT,
            egui::Stroke::NONE,
        ));
    }
    egui::Popup::from_toggle_button_response(&btn)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(310.0);
            let item = |ui: &mut egui::Ui, id_salt: &str, title: &str, what: &str, enabled: bool, disabled_reason: &str| -> bool {
                let w = ui.available_width().max(296.0);
                let title_col = if enabled { theme::TEXT } else { theme::TEXT_FAINT };
                let desc_text = if enabled { what } else { disabled_reason };
                let desc_col = if enabled { theme::TEXT_DIM } else { theme::TEXT_FAINT };
                let title_galley = ui.painter().layout(title.to_string(), egui::FontId::proportional(13.0), title_col, w - 16.0);
                let desc_galley = ui.painter().layout(desc_text.to_string(), egui::FontId::proportional(11.0), desc_col, w - 16.0);
                let h = (title_galley.size().y + desc_galley.size().y + 14.0).max(40.0);
                let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
                let resp = ui.interact(rect, ui.make_persistent_id(("le_tpl", id_salt)), if enabled { egui::Sense::click() } else { egui::Sense::hover() });
                let p = ui.painter_at(rect);
                if enabled && resp.hovered() {
                    p.rect_filled(rect, 4.0, theme::BG_HOVER);
                    p.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, theme::ACCENT_DIM), egui::StrokeKind::Inside);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                p.galley(egui::pos2(rect.left() + 8.0, rect.top() + 5.0), title_galley.clone(), title_col);
                p.galley(egui::pos2(rect.left() + 8.0, rect.top() + 7.0 + title_galley.size().y), desc_galley, desc_col);
                ui.add_space(2.0);
                enabled && resp.clicked()
            };
            if item(
                ui,
                "boss",
                "Boss fight",
                "Talk to a character, fight, and they are gone afterwards. Can open an exit too.",
                npc.is_some(),
                "Needs at least one character in this level.",
            ) {
                le.boss = Some(BossForm { actor: npc.unwrap_or(0), exit: None, scenario: 304 });
                ui.close();
            }
            if item(
                ui,
                "talk",
                "Talk to a character",
                "Your own dialogue and actions instead of their normal talk.",
                npc.is_some(),
                "Needs at least one character in this level.",
            ) {
                let a = npc.unwrap_or(0);
                new_ev = Some(json!({"name": format!("Talk to {}", actor_name(ctx, a)), "trigger": {"kind": "talk", "actor": a}, "only_if": [],
                    "steps": [{"do": "turn", "who": a, "to": 0}, {"do": "say", "actor": a, "block": ""}]}));
                ui.close();
            }
            if item(
                ui,
                "enter",
                "Cutscene when arriving",
                "Plays when the hero enters the level, once (a flag remembers it).",
                true,
                "",
            ) {
                let f = new_flag(&ctx.root, "Arrival cutscene seen");
                let mut steps = vec![json!({"do": "wait", "frames": 15}), json!({"do": "shake", "power": 0.3, "speed": 5.0, "frames": 20})];
                if let Some(a) = npc {
                    steps.push(json!({"do": "say", "actor": a, "block": ""}));
                }
                steps.push(json!({"do": "set_flag", "flag": f, "value": 1}));
                new_ev = Some(json!({"name": "Arrival cutscene", "trigger": {"kind": "enter"}, "only_if": [{"flag": f, "op": "==", "value": 0}], "steps": steps}));
                ui.close();
            }
            if item(
                ui,
                "step_on",
                "Trigger area",
                "Something happens when the hero walks into an exit or area.",
                !ctx.exits.is_empty(),
                "Needs at least one exit in this level.",
            ) {
                let (m, l, _) = ctx.exits[0].clone();
                new_ev = Some(json!({"name": "Trigger area", "trigger": {"kind": "step_on", "map": m, "locator": l}, "only_if": [], "steps": [{"do": "shake", "power": 0.3, "speed": 5.0, "frames": 20}]}));
                ui.close();
            }
            ui.separator();
            if item(ui, "empty", "Empty event", "Start from nothing.", true, "") {
                let k = doc["events"].as_array().map(|a| a.len()).unwrap_or(0);
                new_ev = Some(json!({"name": format!("Event {}", k + 1), "trigger": {"kind": "enter"}, "only_if": [], "steps": []}));
                ui.close();
            }
        });
    if let Some(e) = new_ev {
        doc["events"].as_array_mut().map(|a| a.push(e));
        le.sel = doc["events"].as_array().map(|a| a.len() - 1);
        le.retail_sel = None;
        le.boss = None;
        le.tab = 0;
    }
}

fn boss_form(ui: &mut egui::Ui, le: &mut LevelEvents, ctx: &Ctx) {
    let Some(mut f) = le.boss.clone() else { return };
    section_card(ui, "TEMPLATE", "New boss fight", theme::ACCENT, |ui| {
        ui.label(theme::faint_label("Sets up three things at once: the talk event with the battle, a flag that remembers the win, and a rule that hides the boss once beaten."));
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            label_cell(ui, "Boss");
            actor_pick(ui, ctx, &mut f.actor, "boss_actor");
        });
        ui.horizontal_wrapped(|ui| {
            label_cell(ui, "Battle #");
            ui.add(egui::DragValue::new(&mut f.scenario).range(0..=311))
                .on_hover_text("Row of gamecmn/scenario_battle: which monsters are fought. 304 is a Slime (checked in the emulator). Enemies, place and music can be customized on the battle step afterwards.");
        });
        ui.horizontal_wrapped(|ui| {
            label_cell(ui, "Opens exit");
            let cur = f.exit.map(|(m, l)| exit_name(ctx, m, l)).unwrap_or_else(|| "none".into());
            egui::ComboBox::from_id_salt("boss_exit").selected_text(cur).width(220.0).show_ui(ui, |ui| {
                if ui.selectable_label(f.exit.is_none(), "none").clicked() {
                    f.exit = None;
                }
                for (m, l, n) in &ctx.exits {
                    if ui.selectable_label(f.exit == Some((*m, *l)), n).clicked() {
                        f.exit = Some((*m, *l));
                    }
                }
            });
        })
        .response
        .on_hover_text("This exit does nothing until the boss is beaten");
        ui.add_space(10.0);
        let mut create = false;
        let mut cancel = false;
        ui.horizontal(|ui| {
            create = ui.add(theme::filled_button("Create boss fight", theme::ACCENT)).clicked();
            cancel = crate::ui::widgets::btn(ui, "Cancel").clicked();
        });
        if cancel {
            le.boss = None;
            return;
        }
        if create {
            let name = actor_name(ctx, f.actor);
            let flag = new_flag(&ctx.root, &format!("{name} defeated"));
            let doc = le.doc.as_mut().expect("doc");
            doc["events"].as_array_mut().map(|a| {
                a.push(json!({"name": format!("Fight {name}"), "trigger": {"kind": "talk", "actor": f.actor},
                    "only_if": [{"flag": flag, "op": "==", "value": 0}],
                    "steps": [{"do": "turn", "who": f.actor, "to": 0}, {"do": "say", "actor": f.actor, "block": ""},
                              {"do": "shake", "power": 0.4, "speed": 5.0, "frames": 20},
                              {"do": "battle", "scenario": f.scenario, "win_flag": flag, "win_value": 1}]}))
            });
            doc["conditions"].as_array_mut().map(|a| {
                a.retain(|c| c["actor"].as_i64() != Some(f.actor));
                a.push(json!({"actor": f.actor, "visible_if": [{"flag": flag, "op": "==", "value": 0}]}))
            });
            if let Some((m, l)) = f.exit {
                doc["exits"].as_array_mut().map(|a| {
                    a.retain(|x| !(x["map"].as_i64() == Some(m) && x["locator"].as_i64() == Some(l)));
                    a.push(json!({"map": m, "locator": l, "works_if": [{"flag": flag, "op": "!=", "value": 0}]}))
                });
            }
            le.sel = doc["events"].as_array().map(|a| a.len() - 1);
            le.retail_sel = None;
            le.boss = None;
            return;
        }
        le.boss = Some(f);
    });
}

// ---------------------------------------------------------------------------------------------------- the window
/// Levels with an event that turns the flag on: by a step of its own, or by winning its battle.
pub(crate) fn levels_turning_on(root: &std::path::Path, flag: i64) -> Vec<String> {
    fn on(v: &Value, flag: i64) -> bool {
        match v {
            Value::Object(o) => {
                let is = |k: &str| o.get(k).and_then(Value::as_i64) == Some(flag);
                let not_off = |k: &str| o.get(k).and_then(Value::as_i64) != Some(0);
                (o.get("do").and_then(Value::as_str) == Some("set_flag") && is("flag") && not_off("value"))
                    || (is("win_flag") && not_off("win_value"))
                    || o.values().any(|x| on(x, flag))
            }
            Value::Array(a) => a.iter().any(|x| on(x, flag)),
            _ => false,
        }
    }
    let mut out = Vec::new();
    for e in std::fs::read_dir(root.join("editor_projects").join("events")).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(level) = name.strip_suffix(".json").filter(|n| !n.ends_with(".built")) else { continue };
        if std::fs::read_to_string(e.path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|v| on(&v, flag)) {
            out.push(level.to_string());
        }
    }
    out.sort();
    out
}

pub(crate) fn open_window(app: &mut ViewerApp, sel: Option<usize>, tab: u8) {
    let le = &mut app.panels.editor.level_events;
    le.window = true;
    le.tab = tab;
    if sel.is_some() {
        le.sel = sel;
        le.retail_sel = None;
    }
    le.boss = None;
}

fn event_card(ui: &mut egui::Ui, ctx: &Ctx, e: &Value, selected: bool, i: usize) -> egui::Response {
    let fill = if selected { theme::BG_SELECT } else { theme::BG_RAISED };
    let tkind = e["trigger"]["kind"].as_str().unwrap_or("enter");
    let stripe = trigger_color(tkind);
    let r = egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, if selected { theme::ACCENT } else { theme::BORDER }))
        .corner_radius(5.0)
        .inner_margin(egui::Margin { left: 10, right: 8, top: 6, bottom: 6 })
        .show(ui, |ui| {
            ui.set_width((ui.available_width()).max(160.0));
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(egui::RichText::new(e["name"].as_str().unwrap_or("Event")).strong().color(theme::TEXT).size(12.5)).truncate());
            });
            ui.add(egui::Label::new(theme::faint_label(trigger_sentence(ctx, &e["trigger"]))).truncate());
            let n = e["steps"].as_array().map(|a| a.len()).unwrap_or(0);
            let only = e["only_if"].as_array().map(|a| !a.is_empty()).unwrap_or(false);
            ui.label(
                egui::RichText::new(format!(
                    "{n} step{}{}",
                    if n == 1 { "" } else { "s" },
                    if only { " \u{b7} conditional" } else { "" }
                ))
                .color(theme::TEXT_FAINT)
                .size(10.5),
            );
        });
    let bar = egui::Rect::from_min_size(
        egui::pos2(r.response.rect.left() + 1.0, r.response.rect.top() + 3.0),
        egui::vec2(3.0, (r.response.rect.height() - 6.0).max(4.0)),
    );
    ui.painter().rect_filled(bar, 1.5, stripe);
    let resp = ui.interact(r.response.rect, ui.scope_id().with(("ev_card", i)), egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn retail_event_card(ui: &mut egui::Ui, ev: &crate::ui::panels::retail_events::RetailEvent, selected: bool, i: usize) -> egui::Response {
    let fill = if selected { theme::BG_SELECT } else { theme::BG_PANEL };
    let col = retail_kind_color(ev.kind);
    let r = egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, if selected { theme::ACCENT } else { theme::BORDER }))
        .corner_radius(5.0)
        .inner_margin(egui::Margin { left: 8, right: 8, top: 5, bottom: 5 })
        .show(ui, |ui| {
            ui.set_width((ui.available_width()).max(160.0));
            ui.horizontal(|ui| {
                badge_pill(ui, ev.kind.badge(), col);
                ui.add(egui::Label::new(egui::RichText::new(&ev.function).strong().color(theme::TEXT).size(12.0)).truncate());
            });
            ui.add(egui::Label::new(theme::faint_label(&ev.summary_line)).truncate());
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{}{} \u{b7} L{}",
                        ev.area,
                        if ev.is_modded { " (mod)" } else { "" },
                        ev.line
                    ))
                    .color(theme::TEXT_FAINT)
                    .size(10.0),
                );
                if !ev.for_this_level {
                    ui.label(egui::RichText::new("\u{b7} shared area").color(theme::TEXT_FAINT).size(10.0));
                }
            });
        });
    let resp = ui.interact(r.response.rect, ui.scope_id().with(("retail_ev_card", i)), egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub(super) fn window(app: &mut ViewerApp, ectx: &egui::Context, scene: &Scene) {
    if !app.panels.editor.level_events.window {
        return;
    }
    ensure(app, scene);
    let root = app.dirs.root.clone();
    let level_name = app
        .panels
        .editor
        .level_tools
        .settings_edit
        .as_ref()
        .map(|s| s.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| crate::ui::panels::level_kind::readable_level(&scene.id, false));
    let scene_actor_ids: Vec<i64> = scene
        .objects
        .iter()
        .filter(|o| !o.deleted && o.kind == "actor")
        .filter_map(|o| o.props.iter().find(|p| p.name == "entity id").map(|p| p.value))
        .collect();
    let retail = crate::ui::panels::retail_events::for_level(&root, &scene.id, &scene_actor_ids);

    let mut open = true;
    let mut jump_script: Option<(String, usize, String)> = None;
    let mut save_now = false;
    let le = &mut app.panels.editor.level_events;
    let ctx = scene_ctx(le, scene, &root);
    crate::ui::window::AppWindow::floating("level_events_window", "Events")
        .subtitle(level_name.clone())
        .size(980.0, 660.0)
        .min_size(680.0, 420.0)
        .show(ectx, &mut open, |ui| {
            if le.catalog.is_none() || le.doc.is_none() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(theme::faint_label("Loading events\u{2026}"));
                });
                return;
            }
            if let Some(area) = le.catalog.as_ref().and_then(|c| c["area"].as_str())
                && !area.is_empty()
                && root.join("build").join("script_edits").join(area).join("edit.nut").is_file()
            {
                egui::Frame::NONE
                    .fill(egui::Color32::from_rgba_unmultiplied(245, 180, 60, 22))
                    .stroke(egui::Stroke::new(1.0, theme::WARN))
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "Manual script edits exist for script/{area}.pack (Scripts panel) \u{2014} building custom Level Events here will overwrite those edits."
                            ))
                            .color(theme::WARN)
                            .size(11.5),
                        );
                    });
                ui.add_space(4.0);
            }
            let (ne, nr, nf) = {
                let d = le.doc.as_ref().unwrap();
                (
                    d["events"].as_array().map(|a| a.len()).unwrap_or(0),
                    d["conditions"].as_array().map(|a| a.len()).unwrap_or(0) + d["exits"].as_array().map(|a| a.len()).unwrap_or(0),
                    ctx.flags.len(),
                )
            };
            let n_retail_here = retail.events.iter().filter(|e| e.for_this_level).count();
            let ev_tab_lbl = if n_retail_here > 0 {
                format!("Events  ({ne} + {n_retail_here} in-game)")
            } else {
                format!("Events  ({ne})")
            };
            let rules_tab_lbl = format!("Rules  ({nr})");
            let flags_tab_lbl = format!("Flags  ({nf})");

            // Top bar: segmented tabs + Check / Save to mod actions
            ui.horizontal(|ui| {
                if let Some(pick) = crate::ui::icons::segmented(
                    ui,
                    &[
                        (&ev_tab_lbl, le.tab == 0, true, "Custom & in-game events for this level"),
                        (&rules_tab_lbl, le.tab == 1, true, "Character visibility and conditional exits"),
                        (&flags_tab_lbl, le.tab == 2, true, "Named game flags shared across levels"),
                    ],
                ) {
                    le.tab = pick as u8;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let pending = events_pending(le);
                    let is_busy = busy(le);
                    if ui
                        .add_enabled(
                            !is_busy && pending,
                            if pending { theme::filled_button("Save to mod", theme::ACCENT) } else { egui::Button::new("Save to mod") },
                        )
                        .on_hover_text("Compile custom events and write them into mod/romfs/script/")
                        .clicked()
                    {
                        save_now = true;
                    }
                    if ui
                        .add_enabled(!is_busy, egui::Button::new("Check"))
                        .on_hover_text("Test-compile the area script without modifying mod/")
                        .clicked()
                    {
                        build(le, &root, false);
                    }
                    let (dot_col, status_txt) = if pending {
                        (theme::ACCENT, "Unsaved edits")
                    } else {
                        (theme::OK, "In sync")
                    };
                    ui.label(egui::RichText::new(format!("\u{25cf} {status_txt}")).color(dot_col).size(11.5));
                });
            });
            if !le.msg.is_empty() || le.job.running() {
                ui.add_space(2.0);
                let (t, c) = if le.job.running() {
                    (format!("{}\u{2026}", le.job.label), theme::TEXT_DIM)
                } else {
                    (le.msg.clone(), if le.msg.starts_with("Failed") { theme::ERR } else { theme::OK })
                };
                ui.label(egui::RichText::new(t).color(c).small());
            }
            ui.separator();
            match le.tab {
                1 => rules_tab(ui, le, &ctx),
                2 => flags_tab(ui, le, &ctx),
                _ => events_tab(ui, le, &ctx, &retail, &mut jump_script),
            }
        });
    after_ctx(le, ctx);
    app.panels.editor.note_events(crate::ui::history::control(ectx));
    if !open {
        app.panels.editor.level_events.window = false;
    }
    if save_now {
        app.panels.editor.save_to_mod(&root);
    }
    if let Some((area, line, func)) = jump_script {
        app.open_script_at(&area, line, &func);
    }
}

fn events_tab(
    ui: &mut egui::Ui,
    le: &mut LevelEvents,
    ctx: &Ctx,
    retail: &crate::ui::panels::retail_events::LevelRetailEvents,
    jump_script: &mut Option<(String, usize, String)>,
) {
    let total_w = ui.available_width();
    let h = ui.available_height();
    let left_w = 260.0_f32.min((total_w * 0.34).max(210.0));
    let right_w = (total_w - left_w - 18.0).max(320.0);

    // Auto-select the first event if nothing is selected so the right pane isn't blank
    let custom_count = le.doc.as_ref().and_then(|d| d["events"].as_array()).map(|a| a.len()).unwrap_or(0);
    if le.boss.is_none() && le.sel.is_none() && le.retail_sel.is_none() {
        if custom_count > 0 {
            le.sel = Some(0);
        } else if !retail.events.is_empty() {
            le.retail_sel = Some(0);
        }
    }

    ui.horizontal_top(|ui| {
        // ---- Left sidebar: Custom Events + Real In-Game Events
        ui.vertical(|ui| {
            ui.set_width(left_w);
            ui.set_max_width(left_w);
            ui.set_min_height(h);
            templates_menu(ui, le, ctx);
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .id_salt("le_ev_list")
                .max_height((h - 36.0).max(120.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(left_w - 8.0);
                    let doc = le.doc.as_ref().unwrap();
                    let n = doc["events"].as_array().map(|a| a.len()).unwrap_or(0);
                    ui.label(egui::RichText::new(format!("CUSTOM EVENTS ({n})")).color(theme::TEXT_FAINT).size(10.5).strong());
                    ui.add_space(3.0);
                    if n == 0 {
                        ui.label(theme::faint_label("No custom events yet. Use “+ New event” above to add one."));
                    }
                    let mut pick_custom = None;
                    for i in 0..n {
                        if event_card(ui, ctx, &doc["events"][i], le.sel == Some(i) && le.boss.is_none(), i).clicked() {
                            pick_custom = Some(i);
                        }
                        ui.add_space(4.0);
                    }
                    if let Some(i) = pick_custom {
                        le.sel = Some(i);
                        le.retail_sel = None;
                        le.boss = None;
                        le.confirm_delete = None;
                    }

                    // Real in-game script events
                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);
                    let here_cnt = retail.events.iter().filter(|e| e.for_this_level).count();
                    let all_cnt = retail.events.len();
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "IN-GAME EVENTS ({})",
                                if le.show_all_area_events { all_cnt } else { here_cnt }
                            ))
                            .color(theme::TEXT_FAINT)
                            .size(10.5)
                            .strong(),
                        );
                        if all_cnt > here_cnt {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let lbl = if le.show_all_area_events { "This level only" } else { "Show all area" };
                                if crate::ui::widgets::btn_small(ui, &lbl).on_hover_text("Toggle between events targeting this level vs all events in shared area scripts").clicked() {
                                    le.show_all_area_events = !le.show_all_area_events;
                                }
                            });
                        }
                    });
                    ui.add_space(3.0);
                    if retail.events.is_empty() {
                        ui.label(theme::faint_label("No area script events found for this level."));
                    } else {
                        let mut pick_retail = None;
                        for (idx, ev) in retail.events.iter().enumerate() {
                            if !le.show_all_area_events && !ev.for_this_level {
                                continue;
                            }
                            if retail_event_card(ui, ev, le.retail_sel == Some(idx) && le.boss.is_none() && le.sel.is_none(), idx).clicked() {
                                pick_retail = Some(idx);
                            }
                            ui.add_space(4.0);
                        }
                        if let Some(idx) = pick_retail {
                            le.retail_sel = Some(idx);
                            le.sel = None;
                            le.boss = None;
                            le.confirm_delete = None;
                        }
                    }
                });
        });

        ui.separator();

        // ---- Right editor / inspector pane (strictly clamped to right_w so nothing clips!)
        ui.vertical(|ui| {
            ui.set_width(right_w);
            ui.set_max_width(right_w);
            egui::ScrollArea::vertical()
                .id_salt("le_ev_body")
                .max_height(h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width((right_w - 14.0).max(280.0));
                    ui.set_max_width((right_w - 14.0).max(280.0));
                    if le.boss.is_some() {
                        boss_form(ui, le, ctx);
                        return;
                    }
                    let n = le.doc.as_ref().unwrap()["events"].as_array().map(|a| a.len()).unwrap_or(0);
                    if let Some(i) = le.sel.filter(|i| *i < n) {
                        event_editor(ui, le, ctx, i);
                        return;
                    }
                    if let Some(ri) = le.retail_sel.and_then(|idx| retail.events.get(idx)) {
                        retail_event_inspector(ui, le, ctx, ri, jump_script);
                        return;
                    }
                    ui.add_space(28.0);
                    ui.vertical_centered(|ui| {
                        ui.label(egui::RichText::new("Select an event on the left, or click “+ New event” to create one.").color(theme::TEXT_DIM));
                    });
                });
        });
    });
}

fn retail_event_inspector(
    ui: &mut egui::Ui,
    le: &mut LevelEvents,
    ctx: &Ctx,
    ev: &crate::ui::panels::retail_events::RetailEvent,
    jump_script: &mut Option<(String, usize, String)>,
) {
    let col = retail_kind_color(ev.kind);
    ui.horizontal_wrapped(|ui| {
        badge_pill(ui, ev.kind.badge(), col);
        ui.label(egui::RichText::new(&ev.display_name).color(theme::TEXT).size(16.0).strong());
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(theme::faint_label(format!(
            "script/{}{} \u{b7} line {} \u{b7} {}",
            ev.area,
            if ev.is_modded { " (modded)" } else { " (retail)" },
            ev.line,
            if ev.for_this_level { "Targets this level" } else { "Shared area script" }
        )));
    });
    ui.add_space(8.0);

    // Quick actions
    ui.horizontal_wrapped(|ui| {
        if ui
            .add(theme::filled_button("Open in Scripts \u{2192}", theme::ACCENT))
            .on_hover_text(format!("Jump to {} (line {}) in the Scripts code editor", ev.function, ev.line))
            .clicked()
        {
            *jump_script = Some((ev.area.clone(), ev.line, ev.function.clone()));
        }
        use crate::ui::panels::retail_events::RetailEventKind as K;
        let can_override = matches!(ev.kind, K::Enter | K::Talk | K::Exit);
        if can_override
            && crate::ui::widgets::btn(ui, "Create custom override event")
                .on_hover_text("Create a visual custom event in this level that hooks the same trigger (runs before the retail handler)")
                .clicked()
        {
            let doc = le.doc.as_mut().unwrap();
            let new_ev = match ev.kind {
                K::Talk => {
                    let a = ev
                        .actors
                        .first()
                        .copied()
                        .or_else(|| ctx.actors.get(1).map(|x| x.0))
                        .unwrap_or(0);
                    json!({
                        "name": format!("Custom talk ({})", actor_name(ctx, a)),
                        "trigger": {"kind": "talk", "actor": a},
                        "only_if": [],
                        "steps": [{"do": "turn", "who": a, "to": 0}, {"do": "say", "actor": a, "block": ""}]
                    })
                }
                K::Exit => {
                    let (m, l) = ctx.exits.first().map(|x| (x.0, x.1)).unwrap_or((-1, -1));
                    json!({
                        "name": "Custom exit trigger",
                        "trigger": {"kind": "step_on", "map": m, "locator": l},
                        "only_if": [],
                        "steps": []
                    })
                }
                _ => json!({
                    "name": "Custom enter event",
                    "trigger": {"kind": "enter"},
                    "only_if": [],
                    "steps": []
                }),
            };
            doc["events"].as_array_mut().map(|a| a.push(new_ev));
            le.sel = doc["events"].as_array().map(|a| a.len() - 1);
            le.retail_sel = None;
        }
    });

    ui.add_space(10.0);
    section_card(ui, "SUMMARY", "What this in-game event does", col, |ui| {
        if ev.bullets.is_empty() {
            ui.label(theme::faint_label("See the Squirrel code below for exact logic."));
        } else {
            for b in &ev.bullets {
                ui.label(egui::RichText::new(format!("\u{2022}  {b}")).color(theme::TEXT).size(12.0));
            }
        }
        if !ev.flags.is_empty() || !ev.actors.is_empty() || !ev.battles.is_empty() {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for &f in ev.flags.iter().take(8) {
                    badge_pill(ui, &format!("Flag #{f}"), theme::INFO);
                }
                for &a in ev.actors.iter().take(6) {
                    badge_pill(ui, &actor_name(ctx, a), egui::Color32::from_rgb(0x6d, 0xb3, 0xf2));
                }
                for &b in ev.battles.iter().take(4) {
                    badge_pill(ui, &format!("Battle #{b}"), egui::Color32::from_rgb(0xe0, 0x6c, 0x75));
                }
            });
        }
    });

    ui.add_space(10.0);
    section_card(ui, "SCRIPT", "Decompiled Squirrel (read-only preview)", theme::TEXT_DIM, |ui| {
        egui::Frame::new()
            .fill(theme::BG_INPUT)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::horizontal().id_salt(("le_retail_code", &ev.area, &ev.function)).show(ui, |ui| {
                    for (idx, line) in ev.code.lines().take(160).enumerate() {
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [34.0, 15.0],
                                egui::Label::new(
                                    egui::RichText::new(format!("{}", ev.line + idx))
                                        .monospace()
                                        .color(theme::TEXT_FAINT)
                                        .size(11.0),
                                ),
                            );
                            ui.label(crate::ui::highlight_line(line, crate::ui::Lang::Nut));
                        });
                    }
                    let total = ev.code.lines().count();
                    if total > 160 {
                        ui.label(theme::faint_label(format!("\u{2026} {} more lines — click “Open in Scripts” to view all", total - 160)));
                    }
                });
            });
    });
}

fn event_editor(ui: &mut egui::Ui, le: &mut LevelEvents, ctx: &Ctx, i: usize) {
    use crate::ui::icons::{icon_button, Icon};
    let mut delete = false;
    let mut duplicate = false;
    let confirming = le.confirm_delete == Some(i);
    let mut confirm = None;
    let show_code = &mut le.show_code_preview;
    let preview_ev;
    {
        let e = &mut le.doc.as_mut().unwrap()["events"][i];
        // Clean event header: full-width editable name + Duplicate + Delete
        ui.horizontal(|ui| {
            let mut name = e["name"].as_str().unwrap_or("").to_string();
            let controls_w = if confirming { 135.0 } else { 68.0 };
            let name_w = (ui.available_width() - controls_w).max(120.0);
            let r = ui.add(
                egui::TextEdit::singleline(&mut name)
                    .font(egui::TextStyle::Heading)
                    .desired_width(name_w)
                    .hint_text("Event name"),
            );
            if r.changed() {
                e["name"] = json!(name);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if confirming {
                    if ui.add(theme::danger_button("Delete")).clicked() {
                        delete = true;
                    }
                    if crate::ui::widgets::btn_small(ui, "Keep").clicked() {
                        confirm = Some(None);
                    }
                } else {
                    if icon_button(ui, Icon::Delete, false, true, "Delete this event").clicked() {
                        confirm = Some(Some(i));
                    }
                    if icon_button(ui, Icon::Copy, false, true, "Duplicate this event").clicked() {
                        duplicate = true;
                    }
                }
            });
        });

        ui.add_space(8.0);
        let tkind = e["trigger"]["kind"].as_str().unwrap_or("enter").to_string();
        section_card(ui, "WHEN", "Trigger", trigger_color(&tkind), |ui| {
            trigger_ui(ui, ctx, &mut e["trigger"], &format!("ev{i}"));
        });

        ui.add_space(8.0);
        section_card(ui, "ONLY IF", "Conditions (optional)", theme::INFO, |ui| {
            conds_ui(ui, ctx, &mut e["only_if"], &format!("ev{i}/only"), "Always runs when triggered");
        });

        ui.add_space(8.0);
        let step_cnt = e["steps"].as_array().map(|a| a.len()).unwrap_or(0);
        section_card(ui, "THEN", &format!("Action steps ({step_cnt})"), theme::ACCENT, |ui| {
            steps_ui(ui, ctx, &mut e["steps"], &format!("ev{i}/steps"));
        });

        preview_ev = e.clone();
    }

    ui.add_space(8.0);
    egui::CollapsingHeader::new(theme::dim_label("Generated Squirrel preview"))
        .id_salt(("le_sq_prev", i))
        .default_open(*show_code)
        .show(ui, |ui| {
            *show_code = true;
            let pseudo = format_event_preview(&preview_ev);
            egui::Frame::new()
                .fill(theme::BG_INPUT)
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .corner_radius(4.0)
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for line in pseudo.lines() {
                        ui.label(crate::ui::highlight_line(line, crate::ui::Lang::Nut));
                    }
                });
        });
    ui.add_space(12.0);

    if let Some(c) = confirm {
        le.confirm_delete = c;
    }
    if duplicate {
        let mut cloned = preview_ev;
        let old = cloned["name"].as_str().unwrap_or("Event").to_string();
        cloned["name"] = json!(format!("{old} (copy)"));
        if let Some(a) = le.doc.as_mut().unwrap()["events"].as_array_mut() {
            a.insert(i + 1, cloned);
            le.sel = Some(i + 1);
        }
    } else if delete {
        le.doc.as_mut().unwrap()["events"].as_array_mut().map(|a| a.remove(i));
        le.sel = None;
        le.confirm_delete = None;
    }
}

/// Concise live Squirrel preview for a single custom event.
fn format_event_preview(e: &Value) -> String {
    let mut lines = Vec::new();
    let t = &e["trigger"];
    let hdr = match t["kind"].as_str().unwrap_or("enter") {
        "talk" => {
            let mut ids = vec![format!("rc_id == {}", t["actor"].as_i64().unwrap_or(0))];
            if let Some(ex) = t["extra_actors"].as_array() {
                for v in ex {
                    if let Some(id) = v.as_i64() {
                        ids.push(format!("rc_id == {id}"));
                    }
                }
            }
            format!("// Trigger: TrgRCommand  ({})", ids.join(" || "))
        }
        "step_on" => format!(
            "// Trigger: TrgMapJumpEvent  (map_id == {} && locator == {})",
            t["map"].as_i64().unwrap_or(0),
            t["locator"].as_i64().unwrap_or(0)
        ),
        _ => "// Trigger: OnBeginScene".to_string(),
    };
    lines.push(hdr);
    if let Some(conds) = e["only_if"].as_array().filter(|a| !a.is_empty()) {
        let expr: Vec<String> = conds
            .iter()
            .map(|c| {
                format!(
                    "GetGlobalGameFlag({}) {} {}",
                    c["flag"].as_i64().unwrap_or(0),
                    c["op"].as_str().unwrap_or("=="),
                    c["value"].as_i64().unwrap_or(0)
                )
            })
            .collect();
        lines.push(format!("if ({}) {{", expr.join(" && ")));
    }
    fn emit_steps(steps: &Value, ind: &str, out: &mut Vec<String>) {
        let Some(arr) = steps.as_array() else { return };
        for s in arr {
            let d = s["do"].as_str().unwrap_or("");
            match d {
                "say" => {
                    out.push(format!("{ind}IEMessageSetup({});", s["actor"].as_i64().unwrap_or(0)));
                    if let Some(b) = s["block"].as_str().filter(|b| !b.is_empty()) {
                        out.push(format!("{ind}IEChangeBlock(\"{b}\");"));
                    }
                    out.push(format!("{ind}MessageLoop(-1); MessageEnd();"));
                }
                "ask" => {
                    out.push(format!("{ind}IEMessageSetup({});", s["actor"].as_i64().unwrap_or(0)));
                    out.push(format!("{ind}if (MessageLoop(-1) == 0) {{"));
                    emit_steps(&s["yes"], &format!("{ind}    "), out);
                    out.push(format!("{ind}}} else {{"));
                    emit_steps(&s["no"], &format!("{ind}    "), out);
                    out.push(format!("{ind}}}"));
                }
                "sound" => {
                    let se = s["se"].as_i64().unwrap_or(264);
                    let stop = s["stop_after"].as_i64().unwrap_or(0);
                    if stop > 0 {
                        out.push(format!("{ind}local se = PlaySE({se}); WaitFrame({stop}); StopSE(se, 5);"));
                    } else {
                        out.push(format!("{ind}PlaySE({se});"));
                    }
                }
                "music" => out.push(format!("{ind}PlayBGM({}, 0);", s["bgm"].as_i64().unwrap_or(7))),
                "stop_music" => out.push(format!("{ind}StopBGM({});", s["frames"].as_i64().unwrap_or(20))),
                "shake" => out.push(format!("{ind}CameraShake({}, {}, {});", s["power"], s["speed"], s["frames"])),
                "flash" => out.push(format!("{ind}StartFadeOut(true, {}, {}); WaitAllFade(); StartFadeIn(true, {}, {}); WaitAllFade();", s["frames"], s["color"].as_i64().unwrap_or(2), s["frames"].as_i64().unwrap_or(4) * 2 + 2, s["color"].as_i64().unwrap_or(2))),
                "fade_out" => out.push(format!("{ind}StartFadeOut(true, {}, {}); WaitAllFade();", s["frames"], s["color"].as_i64().unwrap_or(1))),
                "fade_in" => out.push(format!("{ind}StartFadeIn(true, {}, {}); WaitAllFade();", s["frames"], s["color"].as_i64().unwrap_or(1))),
                "wait" => out.push(format!("{ind}WaitFrame({});", s["frames"].as_i64().unwrap_or(30))),
                "zoom" => out.push(format!("{ind}CameraSetFov({}, {});", s["zoom"], s["frames"])),
                "screen_effect" => out.push(format!("{ind}ScreenEffectChange({}, {});", s["effect"], s["frames"])),
                "turn" => out.push(format!("{ind}ActorTurnToActor(GetActorID({}), GetActorID({}), 10);", s["who"].as_i64().unwrap_or(0), s["to"].as_i64().unwrap_or(0))),
                "show" => out.push(format!("{ind}ActorSetVisible(GetActorID({}), true);", s["actor"].as_i64().unwrap_or(0))),
                "hide" => out.push(format!("{ind}ActorSetVisible(GetActorID({}), false);", s["actor"].as_i64().unwrap_or(0))),
                "set_flag" => out.push(format!("{ind}SetGlobalGameFlag({}, {});", s["flag"].as_i64().unwrap_or(0), s["value"].as_i64().unwrap_or(1))),
                "give_item" => out.push(format!("{ind}AddItem({}, {});", s["item"].as_i64().unwrap_or(1), s["count"].as_i64().unwrap_or(1))),
                "battle" => out.push(format!("{ind}StartScenarioBattle({});", s["scenario"].as_i64().unwrap_or(304))),
                "warp" => out.push(format!("{ind}LoadField({}, {}, {});", s["map"].as_i64().unwrap_or(0), s["locator"].as_i64().unwrap_or(0), s["color"].as_i64().unwrap_or(1))),
                "if" => {
                    out.push(format!("{ind}if (GetGlobalGameFlag({}) {} {}) {{", s["flag"].as_i64().unwrap_or(0), s["op"].as_str().unwrap_or("=="), s["value"].as_i64().unwrap_or(0)));
                    emit_steps(&s["then"], &format!("{ind}    "), out);
                    if s["else"].as_array().is_some_and(|a| !a.is_empty()) {
                        out.push(format!("{ind}}} else {{"));
                        emit_steps(&s["else"], &format!("{ind}    "), out);
                    }
                    out.push(format!("{ind}}}"));
                }
                "script" => out.push(format!("{ind}{}", s["code"].as_str().unwrap_or(""))),
                _ => {}
            }
        }
    }
    let has_cond = e["only_if"].as_array().is_some_and(|a| !a.is_empty());
    emit_steps(&e["steps"], if has_cond { "    " } else { "" }, &mut lines);
    if has_cond {
        lines.push("}".into());
    }
    lines.join("\n")
}

fn rules_tab(ui: &mut egui::Ui, le: &mut LevelEvents, ctx: &Ctx) {
    use crate::ui::icons::{icon_button, Icon};
    egui::ScrollArea::vertical().id_salt("le_rules").auto_shrink([false, false]).show(ui, |ui| {
        let doc = le.doc.as_mut().unwrap();
        section_card(ui, "CHARACTERS", "Visibility & behavior on level load", egui::Color32::from_rgb(0x6d, 0xb3, 0xf2), |ui| {
            ui.label(theme::faint_label("Checked each time the level loads. Hidden characters can't be seen or spoken to."));
            ui.add_space(6.0);
            let n = doc["conditions"].as_array().map(|a| a.len()).unwrap_or(0);
            let mut del = None;
            for i in 0..n {
                let c = &mut doc["conditions"][i];
                egui::Frame::new()
                    .fill(theme::BG_PANEL)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(5.0)
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        recess_widgets(ui);
                        ui.horizontal_wrapped(|ui| {
                            let mut a = c["actor"].as_i64().unwrap_or(0);
                            if actor_pick(ui, ctx, &mut a, &format!("rule_a{i}")) {
                                c["actor"] = json!(a);
                            }
                            ui.label(theme::dim_label("appears only while"));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if icon_button(ui, Icon::Delete, false, true, "Remove rule (always visible)").clicked() {
                                    del = Some(i);
                                }
                            });
                        });
                        ui.add_space(4.0);
                        conds_ui(ui, ctx, &mut c["visible_if"], &format!("rule_c{i}"), "always");
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            let mut banish = c.get("hide_locator").is_some_and(|v| !v.is_null());
                            if ui
                                .checkbox(&mut banish, "Banish to locator when hidden")
                                .on_hover_text(
                                    "Warps the hidden actor to an off-stage arrival locator (e.g. parked at y = -200) via ActorWarpToMapJumpLocatorID so no phantom talk bubble remains.",
                                )
                                .changed()
                            {
                                if banish {
                                    c["hide_locator"] = json!(29);
                                } else if let Some(obj) = c.as_object_mut() {
                                    obj.remove("hide_locator");
                                }
                            }
                            if banish {
                                let mut loc = c["hide_locator"].as_i64().unwrap_or(29);
                                if ui
                                    .add(egui::DragValue::new(&mut loc).range(0..=255).prefix("loc "))
                                    .on_hover_text("Arrival locator ID (trigger id = 256 + loc) placed underground at y = -200")
                                    .changed()
                                {
                                    c["hide_locator"] = json!(loc);
                                }
                            }
                            ui.add_space(8.0);
                            let mut lock = c["lock_facing"].as_bool().unwrap_or(false);
                            if ui
                                .checkbox(&mut lock, "Lock facing (don't turn when spoken to)")
                                .on_hover_text(
                                    "Calls ActorSetCtrlOption(actor, 2, true) on load so static props (portals, fountains, statues) never rotate toward the hero during interaction.",
                                )
                                .changed()
                            {
                                c["lock_facing"] = json!(lock);
                            }
                        });
                    });
                ui.add_space(4.0);
            }
            if let Some(i) = del {
                doc["conditions"].as_array_mut().map(|a| a.remove(i));
            }
            if ctx.actors.len() > 1 && crate::ui::widgets::btn(ui, "+ Add character rule").clicked() {
                let used: Vec<i64> = doc["conditions"].as_array().map(|a| a.iter().filter_map(|c| c["actor"].as_i64()).collect()).unwrap_or_default();
                let a = ctx.actors.iter().skip(1).find(|(id, _)| !used.contains(id)).map(|x| x.0).unwrap_or(ctx.actors[1].0);
                let f = ctx.flags.keys().next().copied().unwrap_or(0);
                doc["conditions"].as_array_mut().map(|v| v.push(json!({"actor": a, "visible_if": [{"flag": f, "op": "==", "value": 0}]})));
            }
        });

        ui.add_space(10.0);
        section_card(ui, "EXITS", "Conditional exits", egui::Color32::from_rgb(0xf0, 0x8a, 0x5d), |ui| {
            ui.label(theme::faint_label("Exits that stay blocked until conditions match (e.g. a dungeon gate opening after the boss)."));
            ui.add_space(6.0);
            let n = doc["exits"].as_array().map(|a| a.len()).unwrap_or(0);
            let mut del = None;
            for i in 0..n {
                let x = &mut doc["exits"][i];
                egui::Frame::new()
                    .fill(theme::BG_PANEL)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(5.0)
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        recess_widgets(ui);
                        ui.horizontal_wrapped(|ui| {
                            let (mut m, mut l) = (x["map"].as_i64().unwrap_or(-1), x["locator"].as_i64().unwrap_or(-1));
                            if exit_pick(ui, ctx, &mut m, &mut l, &format!("rule_x{i}")) {
                                x["map"] = json!(m);
                                x["locator"] = json!(l);
                            }
                            ui.label(theme::dim_label("works only while"));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if icon_button(ui, Icon::Delete, false, true, "Remove rule (always works)").clicked() {
                                    del = Some(i);
                                }
                            });
                        });
                        ui.add_space(4.0);
                        conds_ui(ui, ctx, &mut x["works_if"], &format!("rule_w{i}"), "always");
                    });
                ui.add_space(4.0);
            }
            if let Some(i) = del {
                doc["exits"].as_array_mut().map(|a| a.remove(i));
            }
            if !ctx.exits.is_empty() && crate::ui::widgets::btn(ui, "+ Add exit rule").clicked() {
                let (m, l, _) = ctx.exits[0].clone();
                let f = ctx.flags.keys().next().copied().unwrap_or(0);
                doc["exits"].as_array_mut().map(|v| v.push(json!({"map": m, "locator": l, "works_if": [{"flag": f, "op": "!=", "value": 0}]})));
            }
        });
    });
}

/// Every place a flag is named in a doc (conditions, steps, battle wins).
fn flag_uses(doc: &Value, flag: i64) -> usize {
    fn walk(v: &Value, flag: i64) -> usize {
        match v {
            Value::Object(o) => {
                let me = ["flag", "win_flag"].iter().filter(|k| o.get(**k).and_then(|x| x.as_i64()) == Some(flag)).count();
                me + o.values().map(|x| walk(x, flag)).sum::<usize>()
            }
            Value::Array(a) => a.iter().map(|x| walk(x, flag)).sum(),
            _ => 0,
        }
    }
    walk(doc, flag)
}

fn flags_tab(ui: &mut egui::Ui, le: &mut LevelEvents, ctx: &Ctx) {
    use crate::ui::icons::{icon_button, Icon};
    ui.label(theme::faint_label(
        "Flags are persistent switches saved with the player's save file. Name them here; new flags automatically pick numbers unused by retail scripts.",
    ));
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.add(theme::filled_button("+ New flag", theme::ACCENT)).clicked() {
            new_flag(&ctx.root, &format!("New flag {}", ctx.flags.len() + 1));
        }
        ui.add_space(8.0);
        ui.add(egui::TextEdit::singleline(&mut le.flag_filter).hint_text("Filter flags by name or number\u{2026}").desired_width(240.0));
        if !le.flag_filter.is_empty() && crate::ui::widgets::btn_small(ui, "Clear").clicked() {
            le.flag_filter.clear();
        }
    });
    ui.add_space(6.0);
    let q = le.flag_filter.trim().to_lowercase();
    let doc = le.doc.as_ref().unwrap();
    egui::ScrollArea::vertical().id_salt("le_flags").auto_shrink([false, false]).show(ui, |ui| {
        egui::Grid::new("le_flag_grid").num_columns(4).spacing([12.0, 6.0]).striped(true).show(ui, |ui| {
            ui.label(theme::faint_label("Name"));
            ui.label(theme::faint_label("Flag ID"));
            ui.label(theme::faint_label("Used here"));
            ui.label("");
            ui.end_row();
            for (id, name) in &ctx.flags {
                if !q.is_empty() && !name.to_lowercase().contains(&q) && !id.to_string().contains(&q) {
                    continue;
                }
                let mut n = name.clone();
                if ui.add(egui::TextEdit::singleline(&mut n).desired_width(260.0)).changed() && !n.trim().is_empty() {
                    set_flag_name(&ctx.root, *id, &n);
                }
                ui.label(theme::mono(format!("#{id}")));
                let u = flag_uses(doc, *id);
                ui.label(if u == 0 { theme::faint_label("not used") } else { theme::dim_label(format!("{u}\u{d7}")) });
                if icon_button(ui, Icon::Delete, false, true, "Forget this name (the flag itself stays in the game)").clicked() {
                    set_flag_name(&ctx.root, *id, "");
                }
                ui.end_row();
            }
        });
    });
}

// -------------------------------------------------------------------------------------------- inspector summaries
fn summary_row(ui: &mut egui::Ui, text: &str, sub: &str) -> bool {
    let mut edit = false;
    egui::Frame::new().fill(theme::BG_RAISED).corner_radius(4.0).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.add(egui::Label::new(egui::RichText::new(text).color(theme::TEXT)).truncate());
                if !sub.is_empty() {
                    ui.add(egui::Label::new(theme::faint_label(sub)).truncate());
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                edit = crate::ui::widgets::btn(ui, "Edit").clicked();
            });
        });
    });
    edit
}

/// Inspector of a selected character: its events and when it is there.
pub(super) fn actor_section(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene, obj: &SceneObject) {
    let Some(id) = obj.props.iter().find(|p| p.name == "entity id").map(|p| p.value) else { return };
    ensure(app, scene);
    let root = app.dirs.root.clone();
    let mut open: Option<Option<usize>> = None;
    egui::CollapsingHeader::new(egui::RichText::new("Events").strong()).id_salt("le_actor_sec").default_open(true).show(ui, |ui| {
        let le = &mut app.panels.editor.level_events;
        if le.catalog.is_none() {
            ui.label(theme::faint_label("Reading\u{2026}"));
            return;
        }
        let ctx = scene_ctx(le, scene, &root);
        let doc = le.doc.as_mut().unwrap();
        let mine: Vec<usize> = doc["events"]
            .as_array()
            .map(|a| a.iter().enumerate().filter(|(_, e)| e["trigger"]["kind"] == "talk" && e["trigger"]["actor"].as_i64() == Some(id)).map(|(i, _)| i).collect())
            .unwrap_or_default();
        if mine.is_empty() {
            ui.label(theme::faint_label("Talking to this character shows their normal dialogue."));
        }
        for i in &mine {
            let e = &doc["events"][*i];
            let n = e["steps"].as_array().map(|a| a.len()).unwrap_or(0);
            let only = cond_text(&ctx, &e["only_if"]);
            let sub = if only == "always" { format!("{n} steps") } else { format!("{n} steps \u{b7} only if {only}") };
            if summary_row(ui, &format!("When talked to: {}", e["name"].as_str().unwrap_or("Event")), &sub) {
                open = Some(Some(*i));
            }
        }
        ui.horizontal(|ui| {
            if crate::ui::widgets::btn_small(ui, "+ Talk event").on_hover_text("Your own dialogue and actions when the hero talks to this character").clicked() {
                let name = actor_name(&ctx, id);
                doc["events"].as_array_mut().map(|a| {
                    a.push(json!({"name": format!("Talk to {name}"), "trigger": {"kind": "talk", "actor": id}, "only_if": [],
                                  "steps": [{"do": "turn", "who": id, "to": 0}, {"do": "say", "actor": id, "block": ""}]}))
                });
                open = Some(doc["events"].as_array().map(|a| a.len() - 1));
            }
            if crate::ui::widgets::btn_small(ui, "+ Boss fight").on_hover_text("Talk, fight, and the character is gone after the win").clicked() {
                le.boss = Some(BossForm { actor: id, exit: None, scenario: 304 });
                le.window = true;
                le.tab = 0;
            }
        });
        ui.add_space(6.0);
        let doc = le.doc.as_mut().unwrap();
        let ci = doc["conditions"].as_array().and_then(|a| a.iter().position(|c| c["actor"].as_i64() == Some(id)));
        match ci {
            Some(ci) => {
                ui.label(theme::dim_label("Appears only while"));
                conds_ui(ui, &ctx, &mut doc["conditions"][ci]["visible_if"], "vis", "always");
                if crate::ui::widgets::btn_small(ui, "Always appears").clicked() {
                    doc["conditions"].as_array_mut().map(|a| a.remove(ci));
                }
            }
            None => {
                ui.horizontal(|ui| {
                    ui.label(theme::dim_label("Always appears"));
                    if crate::ui::widgets::btn_small(ui, "Only sometimes\u{2026}").on_hover_text("Hide this character unless flags match, e.g. a boss that is gone after the fight").clicked() {
                        let f = ctx.flags.keys().next().copied().unwrap_or(0);
                        doc["conditions"].as_array_mut().map(|a| a.push(json!({"actor": id, "visible_if": [{"flag": f, "op": "==", "value": 0}]})));
                    }
                });
            }
        }
        after_ctx(le, ctx);
    });
    if let Some(sel) = open {
        open_window(app, sel, 0);
    }
}

/// Inspector of a selected exit: run an event instead of leaving, or work only after a flag.
pub(super) fn exit_section(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene, obj: &SceneObject) {
    let p = |n: &str| obj.props.iter().find(|p| p.name == n).map(|p| p.value);
    let (Some(m), Some(l)) = (p("destination map"), p("locator")) else { return };
    ensure(app, scene);
    let root = app.dirs.root.clone();
    let mut open: Option<Option<usize>> = None;
    egui::CollapsingHeader::new(egui::RichText::new("Events").strong()).id_salt("le_exit_sec").default_open(true).show(ui, |ui| {
        let le = &mut app.panels.editor.level_events;
        if le.catalog.is_none() {
            ui.label(theme::faint_label("Reading\u{2026}"));
            return;
        }
        let ctx = scene_ctx(le, scene, &root);
        let doc = le.doc.as_mut().unwrap();
        let ev = doc["events"].as_array().and_then(|a| {
            a.iter().position(|e| e["trigger"]["kind"] == "step_on" && e["trigger"]["map"].as_i64() == Some(m) && e["trigger"]["locator"].as_i64() == Some(l))
        });
        match ev {
            Some(i) => {
                let e = &doc["events"][i];
                let n = e["steps"].as_array().map(|a| a.len()).unwrap_or(0);
                if summary_row(ui, &format!("Walking in runs: {}", e["name"].as_str().unwrap_or("Event")), &format!("{n} steps; the hero does not leave")) {
                    open = Some(Some(i));
                }
                if crate::ui::widgets::btn_small(ui, "Make it a normal exit again").clicked() {
                    doc["events"].as_array_mut().map(|a| a.remove(i));
                }
            }
            None => {
                ui.label(theme::faint_label("Walking in takes the hero to the destination."));
                if crate::ui::widgets::btn_small(ui, "+ Run an event here instead").on_hover_text("Walking into this exit runs an event (cutscene, battle ...) instead of changing level").clicked() {
                    doc["events"].as_array_mut().map(|a| {
                        a.push(json!({"name": "Trigger area", "trigger": {"kind": "step_on", "map": m, "locator": l}, "only_if": [], "steps": []}))
                    });
                    open = Some(doc["events"].as_array().map(|a| a.len() - 1));
                }
            }
        }
        ui.add_space(6.0);
        let xi = doc["exits"].as_array().and_then(|a| a.iter().position(|x| x["map"].as_i64() == Some(m) && x["locator"].as_i64() == Some(l)));
        match xi {
            Some(xi) => {
                ui.label(theme::dim_label("Works only while"));
                conds_ui(ui, &ctx, &mut doc["exits"][xi]["works_if"], "x/works", "always");
                if crate::ui::widgets::btn_small(ui, "Always works").clicked() {
                    doc["exits"].as_array_mut().map(|a| a.remove(xi));
                }
            }
            None => {
                ui.horizontal(|ui| {
                    ui.label(theme::dim_label("Always works"));
                    if ev.is_none() && crate::ui::widgets::btn_small(ui, "Only sometimes\u{2026}").on_hover_text("e.g. the way out opens after the boss").clicked() {
                        let f = ctx.flags.keys().next().copied().unwrap_or(0);
                        doc["exits"].as_array_mut().map(|a| a.push(json!({"map": m, "locator": l, "works_if": [{"flag": f, "op": "!=", "value": 0}]})));
                    }
                });
            }
        }
        after_ctx(le, ctx);
    });
    if let Some(sel) = open {
        open_window(app, sel, 0);
    }
}

// ------------------------------------------------------------------------------------------------ viewport badges
/// Small badges over characters and exits that have events ("!") or rules (eye / lock), so they can be found in the level.
pub(super) fn draw_badges(p: &EditorPanel, painter: &egui::Painter, mvp: Mat4, rect: egui::Rect, scene: &Scene) {
    let le = &p.level_events;
    let Some(doc) = le.doc.as_ref().filter(|_| le.for_level == scene.id) else { return };
    let talk: HashSet<i64> = doc["events"].as_array().into_iter().flatten().filter(|e| e["trigger"]["kind"] == "talk").filter_map(|e| e["trigger"]["actor"].as_i64()).collect();
    let rules: HashSet<i64> = doc["conditions"].as_array().into_iter().flatten().filter_map(|c| c["actor"].as_i64()).collect();
    let steps: HashSet<(i64, i64)> = doc["events"].as_array().into_iter().flatten().filter(|e| e["trigger"]["kind"] == "step_on").filter_map(|e| Some((e["trigger"]["map"].as_i64()?, e["trigger"]["locator"].as_i64()?))).collect();
    let gated: HashSet<(i64, i64)> = doc["exits"].as_array().into_iter().flatten().filter_map(|x| Some((x["map"].as_i64()?, x["locator"].as_i64()?))).collect();
    if talk.is_empty() && rules.is_empty() && steps.is_empty() && gated.is_empty() {
        return;
    }
    let font = egui::FontId::proportional(11.0);
    let badge = |at: egui::Pos2, fill: egui::Color32, glyph: u8| {
        painter.circle_filled(at, 7.5, fill);
        painter.circle_stroke(at, 7.5, egui::Stroke::new(1.0, egui::Color32::from_black_alpha(200)));
        let ink = egui::Color32::from_rgb(0x11, 0x13, 0x18);
        match glyph {
            0 => {
                painter.text(at, egui::Align2::CENTER_CENTER, "!", font.clone(), ink);
            }
            1 => {
                // eye: shown only sometimes
                painter.circle_stroke(at, 3.2, egui::Stroke::new(1.4, ink));
                painter.circle_filled(at, 1.4, ink);
            }
            _ => {
                // padlock: works only sometimes
                painter.rect_filled(egui::Rect::from_center_size(at + egui::vec2(0.0, 1.5), egui::vec2(7.0, 5.0)), 1.0, ink);
                painter.circle_stroke(at + egui::vec2(0.0, -1.5), 2.4, egui::Stroke::new(1.3, ink));
            }
        }
    };
    for o in &scene.objects {
        if o.deleted {
            continue;
        }
        let pv = |n: &str| o.props.iter().find(|p| p.name == n).map(|p| p.value);
        let (mut marks, lift) = (Vec::new(), if o.kind == "actor" { 1.95 } else { 1.2 });
        if o.kind == "actor" {
            let Some(id) = pv("entity id") else { continue };
            if talk.contains(&id) {
                marks.push((theme::ACCENT, 0u8));
            }
            if rules.contains(&id) {
                marks.push((theme::INFO, 1u8));
            }
        } else if o.kind == "exit" {
            let (Some(m), Some(l)) = (pv("destination map"), pv("locator")) else { continue };
            if steps.contains(&(m, l)) {
                marks.push((theme::ACCENT, 0u8));
            }
            if gated.contains(&(m, l)) {
                marks.push((theme::WARN, 2u8));
            }
        }
        if marks.is_empty() {
            continue;
        }
        let Some(at) = project(mvp, Vec3::new(o.position[0], o.position[1] + lift, o.position[2]), rect) else { continue };
        let w = marks.len() as f32 * 17.0;
        for (k, (c, g)) in marks.into_iter().enumerate() {
            badge(at + egui::vec2(-w / 2.0 + 8.5 + 17.0 * k as f32, 0.0), c, g);
        }
    }
}

/// 2D view: the same badges over characters (screen rect of the sprite, entity id).
pub(crate) fn draw_badges_2d(le: &LevelEvents, level: &str, painter: &egui::Painter, actors: &[(egui::Rect, i64)]) {
    let Some(doc) = le.doc.as_ref().filter(|_| le.for_level == level) else { return };
    let talk: HashSet<i64> = doc["events"].as_array().into_iter().flatten().filter(|e| e["trigger"]["kind"] == "talk").filter_map(|e| e["trigger"]["actor"].as_i64()).collect();
    let rules: HashSet<i64> = doc["conditions"].as_array().into_iter().flatten().filter_map(|c| c["actor"].as_i64()).collect();
    if talk.is_empty() && rules.is_empty() {
        return;
    }
    let ink = egui::Color32::from_rgb(0x11, 0x13, 0x18);
    for (r, id) in actors {
        let mut marks = Vec::new();
        if talk.contains(id) {
            marks.push((theme::ACCENT, true));
        }
        if rules.contains(id) {
            marks.push((theme::INFO, false));
        }
        let w = marks.len() as f32 * 17.0;
        let at = r.center_top() - egui::vec2(0.0, 9.0);
        for (k, (fill, bang)) in marks.into_iter().enumerate() {
            let c = at + egui::vec2(-w / 2.0 + 8.5 + 17.0 * k as f32, 0.0);
            painter.circle_filled(c, 7.5, fill);
            painter.circle_stroke(c, 7.5, egui::Stroke::new(1.0, egui::Color32::from_black_alpha(200)));
            if bang {
                painter.text(c, egui::Align2::CENTER_CENTER, "!", egui::FontId::proportional(11.0), ink);
            } else {
                painter.circle_stroke(c, 3.2, egui::Stroke::new(1.4, ink));
                painter.circle_filled(c, 1.4, ink);
            }
        }
    }
}

#[cfg(test)]
mod turning_on_tests {
    #[test]
    fn only_events_that_turn_the_flag_on_count() {
        let root = std::env::temp_dir().join(format!("dqxi_turning_on_{}", std::process::id()));
        let dir = root.join("editor_projects/events");
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in [
            ("step.json", r#"{"events":[{"steps":[{"do":"if","then":[{"do":"set_flag","flag":653,"value":1}]}]}]}"#),
            ("fight.json", r#"{"events":[{"steps":[{"do":"battle","win_flag":653}]}]}"#),
            ("off.json", r#"{"events":[{"steps":[{"do":"set_flag","flag":653,"value":0}]}]}"#),
            ("asks.json", r#"{"events":[{"only_if":[{"flag":653}],"steps":[]}]}"#),
            ("step.built.json", r#"{"events":[{"steps":[{"do":"set_flag","flag":653}]}]}"#),
        ] {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let found = super::levels_turning_on(&root, 653);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, ["fight", "step"]);
    }
}
