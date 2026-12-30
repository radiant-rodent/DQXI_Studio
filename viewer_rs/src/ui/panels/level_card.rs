//! The "Level" card: what the inspector shows when nothing is selected. One place for everything about the level that is
//! not an object in it: its name, bottom-screen map, music, where battles are fought, its events, and its type / region.
//!
//! Each line is a short summary that opens in place. Changes are drafts (a dot on the line and on the toolbar's save
//! button) until **Save to mod**, which writes them together with the level file, one tool after another.

use dqxi_formats::paths::Shown;
use eframe::egui;

use super::level_map::MapDraft;
use crate::ui::recovery::Details;
use super::*;

#[derive(Default)]
pub struct LevelCard {
    /// which line is open: 0 map, 1 music, 2 battles, 3 events, 4 details
    open: Option<u8>,
    /// Save to mod: tool runs still to do, one at a time
    steps: Vec<Flush>,
    confirm_discard: bool,
    pub(super) last_errors: Vec<String>,
    pub(super) gallery: Gallery,
    lightbox: Lightbox,
}

#[derive(Default)]
struct Lightbox {
    open: bool,
    title: String,
    subtitle: String,
    path: Option<std::path::PathBuf>,
    tex: Option<(std::path::PathBuf, egui::TextureHandle)>,
    /// None = fit to window; Some(z) = manual zoom multiplier
    zoom: Option<f32>,
}

fn open_lightbox(lb: &mut Lightbox, title: impl Into<String>, subtitle: impl Into<String>, path: std::path::PathBuf) {
    lb.open = true;
    lb.title = title.into();
    lb.subtitle = subtitle.into();
    if lb.path.as_ref() != Some(&path) {
        lb.tex = None;
    }
    lb.path = Some(path);
    lb.zoom = None;
}

pub enum Flush {
    Settings(Vec<String>),
    Map(&'static str, &'static str, Vec<String>),
    Music(String, String, Vec<String>),
    /// of a level that is not in front
    EventsOf(String),
    Events,
    Replace(String),
}

/// Windows file dialog for a picture, off the UI thread (ui/file_pick.rs).
fn pick_picture(ctx: egui::Context) {
    crate::ui::file_pick::open(&ctx, "level_map_picture", "Choose a map picture", crate::ui::file_pick::Pick::File(crate::ui::file_pick::PICTURES));
}

// ------------------------------------------------------------------------------------------------------- drafts
fn music_changed(le: &level_events::LevelEvents) -> bool {
    le.music.as_ref().is_some_and(|m| m["bgm"].as_i64().is_some() && (Some(le.mus_day) != m["bgm"].as_i64() || le.mus_night != m["night"].as_i64().unwrap_or(-1)))
}

fn stage_changed(le: &level_events::LevelEvents) -> bool {
    le.battle.as_ref().is_some_and(|b| {
        b["stage"].as_i64().is_some_and(|s| s != le.battle_pick)
            || (le.bg2d_pick >= 0 && b["bg2d"].as_i64().is_some_and(|x| x != le.bg2d_pick))
    })
}

/// What `pending` lists, for the recovery file.
pub(super) fn rescue(p: &EditorPanel) -> Option<Details> {
    let mut d = Details { level: p.scene.as_ref()?.id.clone(), map: p.level_map.draft.clone(), ..Default::default() };
    if let (Some(a), Some(b)) = (&p.level_tools.settings, &p.level_tools.settings_edit) {
        d.name = (a.name != b.name).then(|| b.name.clone());
        let kind = |s: &level_tools::Settings| [s.map_type, s.region, s.area];
        d.kind = (kind(a) != kind(b)).then(|| kind(b));
    }
    let le = &p.level_events;
    d.music = music_changed(le).then_some([le.mus_day, le.mus_night]);
    d.battle = stage_changed(le).then_some([le.battle_pick, le.bg2d_pick]);
    (d != Details { level: d.level.clone(), ..Default::default() }).then_some(d)
}

/// Puts those edits back as soon as the level has read what the mod has.
fn put_back(p: &mut EditorPanel, root: &std::path::Path) {
    let Some(mut d) = p.rescued.take() else { return };
    if p.scene.as_ref().is_some_and(|s| s.id == d.level) {
        if p.level_tools.settings_for == d.level && let Some(edit) = &mut p.level_tools.settings_edit {
            if let Some(name) = d.name.take() {
                edit.name = name;
            }
            if let Some(kind) = d.kind.take() {
                [edit.map_type, edit.region, edit.area] = kind;
            }
        }
        let le = &mut p.level_events;
        if le.for_level == d.level {
            if le.music.is_some() && let Some(m) = d.music.take() {
                [le.mus_day, le.mus_night] = m;
            }
            if le.battle.is_some() && let Some(b) = d.battle.take() {
                [le.battle_pick, le.bg2d_pick] = b;
            }
        }
        let lm = &mut p.level_map;
        if lm.for_level == d.level && lm.info.is_some() && !lm.job.running() && let Some(map) = d.map.take() {
            level_map::set_draft(lm, root, map);
        }
    }
    if d != (Details { level: d.level.clone(), ..Default::default() }) {
        p.rescued = Some(d);
    }
}

/// What Save to mod would write besides the level file, in words.
pub(super) fn pending(p: &EditorPanel) -> Vec<&'static str> {
    let mut out = Vec::new();
    let lt = &p.level_tools;
    if let (Some(a), Some(b)) = (&lt.settings, &lt.settings_edit) {
        if a.name != b.name {
            out.push("name");
        }
        if a.map_type != b.map_type || a.region != b.region || a.area != b.area {
            out.push("details");
        }
    }
    if p.level_map.draft.is_some() {
        out.push("map");
    }
    let le = &p.level_events;
    if music_changed(le) {
        out.push("music");
    }
    if stage_changed(le) {
        out.push("battle place");
    }
    if !level_events::scenario_changes(le).is_empty() {
        out.push("boss battles");
    }
    if level_events::events_pending(le) {
        out.push("events");
    }
    out
}

pub(super) fn saving(p: &EditorPanel) -> bool {
    !p.level_card.steps.is_empty()
}

// Chest contents or monster groups were edited since a level was last written to the mod (they go along with any level).
// Only the window's thread asks.
thread_local!(static SHARED_DRAFTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
thread_local!(static SHARED_WHAT: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) });

pub(super) fn shared_drafts() -> bool {
    SHARED_DRAFTS.get()
}

pub(super) fn set_shared_drafts(waiting: bool) {
    SHARED_DRAFTS.set(waiting);
    SHARED_WHAT.take();
}

pub(super) fn found_shared_drafts(what: &std::collections::BTreeSet<&'static str>) {
    set_shared_drafts(true);
    SHARED_WHAT.set(what.iter().copied().collect());
}

/// Which of the tables that all levels share, one line each.
pub(super) fn shared_in_words() -> Vec<String> {
    let what = SHARED_WHAT.with_borrow(Vec::clone);
    if what.is_empty() { vec!["Chest contents or monster groups".into()] } else { what.into_iter().map(String::from).collect() }
}

/// Queue everything pending, then the files of these levels. Runs one tool at a time from [`poll`].
pub(super) fn flush(p: &mut EditorPanel, root: &std::path::Path, levels: Vec<String>) {
    let (held, mut levels): (Vec<_>, Vec<_>) = levels.into_iter().partition(|l| p.not_in_game.contains(l) || p.outside.contains(l) && !p.replace_ok.contains(l));
    let mut errors = Vec::new();
    for l in held.iter().filter(|l| !p.not_in_game.contains(*l) && dqxi_formats::drafts::has_edits(root, l)) {
        p.not_in_mod.insert(l.clone());
        errors.push(format!("{}: not saved, because this level was built outside the Level Editor. Open it to decide what happens", crate::ui::panels::level_kind::readable_level(l, false)));
    }
    // chests and monster groups go along with another level
    if !held.is_empty() && levels.is_empty() && shared_drafts() {
        levels.extend(any_level(p, root));
    }
    if !p.level_card.steps.is_empty() {
        // a level that still waits is read from its newest draft
        for map in levels {
            if !p.level_card.steps.iter().any(|s| matches!(s, Flush::Replace(m) if *m == map)) {
                p.level_card.steps.push(Flush::Replace(map));
            }
        }
        p.level_card.last_errors.extend(errors);
        return;
    }
    let md = level_events::mod_dir(root);
    let mut steps = Vec::new();
    let lt = &p.level_tools;
    if let (Some(a), Some(b)) = (&lt.settings, &lt.settings_edit)
        && a != b && !b.name.trim().is_empty() {
            let mut args = vec!["set".to_string(), lt.settings_for.clone(), "--mod".into(), md.clone()];
            if a.name != b.name {
                args.extend(["--name".into(), b.name.clone()]);
            }
            if a.region != b.region {
                args.extend(["--region".into(), b.region.to_string()]);
            }
            if a.area != b.area {
                args.extend(["--area".into(), b.area.to_string()]);
            }
            if a.map_type != b.map_type {
                args.extend(["--map-type".into(), b.map_type.to_string()]);
            }
            steps.push(Flush::Settings(args));
        }
    if let Some((k, l, a)) = level_map::draft_job(&p.level_map, root) {
        steps.push(Flush::Map(k, l, a));
    }
    let le = &p.level_events;
    let level = le.for_level.clone();
    if music_changed(le) {
        let mut a = vec!["music-set".into(), level.clone(), "--bgm".into(), le.mus_day.to_string(), "--mod".into(), md.clone()];
        if le.mus_night >= 0 {
            a.extend(["--night".into(), le.mus_night.to_string()]);
        }
        if !le.mus_story {
            a.push("--default-only".into());
        }
        steps.push(Flush::Music("music_set".into(), "Saving the level music".into(), a));
    }
    if stage_changed(le) {
        let mut a = vec!["set-stage".into(), level.clone(), "--stage".into(), le.battle_pick.to_string(), "--mod".into(), md.clone()];
        if le.bg2d_pick >= 0 {
            a.extend(["--bg2d".into(), le.bg2d_pick.to_string()]);
        }
        steps.push(Flush::Music("battle_set".into(), "Saving where battles are fought".into(), a));
    }
    for (row, st, bg, mobs) in level_events::scenario_changes(le) {
        let mut a = vec!["scenario-set".into(), row.to_string(), "--stage".into(), st.to_string(), "--bgm".into(), bg.to_string(), "--mod".into(), md.clone()];
        if let Some(m) = mobs {
            a.extend(["--monsters".into(), level_events::format_monsters_arg(&m)]);
        }
        steps.push(Flush::Music("scen_set".into(), format!("Saving battle #{row}"), a));
    }
    if level_events::events_pending(le) && !p.not_in_game.contains(&level) {
        steps.push(Flush::Events);
    }
    for level in p.events_wait.iter().filter(|l| **l != le.for_level) {
        steps.push(Flush::EventsOf(level.clone()));
    }
    steps.extend(levels.into_iter().map(Flush::Replace));
    p.level_card.last_errors = errors;
    // older messages are not this save's failures
    for m in [&mut p.level_tools.job_msg, &mut p.level_map.msg, &mut p.level_events.msg] {
        m.clear();
    }
    p.level_card.steps = steps;
}

/// A level that chests and monster groups can be written with: one with a draft, else an empty draft of any level.
pub(super) fn any_level(p: &EditorPanel, root: &std::path::Path) -> Option<String> {
    let names = |dir: std::path::PathBuf| std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).collect::<Vec<_>>();
    let drafts = root.join("editor_projects");
    let is_level = |l: &String| {
        !p.outside.contains(l) && root.join("game_assets/maps").join(l).join("scene.json").is_file() && root.join("game_data/packs/level3d").join(l).join("level3d.bxon").is_file()
    };
    if let Some(l) = names(drafts.clone()).iter().filter_map(|n| n.strip_suffix(".json").map(str::to_string)).find(is_level) {
        return Some(l);
    }
    let mut all = names(root.join("game_assets/maps"));
    all.sort();
    let level = all.into_iter().find(is_level)?;
    std::fs::write(drafts.join(format!("{level}.json")), serde_json::json!({"format": "DQXI_LEVEL_EDIT", "map": level, "edits": []}).to_string()).ok()?;
    Some(level)
}

/// Steps of a Save to mod are left.
pub(super) fn flushing(p: &EditorPanel) -> bool {
    !p.level_card.steps.is_empty() || p.staging.is_some()
}

/// Runs the next Save to mod step when no tool is busy.
pub(super) fn poll(app: &mut ViewerApp, ctx: &egui::Context) {
    put_back(&mut app.panels.editor, &app.dirs.root);
    let root = app.dirs.root.clone();
    let p = &mut app.panels.editor;
    if flushing(p) {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    if !p.tools.job.running
        && let Some((map, shared)) = p.staging.take()
        && let Some(e) = &p.tools.job.error
    {
        p.level_card.last_errors.push(format!("{}: {e}", crate::ui::panels::level_kind::readable_level(&map, false)));
        p.not_in_mod.insert(map);
        if shared {
            set_shared_drafts(true);
        }
    }
    if p.level_card.steps.is_empty() {
        return;
    }
    // collect failures of the step that just ran
    for m in [&p.level_tools.job_msg, &p.level_map.msg, &p.level_events.msg] {
        if m.starts_with("Failed") && !p.level_card.last_errors.contains(m) {
            p.level_card.last_errors.push(m.clone());
        }
    }
    if p.level_tools.job.running() || p.level_map.job.running() || level_events::busy(&p.level_events) || p.tools.job.running {
        return;
    }
    match p.level_card.steps.remove(0) {
        Flush::Settings(args) => {
            let lt = &mut p.level_tools;
            lt.job_kind = "settings".into();
            lt.job_msg = "Saving the level name\u{2026}".into();
            lt.job.start(&root, "Saving the level name", "tools.level_settings", args, None);
        }
        Flush::Map(kind, label, args) => {
            p.level_map.draft = None;
            level_map::start(&mut p.level_map, &root, kind, label, args);
        }
        Flush::Music(kind, label, args) => level_events::queue(&mut p.level_events, &kind, &label, "tools.level_music", args),
        Flush::EventsOf(level) => {
            // saved again by hand when it fails
            p.events_wait.remove(&level);
            p.saved_now.insert(format!("{level} events"));
            let args = vec!["build".into(), level.clone(), "--mod".into(), level_events::mod_dir(&root), "--stage".into()];
            let lt = &mut p.level_tools;
            lt.job_kind = format!("events_of {level}");
            lt.job_msg = "Saving events\u{2026}".into();
            lt.job.start(&root, "Saving events", "tools.level_events", args, None);
        }
        Flush::Events => level_events::build(&mut p.level_events, &root, true),
        Flush::Replace(map) => {
            p.tools.import_path = root.join("editor_projects").join(format!("{map}.json")).to_string_lossy().into_owned();
            p.tools.start_replace(&root, "map", &map, Vec::new(), true);
            // edits made from here on are not part of this save
            p.not_in_mod.remove(&map);
            p.saved_now.insert(map.clone());
            p.staging = Some((map, shared_drafts()));
            set_shared_drafts(false);
        }
    }
}

fn discard(app: &mut ViewerApp) {
    let root = app.dirs.root.clone();
    let p = &mut app.panels.editor;
    if let Some(s) = p.level_tools.settings.clone() {
        p.level_tools.settings_edit = Some(s);
    }
    level_map::discard(&mut p.level_map, &root);
    level_events::discard(&mut p.level_events);
    // battle steps: forget unsaved place / music
    let scen = p.level_events.scen.clone();
    if let Some(doc) = p.level_events.doc.as_mut() {
        fn walk(v: &mut serde_json::Value, scen: &std::collections::HashMap<i64, level_events::ScenInfo>) {
            if let Some(a) = v.as_array_mut() {
                for s in a {
                    if s["do"] == "battle"
                        && let Some(info) = s["scenario"].as_i64().and_then(|r| scen.get(&r)) {
                            s["stage"] = serde_json::json!(info.stage);
                            s["bgm"] = serde_json::json!(info.bgm);
                            if let Some(obj) = s.as_object_mut() {
                                obj.remove("monsters");
                            }
                        }
                    for b in ["yes", "no", "then", "else"] {
                        walk(&mut s[b], scen);
                    }
                }
            }
        }
        if let Some(evs) = doc["events"].as_array_mut() {
            for e in evs {
                walk(&mut e["steps"], &scen);
            }
        }
    }
}

// ----------------------------------------------------------------------------------------------------------- UI
/// One summary line; returns true when clicked.
fn line(ui: &mut egui::Ui, open: bool, title: &str, summary: &str, thumb: Option<&egui::TextureHandle>, dirty: bool, busy: bool) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 36.0), egui::Sense::click());
    let painter = ui.painter_at(rect);
    let fill = if open {
        theme::BG_RAISED
    } else if resp.hovered() {
        theme::BG_HOVER
    } else {
        egui::Color32::TRANSPARENT
    };
    painter.rect_filled(rect, 4.0, fill);
    let mut x = rect.left() + 8.0;
    painter.text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(12.0), theme::TEXT_FAINT);
    x += 64.0;
    if let Some(t) = thumb {
        let r = egui::Rect::from_min_size(egui::pos2(x, rect.center().y - 13.0), egui::vec2(26.0, 26.0));
        painter.image(t.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
        painter.rect_stroke(r, 2.0, egui::Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
        x += 34.0;
    }
    let right = rect.right() - 26.0;
    let text = if busy { format!("{summary}\u{2026}") } else { summary.to_string() };
    let galley = painter.layout(text, egui::FontId::proportional(13.5), if busy { theme::TEXT_DIM } else { theme::TEXT }, f32::INFINITY);
    let clip = egui::Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(right - 4.0, rect.bottom()));
    painter.with_clip_rect(clip).galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley.clone(), theme::TEXT);
    if galley.size().x > clip.width() {
        // fade the cut-off end
        painter.text(egui::pos2(right - 4.0, rect.center().y), egui::Align2::RIGHT_CENTER, "\u{2026}", egui::FontId::proportional(13.5), theme::TEXT_DIM);
    }
    // chevron
    let c = egui::pos2(rect.right() - 13.0, rect.center().y);
    let pts = if open {
        vec![c + egui::vec2(-4.0, -2.0), c + egui::vec2(4.0, -2.0), c + egui::vec2(0.0, 3.0)]
    } else {
        vec![c + egui::vec2(-2.0, -4.0), c + egui::vec2(3.0, 0.0), c + egui::vec2(-2.0, 4.0)]
    };
    painter.add(egui::Shape::convex_polygon(pts, if resp.hovered() { theme::TEXT } else { theme::TEXT_FAINT }, egui::Stroke::NONE));
    if dirty {
        painter.circle_filled(egui::pos2(rect.right() - 24.0, rect.center().y), 3.5, theme::ACCENT);
    }
    resp.on_hover_text(if dirty { "Changed: Save to mod writes it" } else if open { "Click to close" } else { "Click to change" })
}

fn body<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .corner_radius(egui::CornerRadius { nw: 0, ne: 0, sw: 4, se: 4 })
        .inner_margin(egui::Margin { left: 10, right: 10, top: 6, bottom: 10 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Inside BG_RAISED cards, inactive widgets default to BG_RAISED with no border and vanish
            // into the background. Give them a crisp recessed surface and border so buttons, checkboxes
            // and number fields are immediately legible.
            let w = &mut ui.style_mut().visuals.widgets;
            w.inactive.bg_fill = theme::BG_PANEL;
            w.inactive.weak_bg_fill = theme::BG_PANEL;
            w.inactive.bg_stroke = egui::Stroke::new(1.0, theme::BORDER);
            w.hovered.bg_stroke = egui::Stroke::new(1.0, theme::BORDER_LIGHT);
            add(ui)
        })
        .inner
}

/// What a line of the card says while its value is not there: still being read, or why it will not come.
pub(super) fn unread(p: &super::EditorPanel, level: &str) -> (&'static str, bool) {
    let (le, lt) = (&p.level_events, &p.level_tools);
    if p.not_in_game.contains(level) {
        ("Not in the game", false)
    } else if le.for_level != level || le.job.running() || !le.queue.is_empty() || lt.job.running() {
        ("Reading\u{2026}", true)
    } else {
        ("Could not be read", false)
    }
}

/// The same for the open level, as a sentence.
fn unread_here(app: &ViewerApp) -> &'static str {
    let p = &app.panels.editor;
    match unread(p, p.scene.as_ref().map_or("", |s| s.id.as_str())).0 {
        "Not in the game" => "The game does not have this level, so there is nothing to set here.",
        other => other,
    }
}

fn type_label(t: i64) -> String {
    super::super::level_kind::type_name(t as u8).0.to_string()
}

pub(super) fn card(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene) {
    let root = app.dirs.root.clone();
    level_events::ensure(app, scene);
    level_map::ensure(app, scene);
    if app.panels.editor.level_tools.settings_for != scene.id && !app.panels.editor.level_tools.job.running() {
        let lt = &mut app.panels.editor.level_tools;
        lt.settings_for = scene.id.clone();
        lt.settings = None;
        lt.settings_edit = None;
        level_tools::start_job(app, "settings_get", "Reading level settings", "tools.level_settings", vec!["get".into(), scene.id.clone(), "--mod".into(), level_events::mod_dir(&root)]);
        app.panels.editor.level_tools.job_msg.clear();
    }
    if let Some(png) = crate::ui::file_pick::take("level_map_picture") {
        level_map::set_draft(&mut app.panels.editor.level_map, &root, MapDraft::Import(png));
        app.panels.editor.level_card.open = Some(0);
    }
    let pend = pending(&app.panels.editor);

    // ---- header: the name the player sees, and what kind of place it is
    ui.add_space(4.0);
    {
        let lt = &mut app.panels.editor.level_tools;
        match lt.settings_edit.as_mut() {
            Some(edit) => {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut edit.name)
                        .font(egui::TextStyle::Heading)
                        .hint_text(crate::ui::panels::level_kind::readable_level(&scene.id, false))
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(6, 4)),
                );
                r.on_hover_text(if edit.name.is_empty() { "This level has no map title of its own. Type one to give it a name on the bottom-screen map." } else { "The name on the bottom-screen map. Click to rename." });
                let sub = if edit.name.is_empty() { type_label(edit.map_type) } else { format!("{} \u{b7} name on the bottom-screen map", type_label(edit.map_type)) };
                ui.label(theme::faint_label(sub))
                    .on_hover_text(format!(
                        "Level file {} \u{b7} level_map id {} \u{b7} region {} (files r{:03})",
                        scene.id,
                        edit.map_id,
                        edit.region,
                        edit.region + 1
                    ));
            }
            None => {
                ui.label(theme::heading(crate::ui::panels::level_kind::readable_level(&scene.id, false)));
                ui.label(theme::faint_label(if lt.job.running() { "Reading\u{2026}" } else { "" })).on_hover_text(format!("Level file {}", scene.id));
            }
        }
    }
    let only2d = crate::ui::panels::editor2d::is_only_2d(&root, &scene.id);
    let in_2d = app.panels.editor.view2d.on;
    if only2d {
        ui.label(egui::RichText::new("Exists only in 2D mode").color(theme::INFO).small())
            .on_hover_text("The game has no 3D room for this level: in 3D mode it is never shown. Its settings below are for 2D mode.");
    } else if in_2d {
        ui.label(theme::faint_label("2D mode: Map and Battles show the 2D side; Music, Events and Details are shared with 3D."));
    }
    ui.add_space(8.0);

    let open = app.panels.editor.level_card.open;
    let toggle = |app: &mut ViewerApp, k: u8| {
        let c = &mut app.panels.editor.level_card;
        c.open = if c.open == Some(k) { None } else { Some(k) };
    };

    let (unread_text, reading) = unread(&app.panels.editor, &scene.id);
    // ---- map
    {
        let lm = &mut app.panels.editor.level_map;
        let tex = level_map::texture(lm, ui.ctx());
        let summary = match (&lm.draft, lm.info.as_ref()) {
            (Some(MapDraft::Generate(_)), _) => "Drawn from the level".to_string(),
            (Some(MapDraft::Import(p)), _) => format!("Picture: {}", std::path::Path::new(p).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()),
            (Some(MapDraft::Reset), _) => "Retail map".to_string(),
            (None, Some(i)) if i["changed"].as_bool() == Some(true) => match i["source"].as_str() {
                Some("generated") => "Drawn from the level".into(),
                Some(_) => "Your picture".into(),
                None => "Changed".into(),
            },
            (None, Some(_)) => "Retail map".into(),
            (None, None) if lm.job.running() => "Reading".into(),
            (None, None) if lm.is_2d() => "No 2D map of its own".into(),
            (None, None) => "No bottom-screen map".into(),
        };
        let summary = if lm.is_2d() && lm.info.is_some() { format!("2D \u{b7} {summary}") } else { summary };
        let busy = lm.job.running() && lm.info.is_none();
        if line(ui, open == Some(0), "Map", &summary, tex.as_ref(), lm.draft.is_some(), busy).clicked() {
            toggle(app, 0);
        }
        if open == Some(0) {
            map_body(app, ui);
        }
    }
    // ---- music
    {
        let le = &app.panels.editor.level_events;
        let summary = match &le.music {
            None => unread_text.to_string(),
            Some(m) if m["entries"].as_array().is_none_or(|a| a.is_empty()) => "No music list".into(),
            Some(_) => {
                let day = level_events::bgm_name(&le.bgm, le.mus_day);
                if le.mus_night >= 0 && le.mus_night != le.mus_day {
                    format!("{day} \u{b7} night: {}", level_events::bgm_name(&le.bgm, le.mus_night))
                } else {
                    day
                }
            }
        };
        if line(ui, open == Some(1), "Music", &summary, None, music_changed(le), le.music.is_none() && reading).clicked() {
            toggle(app, 1);
        }
        if open == Some(1) {
            music_body(app, ui);
        }
    }
    // ---- battles
    {
        let le = &app.panels.editor.level_events;
        let summary = match &le.battle {
            None => unread_text.to_string(),
            Some(b) if b["no_3d_floor"].as_bool() == Some(true) => "Set by the 2D map (not editable yet)".into(),
            Some(_) if le.battle_pick == 65535 => "No random battles".into(),
            Some(_) if in_2d => format!("2D backdrop: {}", level_events::bg2d_name(le, le.bg2d_pick)),
            Some(_) => format!("Backdrop as in {}", level_events::stage_name(&le.stages, le.battle_pick)),
        };
        let dirty = stage_changed(le) || !level_events::scenario_changes(le).is_empty();
        if line(ui, open == Some(2), "Battles", &summary, None, dirty, le.battle.is_none() && reading).clicked() {
            toggle(app, 2);
        }
        if open == Some(2) {
            battle_body(app, ui);
        }
    }
    // ---- events
    {
        let le = &app.panels.editor.level_events;
        let (ne, nr) = le.doc.as_ref().map(|d| {
            (d["events"].as_array().map(|a| a.len()).unwrap_or(0), d["conditions"].as_array().map(|a| a.len()).unwrap_or(0) + d["exits"].as_array().map(|a| a.len()).unwrap_or(0))
        }).unwrap_or((0, 0));
        let actor_ids: Vec<i64> = scene
            .objects
            .iter()
            .filter(|o| !o.deleted && o.kind == "actor")
            .filter_map(|o| o.props.iter().find(|p| p.name == "entity id").map(|p| p.value))
            .collect();
        let n_ingame = crate::ui::panels::retail_events::for_level(&root, &scene.id, &actor_ids)
            .events
            .iter()
            .filter(|e| e.for_this_level)
            .count();
        let mut parts = Vec::new();
        if ne > 0 {
            parts.push(format!("{ne} custom"));
        }
        if nr > 0 {
            parts.push(format!("{nr} rule{}", if nr == 1 { "" } else { "s" }));
        }
        if n_ingame > 0 {
            parts.push(format!("{n_ingame} in-game"));
        }
        let summary = if parts.is_empty() { "None yet".to_string() } else { parts.join(" \u{b7} ") };
        if line(ui, open == Some(3), "Events", &summary, None, level_events::events_pending(le), false).clicked() {
            toggle(app, 3);
        }
        if open == Some(3) {
            events_body(app, ui, scene);
        }
    }
    // ---- details
    {
        let lt = &app.panels.editor.level_tools;
        let summary = lt.settings_edit.as_ref().map(|e| type_label(e.map_type)).unwrap_or_else(|| unread_text.into());
        let dirty = matches!((&lt.settings, &lt.settings_edit), (Some(a), Some(b)) if a.map_type != b.map_type || a.region != b.region);
        if line(ui, open == Some(4), "Details", &summary, None, dirty, lt.settings_edit.is_none() && reading).clicked() {
            toggle(app, 4);
        }
        if open == Some(4) {
            details_body(app, ui, scene);
        }
    }

    // ---- unsaved changes
    let saving = saving(&app.panels.editor);
    let p = &app.panels.editor;
    if p.not_in_game.contains(&scene.id) {
        ui.add_space(10.0);
        note(ui, |ui| {
            ui.label(egui::RichText::new("The game does not have this level. It is a copy that only the editor knows, so nothing you change here can go into the mod.").color(theme::TEXT));
        });
        return;
    }
    if p.outside.contains(&scene.id) && !p.replace_ok.contains(&scene.id) && !saving {
        let edited = p.dirty || p.not_in_mod.contains(&scene.id);
        // drawn from a file of the tool that built it: its edits do not fit the game's file, which a save starts from
        let own_source = !scene.source.replace('\\', "/").starts_with("game_data/packs/");
        let mut replace = false;
        ui.add_space(10.0);
        note(ui, |ui| {
            ui.label(egui::RichText::new("This level was built outside the Level Editor").color(theme::TEXT));
            if own_source {
                ui.label(theme::faint_label("You can look at it here, but changes to its objects cannot be saved to the mod. Change it with the tool that built it."));
                return;
            }
            ui.label(theme::faint_label("What you see here is the game's original level. Saving it would replace the one in your mod."));
            if edited {
                replace = ui.add(theme::danger_button("Replace it with this one")).on_hover_text("A copy of the level in your mod is kept in build/mod_backup").clicked();
            }
        });
        if replace {
            let root = app.dirs.root.clone();
            app.panels.editor.replace_built_level(&root);
        }
    }
    if !pend.is_empty() || saving || !app.panels.editor.level_card.last_errors.is_empty() {
        ui.add_space(10.0);
        save_bar(app, ui, &pend, saving);
    }
}

fn note(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(0x2b, 0x26, 0x1a))
        .stroke(egui::Stroke::new(1.0, theme::ACCENT_DIM))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn save_bar(app: &mut ViewerApp, ui: &mut egui::Ui, pend: &[&str], saving: bool) {
    let root = app.dirs.root.clone();
    let mut save = false;
    let mut discard_now = false;
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(0x2b, 0x26, 0x1a))
        .stroke(egui::Stroke::new(1.0, theme::ACCENT_DIM))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let c = &mut app.panels.editor.level_card;
            if saving {
                let now = [&app.panels.editor.level_events.job, &app.panels.editor.level_map.job, &app.panels.editor.level_tools.job]
                    .iter()
                    .find(|j| j.running())
                    .map(|j| j.label.clone())
                    .unwrap_or_else(|| "Saving".into());
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(egui::RichText::new(format!("{now}\u{2026}")).color(theme::TEXT));
                });
                return;
            }
            if !c.last_errors.is_empty() {
                for e in &c.last_errors {
                    ui.label(egui::RichText::new(e).color(theme::ERR).small());
                }
                if pend.is_empty() && crate::ui::widgets::btn_small(ui, "OK").clicked() {
                    c.last_errors.clear();
                }
            }
            if pend.is_empty() {
                return;
            }
            let mut what = pend.join(", ");
            if let Some(f) = what.get_mut(0..1) {
                f.make_ascii_uppercase();
            }
            ui.label(egui::RichText::new(format!("Not saved yet: {what}")).color(theme::TEXT));
            ui.horizontal(|ui| {
                save = ui.add(theme::filled_button("Save to mod", theme::ACCENT)).on_hover_text("Writes these and the level into mod/ (same as the toolbar's Save to mod)").clicked();
                if c.confirm_discard {
                    if ui.add(theme::danger_button("Discard them")).clicked() {
                        discard_now = true;
                        c.confirm_discard = false;
                    }
                    if crate::ui::widgets::btn_small(ui, "Keep").clicked() {
                        c.confirm_discard = false;
                    }
                } else if crate::ui::widgets::btn_danger(ui, "Discard\u{2026}").on_hover_text("Go back to what the mod has").clicked() {
                    c.confirm_discard = true;
                }
            });
        });
    if save {
        app.panels.editor.save_to_mod(&root);
    }
    if discard_now {
        discard(app);
    }
}

fn map_body(app: &mut ViewerApp, ui: &mut egui::Ui) {
    map_body_inner(app, ui);
    let two = app.panels.editor.level_map.is_2d();
    if crate::ui::widgets::btn_small(ui, "Browse maps\u{2026}").on_hover_text("Every bottom-screen map of the game with a picture; click one to copy its picture here").clicked() {
        open_gallery(app, if two { 3 } else { 2 });
    }
}

fn map_body_inner(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let root = app.dirs.root.clone();
    let mut enlarge: Option<(String, String, std::path::PathBuf)> = None;
    body(ui, |ui| {
        let lm = &mut app.panels.editor.level_map;
        let running = lm.job.running();
        if lm.info.is_none() {
            ui.label(theme::faint_label(if running {
                "Reading the map\u{2026}"
            } else if lm.is_2d() {
                "No 2D bottom-screen map of its own. In 2D mode only towns, castles and the world map have one (68 levels); other levels show another level's map there (a town's rooms show the town)."
            } else {
                "This level has no bottom-screen map in 3D mode."
            }));
            return;
        }
        let info = lm.info.clone().unwrap_or_default();
        if let Some(t) = level_map::texture(lm, ui.ctx()) {
            let side = ui.available_width().min(300.0);
            let r = ui.add(egui::Image::new(&t).fit_to_exact_size(egui::vec2(side, side)).corner_radius(4.0).sense(egui::Sense::click()));
            let p = ui.painter_at(r.rect);
            p.rect_stroke(r.rect, 4.0, egui::Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
            if !lm.is_2d() && lm.show_viewport_frame {
                let tw = info["width"].as_f64().unwrap_or(256.0).max(1.0) as f32;
                let th = info["height"].as_f64().unwrap_or(256.0).max(1.0) as f32;
                let sx = r.rect.width() / tw;
                let sy = r.rect.height() / th;
                let bw = if lm.custom_bounds { lm.bounds_size[0] } else { tw.max(320.0) };
                let bh = if lm.custom_bounds { lm.bounds_size[1] } else { th.max(240.0) };
                let bc = egui::pos2(
                    r.rect.center().x + lm.bounds_offset[0] * sx,
                    r.rect.center().y - lm.bounds_offset[1] * sy,
                );
                let bounds_rect = egui::Rect::from_center_size(bc, egui::vec2(bw * sx, bh * sy));
                p.rect_stroke(bounds_rect, 2.0, egui::Stroke::new(1.5, theme::ACCENT), egui::StrokeKind::Inside);
                let screen_rect = egui::Rect::from_center_size(bc, egui::vec2(320.0 * sx, 240.0 * sy));
                p.rect_stroke(screen_rect, 2.0, egui::Stroke::new(1.5, theme::INFO), egui::StrokeKind::Inside);
                // High-contrast dark legend pill so labels stay readable on bright parchment maps
                let legend = format!("Screen 320\u{d7}240   \u{b7}   Pan limit {:.0}\u{d7}{:.0}", bw, bh);
                let galley = p.layout_no_wrap(legend, egui::FontId::proportional(10.5), theme::TEXT);
                let pill_w = (galley.size().x + 28.0).min(r.rect.width() - 12.0);
                let pill = egui::Rect::from_min_size(
                    egui::pos2(r.rect.left() + 6.0, r.rect.bottom() - 24.0),
                    egui::vec2(pill_w, 18.0),
                );
                p.rect_filled(pill, 4.0, egui::Color32::from_rgba_unmultiplied(15, 17, 22, 220));
                p.rect_stroke(pill, 4.0, egui::Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
                p.circle_filled(egui::pos2(pill.left() + 8.0, pill.center().y), 3.0, theme::INFO);
                p.circle_filled(egui::pos2(pill.left() + 16.0, pill.center().y), 3.0, theme::ACCENT);
                p.galley(egui::pos2(pill.left() + 23.0, pill.center().y - galley.size().y * 0.5), galley, theme::TEXT);
            }
            if r.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if running {
                ui.put(egui::Rect::from_center_size(r.rect.center(), egui::vec2(24.0, 24.0)), egui::Spinner::new());
            }
            let meta = format!("{} \u{b7} {}\u{d7}{} {}", info["texture"].as_str().unwrap_or(""), info["width"], info["height"], info["format"].as_str().unwrap_or(""));
            if r.on_hover_text(format!("Click to enlarge\n{meta}")).clicked()
                && let Some(p) = lm.shown_png.clone() {
                    let title = crate::ui::panels::level_kind::readable_level(&lm.for_level, false);
                    enlarge = Some((title, meta, std::path::PathBuf::from(p)));
                }
            // Subtle resolution + open PNG row right under the preview
            ui.horizontal(|ui| {
                ui.label(theme::faint_label(format!(
                    "{}\u{d7}{} {}",
                    info["width"],
                    info["height"],
                    info["format"].as_str().unwrap_or("")
                )));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(p) = lm.shown_png.clone()
                        && ui.add(egui::Button::new(theme::faint_label("Open PNG \u{2192}")).frame(false)).on_hover_text(std::path::Path::new(&p).shown()).clicked()
                    {
                        crate::ui::widgets::open_file(p.as_ref());
                    }
                    if lm.draft.is_some() {
                        if crate::ui::widgets::btn_small(ui, "Undo").clicked() {
                            level_map::discard(lm, &root);
                        }
                        ui.label(egui::RichText::new("Draft").color(theme::ACCENT).small().strong());
                    }
                });
            });
        }
        if lm.msg.starts_with("Failed") {
            ui.label(egui::RichText::new(&lm.msg).color(theme::ERR).small());
        }
        ui.add_space(4.0);
        let changed = info["changed"].as_bool().unwrap_or(false);
        let mut set: Option<MapDraft> = None;
        if lm.is_2d() {
            ui.label(theme::faint_label("2D-mode map. Keep the same framing as the retail picture so the hero marker lines up."));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(!running, theme::filled_button("Use a picture\u{2026}", theme::ACCENT)).on_hover_text("Any PNG or JPG; fitted into the 2D map's texture").clicked() {
                    pick_picture(ui.ctx().clone());
                }
                let has_custom = changed || matches!(lm.draft, Some(MapDraft::Import(_)));
                if has_custom && lm.draft != Some(MapDraft::Reset) && ui.add_enabled(!running, egui::Button::new("Reset to retail")).clicked() {
                    set = Some(MapDraft::Reset);
                }
            });
            if let Some(d) = set {
                level_map::set_draft(lm, &root, d);
            }
            return;
        }

        // Primary action bar
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!running, theme::filled_button("Draw from level", theme::ACCENT))
                .on_hover_text("Generates a parchment map from walkable floors and exits.")
                .clicked()
            {
                set = Some(MapDraft::Generate(lm.marks));
            }
            if ui.add_enabled(!running, egui::Button::new("Use picture\u{2026}")).on_hover_text("Import any PNG or JPG as the map picture").clicked() {
                pick_picture(ui.ctx().clone());
            }
            let has_custom = changed || matches!(lm.draft, Some(MapDraft::Generate(_)) | Some(MapDraft::Import(_)));
            if has_custom && lm.draft != Some(MapDraft::Reset) && ui.add_enabled(!running, egui::Button::new("Reset")).on_hover_text("Restore the game's original retail map").clicked() {
                set = Some(MapDraft::Reset);
            }
        });
        ui.add_space(4.0);

        // Two clean display toggles
        ui.horizontal_wrapped(|ui| {
            if ui.checkbox(&mut lm.marks, "Exit marks").on_hover_text("Draw green exit bars when generating from the level").changed()
                && matches!(lm.draft, Some(MapDraft::Generate(_))) {
                    set = Some(MapDraft::Generate(lm.marks));
                }
            ui.checkbox(&mut lm.overlay, "Preview on 3D floor").on_hover_text("Overlay the map on the 3D level to verify alignment");
            if lm.overlay {
                ui.add(egui::DragValue::new(&mut lm.overlay_y).speed(0.05).prefix("Y "));
            }
        });
        if lm.overlay && lm.shown_geom.is_none_or(|(s, ..)| s <= 0.0) {
            ui.label(theme::faint_label("Can't preview on floor: this map's world scale or centre is unknown."));
        }

        // Single calm collapsible section for framing, scroll area & retail markers
        let has_bounding = info["has_bounding"].as_bool().unwrap_or(false);
        let tex_w = info["width"].as_f64().unwrap_or(256.0) as f32;
        let tex_h = info["height"].as_f64().unwrap_or(256.0) as f32;
        let area_names: Vec<String> = info["area_panes"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let show_placement = matches!(lm.draft, Some(MapDraft::Import(_)))
            || (changed && !matches!(info["source"].as_str(), Some("generated")));
        let mut layout_edited = false;

        ui.add_space(2.0);
        egui::CollapsingHeader::new(theme::dim_label("Framing & scroll area"))
            .id_salt("map_advanced")
            .default_open(false)
            .show(ui, |ui| {
                if show_placement {
                    ui.label(theme::faint_label("Picture placement on the level (retail maps use 3\u{2013}4 px/m)"));
                    egui::Grid::new("map_place_grid").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                        ui.label(theme::dim_label("Scale"));
                        if ui.add(egui::DragValue::new(&mut lm.scale).speed(0.05).range(0.5..=16.0).suffix(" px/m")).changed() {
                            layout_edited = true;
                        }
                        ui.end_row();
                        ui.label(theme::dim_label("Centre"));
                        ui.horizontal(|ui| {
                            if ui.add(egui::DragValue::new(&mut lm.center[0]).speed(0.1).prefix("X ")).changed() {
                                layout_edited = true;
                            }
                            if ui.add(egui::DragValue::new(&mut lm.center[1]).speed(0.1).prefix("Z ")).changed() {
                                layout_edited = true;
                            }
                        });
                        ui.end_row();
                    });
                    if let Some((s, c, _, _)) = lm.shown_geom.as_mut() {
                        *s = lm.scale;
                        *c = lm.center;
                    }
                    ui.add_space(6.0);
                }

                if has_bounding {
                    let is_locked = lm.custom_bounds
                        && (lm.bounds_size[0] - 320.0).abs() < 0.5
                        && (lm.bounds_size[1] - 240.0).abs() < 0.5
                        && lm.bounds_offset[0].abs() < 0.5
                        && lm.bounds_offset[1].abs() < 0.5;
                    let mode_idx = if !lm.custom_bounds {
                        0
                    } else if is_locked {
                        1
                    } else {
                        2
                    };
                    ui.horizontal(|ui| {
                        ui.label(theme::dim_label("Scroll area"));
                        if let Some(pick) = crate::ui::icons::segmented(
                            ui,
                            &[
                                ("Auto", mode_idx == 0, true, "Fit the whole map texture (default)"),
                                ("Lock screen", mode_idx == 1, true, "Exact 320\u{d7}240 3DS screen \u{2014} no panning (ideal for single rooms or arenas)"),
                                ("Custom", mode_idx == 2, true, "Set custom Bounding_00 pan size and offset"),
                            ],
                        ) {
                            match pick {
                                0 => {
                                    lm.custom_bounds = false;
                                    lm.bounds_size = [tex_w.max(320.0), tex_h.max(240.0)];
                                    lm.bounds_offset = [0.0, 0.0];
                                }
                                1 => {
                                    lm.custom_bounds = true;
                                    lm.bounds_size = [320.0, 240.0];
                                    lm.bounds_offset = [0.0, 0.0];
                                    lm.show_viewport_frame = true;
                                }
                                _ => {
                                    lm.custom_bounds = true;
                                    if is_locked {
                                        lm.bounds_size = [tex_w.max(320.0), tex_h.max(240.0)];
                                    }
                                    lm.show_viewport_frame = true;
                                }
                            }
                            layout_edited = true;
                        }
                    });
                    if mode_idx == 2 {
                        ui.add_space(3.0);
                        egui::Grid::new("map_bounds_grid").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                            ui.label(theme::dim_label("Pan size"));
                            ui.horizontal(|ui| {
                                if ui.add(egui::DragValue::new(&mut lm.bounds_size[0]).range(64.0..=2048.0).speed(2.0).prefix("W ")).changed() {
                                    layout_edited = true;
                                }
                                if ui.add(egui::DragValue::new(&mut lm.bounds_size[1]).range(64.0..=2048.0).speed(2.0).prefix("H ")).changed() {
                                    layout_edited = true;
                                }
                            });
                            ui.end_row();
                            ui.label(theme::dim_label("Offset"));
                            ui.horizontal(|ui| {
                                if ui.add(egui::DragValue::new(&mut lm.bounds_offset[0]).range(-1024.0..=1024.0).speed(1.0).prefix("X ")).changed() {
                                    layout_edited = true;
                                }
                                if ui.add(egui::DragValue::new(&mut lm.bounds_offset[1]).range(-1024.0..=1024.0).speed(1.0).prefix("Y ")).changed() {
                                    layout_edited = true;
                                }
                            });
                            ui.end_row();
                        });
                    }
                    ui.add_space(3.0);
                    ui.checkbox(&mut lm.show_viewport_frame, "Show 3DS screen overlay on preview")
                        .on_hover_text("Draws the blue 320\u{d7}240 3DS screen box and gold pan-limit box on the preview image above");
                }

                if !area_names.is_empty() {
                    let tip = format!("Keep retail exit-label panes ({}) visible instead of hiding them", area_names.join(", "));
                    if ui.checkbox(&mut lm.keep_areas, "Keep retail exit labels").on_hover_text(tip).changed() {
                        layout_edited = true;
                    }
                }
            });

        // Automatically queue a draft when framing/scroll settings are edited so Save to mod writes them
        if layout_edited && set.is_none() && lm.draft.is_none()
            && let Some(cur_png) = lm.shown_png.clone()
        {
            if matches!(info["source"].as_str(), Some("generated")) {
                set = Some(MapDraft::Generate(lm.marks));
            } else {
                set = Some(MapDraft::Import(cur_png));
            }
        }
        if let Some(d) = set {
            level_map::set_draft(lm, &root, d);
        }
    });
    if let Some((title, sub, path)) = enlarge {
        open_lightbox(&mut app.panels.editor.level_card.lightbox, title, sub, path);
    }
}

/// Listening volume of the music previews (shared by every play button of the editor).
fn volume_row(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(theme::dim_label("Volume"));
        let mut v = crate::ui::panels::audio::preview_volume() * 100.0;
        if ui.add(egui::Slider::new(&mut v, 0.0..=100.0).suffix(" %").show_value(true)).changed() {
            crate::ui::panels::audio::preview_set_volume(v / 100.0);
        }
    });
}

fn music_body(app: &mut ViewerApp, ui: &mut egui::Ui) {
    music_body_inner(app, ui);
    volume_row(ui);
    if crate::ui::widgets::btn_small(ui, "Browse music\u{2026}").on_hover_text("Every track by kind, with listening and one-click Day / Night").clicked() {
        app.panels.editor.level_events.music_window = true;
    }
}

fn music_body_inner(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let root = app.dirs.root.clone();
    body(ui, |ui| {
        let missing = unread_here(app);
        let le = &mut app.panels.editor.level_events;
        let Some(m) = le.music.clone() else {
            ui.label(theme::faint_label(missing));
            return;
        };
        if m["entries"].as_array().is_none_or(|a| a.is_empty()) {
            ui.label(theme::faint_label("This level has no music list of its own (it keeps what was playing)."));
            return;
        }
        let bgm = le.bgm.clone();
        let mut play: Option<Option<String>> = None;
        egui::Grid::new("music_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
            ui.label(theme::dim_label("Day"));
            ui.horizontal(|ui| {
                level_events::bgm_pick(ui, &bgm, &mut le.mus_day, "mus_day", &le.playing, &le.music_loading, &mut play);
            });
            ui.end_row();
            ui.label(theme::dim_label("Night"));
            ui.horizontal(|ui| {
                let mut items = vec![(-1i64, "Same as day".to_string(), String::new())];
                items.extend(level_events::bgm_items(&bgm));
                let sel = if le.mus_night < 0 { "Same as day".to_string() } else { level_events::bgm_name(&bgm, le.mus_night) };
                let _ = search_pick_pub(ui, "mus_night", sel, &items, &mut le.mus_night);
                let id = if le.mus_night < 0 { le.mus_day } else { le.mus_night };
                level_events::play_button(ui, &bgm, id, &le.playing, &le.music_loading, &mut play);
            });
            ui.end_row();
        });
        let story = m["entries"].as_array().map(|a| a.len().saturating_sub(1)).unwrap_or(0);
        if story > 0 {
            ui.checkbox(&mut le.mus_story, "Keep it all through the story")
                .on_hover_text(format!("The level switches to other music at {story} points of the story. Ticked, those change too; unticked, only the normal track changes."));
        }
        let shared: Vec<String> = m["shared_with"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str().map(|n| crate::ui::panels::level_kind::readable_level(n, false))).collect())
            .unwrap_or_default();
        if !shared.is_empty() {
            let mut uniq: Vec<String> = Vec::new();
            for s in shared {
                if !uniq.contains(&s) {
                    uniq.push(s);
                }
            }
            let more = uniq.len().saturating_sub(4);
            let mut t = uniq.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
            if more > 0 {
                t.push_str(&format!(" and {more} more"));
            }
            ui.label(egui::RichText::new(format!("Also plays in {t}")).color(theme::WARN).small())
                .on_hover_text("These levels share one music list with this level, so they change too");
        }
        if let Some(p) = play {
            level_events::play(le, &root, p);
        }
    });
}

/// level_events' searchable list, for the card.
fn search_pick_pub(ui: &mut egui::Ui, salt: &str, sel: String, items: &[(i64, String, String)], cur: &mut i64) -> bool {
    level_events::search_pick_for(ui, salt, sel, 210.0, items, cur)
}

fn battle_body(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let root = app.dirs.root.clone();
    let in_2d = app.panels.editor.view2d.on;
    let t3 = current_backdrop_tex(app, ui, false);
    let t2 = current_backdrop_tex(app, ui, true);
    let mut browse = false;
    let mut enlarge: Option<(String, String, std::path::PathBuf)> = None;
    body(ui, |ui| {
        let missing = unread_here(app);
        let le = &mut app.panels.editor.level_events;
        let Some(b) = le.battle.clone() else {
            ui.label(theme::faint_label(missing));
            return;
        };
        if b["no_3d_floor"].as_bool() == Some(true) {
            ui.label(theme::faint_label("This level has no 3D floor. Its random battles in 2D mode take the backdrop from the 2D map's terrain, which the editor cannot change yet. Boss battles can still be given a place on the \u{201c}Start a battle\u{201d} step of an event."));
        } else if b["stage"].as_i64() == Some(65535) {
            ui.label(theme::faint_label("Monsters don't attack on this ground."));
        } else {
            let before = le.battle_pick;
            let items: Vec<(i64, String, String)> = le.stages.iter().map(|(i, n)| (*i, n.clone(), format!("battle background {i}"))).collect();
            let bg_items: Vec<(i64, String, String)> = le.bg2d.iter().map(|(i, n, f)| (*i, n.clone(), format!("{f} (2d/battle2/background)"))).collect();
            egui::Grid::new("card_battle_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                let rows: [(&str, bool); 2] = if in_2d { [("2D mode", true), ("3D mode", false)] } else { [("3D mode", false), ("2D mode", true)] };
                for (label, two) in rows {
                    ui.label(theme::dim_label(label));
                    if two {
                        let sel = level_events::bg2d_name(le, le.bg2d_pick);
                        level_events::search_pick_for(ui, "card_bg2d", sel, 240.0, &bg_items, &mut le.bg2d_pick);
                    } else {
                        let sel = level_events::stage_name(&le.stages, le.battle_pick);
                        level_events::search_pick_for(ui, "card_stage", sel, 240.0, &items, &mut le.battle_pick);
                    }
                    ui.end_row();
                }
            });
            // a new 3D place brings the 2D backdrop the game pairs with it
            if le.battle_pick != before
                && let Some(b2) = le.stage_bg2d.get(&le.battle_pick) {
                    le.bg2d_pick = *b2;
                }
            // pictures of the current choice (click to enlarge)
            let p3 = le.stages_level.get(&le.battle_pick).map(|lv| {
                (level_events::stage_name(&le.stages, le.battle_pick), format!("3D battle backdrop \u{b7} {lv}"), previews_dir(&root).join("bg3d").join(format!("{lv}.png")))
            });
            let p2 = le.bg2d.iter().find(|b| b.0 == le.bg2d_pick).map(|b| {
                (b.1.clone(), format!("2D battle backdrop \u{b7} {}", b.2), previews_dir(&root).join("bg2d").join(format!("{}.png", b.2)))
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 8.0) / 2.0;
                let order = if in_2d { [(t2.clone(), "2D", p2), (t3.clone(), "3D", p3)] } else { [(t3.clone(), "3D", p3), (t2.clone(), "2D", p2)] };
                for (t, label, info) in order {
                    ui.vertical(|ui| {
                        match t {
                            Some(t) => {
                                let [tw, th] = t.size();
                                let r = ui.add(
                                    egui::Image::new(&t)
                                        .fit_to_exact_size(egui::vec2(w, w * th as f32 / tw as f32))
                                        .corner_radius(3.0)
                                        .sense(egui::Sense::click()),
                                );
                                if r.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                let tip = match &info {
                                    Some((title, sub, _)) => format!("Click to enlarge\n{title}\n{sub}"),
                                    None => "Click to enlarge".into(),
                                };
                                if r.on_hover_text(tip).clicked()
                                    && let Some(info) = info {
                                        enlarge = Some(info);
                                    }
                            }
                            None => {
                                ui.add_sized([w, w * 0.4], egui::Label::new(theme::faint_label("no preview")));
                            }
                        }
                        ui.label(theme::faint_label(label));
                    });
                }
            });
            ui.label(theme::faint_label("Random battles in this level. The 2D backdrop follows the 3D place unless you pick another. Only this level changes: its floors get their own copy of the ground types."));
        }
        ui.add_space(6.0);
        browse = crate::ui::widgets::btn(ui, "Browse backdrops\u{2026}").on_hover_text("Every battle place with a picture, 3D and 2D").clicked();
        ui.label(theme::faint_label("Boss battles: choose their place and music on the \u{201c}Start a battle\u{201d} step of an event."));
    });
    if let Some((title, sub, path)) = enlarge {
        open_lightbox(&mut app.panels.editor.level_card.lightbox, title, sub, path);
    }
    if browse {
        open_gallery(app, if in_2d { 1 } else { 0 });
    }
}

fn events_body(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene) {
    let root = app.dirs.root.clone();
    let mut open: Option<(Option<usize>, u8)> = None;
    let actor_ids: Vec<i64> = scene
        .objects
        .iter()
        .filter(|o| !o.deleted && o.kind == "actor")
        .filter_map(|o| o.props.iter().find(|p| p.name == "entity id").map(|p| p.value))
        .collect();
    let retail = crate::ui::panels::retail_events::for_level(&root, &scene.id, &actor_ids);
    body(ui, |ui| {
        let le = &app.panels.editor.level_events;
        let Some(doc) = le.doc.as_ref() else { return };
        let ctx = level_events::scene_ctx(le, scene, &root);
        let evs = doc["events"].as_array().cloned().unwrap_or_default();
        if !evs.is_empty() {
            ui.label(egui::RichText::new("CUSTOM EVENTS").color(theme::TEXT_FAINT).size(10.0).strong());
            for (i, e) in evs.iter().enumerate() {
                let r = ui.add(egui::Button::new(egui::RichText::new(e["name"].as_str().unwrap_or("Event")).color(theme::TEXT)).frame(false));
                ui.label(theme::faint_label(level_events::trigger_sentence(&ctx, &e["trigger"])));
                if r.on_hover_text("Open in the event editor").clicked() {
                    open = Some((Some(i), 0));
                }
                ui.add_space(2.0);
            }
        }
        let here: Vec<_> = retail.events.iter().filter(|e| e.for_this_level).collect();
        if !here.is_empty() {
            if !evs.is_empty() {
                ui.add_space(4.0);
            }
            ui.label(egui::RichText::new(format!("IN-GAME EVENTS ({})", here.len())).color(theme::TEXT_FAINT).size(10.0).strong());
            for ev in here.iter().take(5) {
                ui.label(egui::RichText::new(format!("\u{2022} {}  ({})", ev.function, ev.area)).color(theme::TEXT_DIM).size(11.5))
                    .on_hover_text(&ev.summary_line);
            }
            if here.len() > 5 {
                ui.label(theme::faint_label(format!("\u{2026} and {} more in the Event Editor", here.len() - 5)));
            }
        } else if evs.is_empty() {
            ui.label(theme::faint_label("Add boss fights, custom NPC dialogue, cutscenes, or conditional exits without writing Squirrel code."));
        }
        let mut rules = Vec::new();
        for c in doc["conditions"].as_array().into_iter().flatten() {
            rules.push(format!("{} appears only while {}", level_events::actor_name(&ctx, c["actor"].as_i64().unwrap_or(0)), level_events::cond_text(&ctx, &c["visible_if"])));
        }
        for x in doc["exits"].as_array().into_iter().flatten() {
            let n = ctx.exits.iter().find(|(m, l, _)| Some(*m) == x["map"].as_i64() && Some(*l) == x["locator"].as_i64()).map(|e| e.2.clone()).unwrap_or_else(|| "An exit".into());
            rules.push(format!("{n} works only while {}", level_events::cond_text(&ctx, &x["works_if"])));
        }
        if !rules.is_empty() {
            ui.add_space(4.0);
            for r in rules {
                if ui.add(egui::Label::new(theme::dim_label(r)).sense(egui::Sense::click())).on_hover_text("Open the rules").clicked() {
                    open = Some((None, 1));
                }
            }
        }
        ui.add_space(6.0);
        if ui.add(theme::filled_button("Open Event Editor", theme::ACCENT)).clicked() {
            open = Some((None, 0));
        }
    });
    if let Some((sel, tab)) = open {
        level_events::open_window(app, sel, tab);
    }
}

fn details_body(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene) {
    let root = app.dirs.root.clone();
    let mut isolate_now = false;
    body(ui, |ui| {
        let busy = app.panels.editor.level_tools.job.running();
        let missing = unread_here(app);
        let lt = &mut app.panels.editor.level_tools;
        let Some(edit) = lt.settings_edit.as_mut() else {
            ui.label(theme::faint_label(missing));
            return;
        };
        egui::Grid::new("details_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
            ui.label(theme::dim_label("Type"));
            egui::ComboBox::from_id_salt("card_map_type").selected_text(type_label(edit.map_type)).width(180.0).show_ui(ui, |ui| {
                for t in 0..=11i64 {
                    ui.selectable_value(&mut edit.map_type, t, type_label(t));
                }
            })
            .response
            .on_hover_text("Town, dungeon, field \u{2026}: decides whether monsters appear and how the camera works");
            ui.end_row();
            ui.label(theme::dim_label("Characters"));
            crate::ui::panels::level_kind::shared_picker(ui, "card_region", crate::ui::panels::level_kind::Shared::Region, &mut edit.region, &scene.id);
            ui.end_row();
            ui.label(theme::dim_label("Script & music"));
            crate::ui::panels::level_kind::shared_picker(ui, "card_area", crate::ui::panels::level_kind::Shared::Area, &mut edit.area, &scene.id);
            ui.end_row();
            if !edit.bg.is_empty() {
                ui.label(theme::dim_label("3D background"));
                if edit.bg_shared_with.is_empty() {
                    ui.label(egui::RichText::new(format!("{} (unique to this level)", edit.bg)).color(theme::OK).size(12.0));
                } else {
                    let preview: String = edit.bg_shared_with.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
                    let more = if edit.bg_shared_with.len() > 3 {
                        format!(" +{}", edit.bg_shared_with.len() - 3)
                    } else {
                        String::new()
                    };
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "{} (shared with {}: {preview}{more})",
                                edit.bg,
                                edit.bg_shared_with.len()
                            ))
                            .color(theme::WARN)
                            .size(11.5),
                        );
                        if ui
                            .add_enabled(!busy, egui::Button::new("Make 3D background unique"))
                            .on_hover_text(
                                "Clones this room's 3D background & collision onto a dedicated unused slot and redirects level_map (+0x0E/+0x10) so geometry/collision edits only affect this room (e.g. Heliodor Well).",
                            )
                            .clicked()
                        {
                            isolate_now = true;
                        }
                    });
                }
                ui.end_row();
            }
        });
        ui.label(theme::faint_label(format!("Level {} \u{b7} map id {}", scene.id, edit.map_id)));
    });
    if isolate_now {
        let md = root.join("mod").to_string_lossy().into_owned();
        let lt = &mut app.panels.editor.level_tools;
        lt.job_kind = "isolate_bg".into();
        lt.job_msg = "Isolating 3D background\u{2026}".into();
        lt.job.start(
            &root,
            "Isolating 3D background",
            "tools.level_settings",
            vec!["isolate-bg".into(), scene.id.clone(), "--mod".into(), md],
            None,
        );
    }
}

// ------------------------------------------------------------------------------------------------------- gallery
/// The preview gallery: every battle place (3D and 2D) and every bottom-screen map (3D and 2D) with a picture.
/// Nothing is shipped pre-made; pictures are made on demand on this PC and kept in build/previews/:
/// * 2D backdrops and maps: `python -m tools.preview_cache make` decodes them from the game files (mod/ first, so custom
///   and replaced maps show as the mod has them);
/// * 3D battle places: rendered here with Studio's own OpenGL renderer (offscreen) from the stage's converted model,
///   the same model the Level Editor shows.
#[derive(Default)]
pub struct Gallery {
    pub(super) open: bool,
    /// 0 3D backdrops, 1 2D backdrops, 2 3D maps, 3 2D maps
    pub(super) tab: u8,
    filter: String,
    /// `preview_cache list` output
    list: Option<serde_json::Value>,
    job: crate::ui::tool_job::ToolJob,
    job_kind: String,
    made_this_session: bool,
    msg: String,
    tex: std::collections::HashMap<String, Option<egui::TextureHandle>>,
    /// why a picture is missing (shown on hover), and when it was last tried
    failed: std::collections::HashMap<String, String>,
    failed_at: std::collections::HashMap<String, std::time::Instant>,
    stages: StageRenders,
    /// last map picked from the gallery for a level: (for_level, tab, picked_level)
    picked_map: Option<(String, u8, String)>,
}

/// 3D battle place previews: models load on worker threads, a paint callback renders them offscreen.
#[derive(Default)]
struct StageRenders {
    asked: std::collections::HashSet<String>,
    loaded: std::sync::Arc<std::sync::Mutex<Vec<(String, std::sync::Arc<crate::render::mesh::Mesh>)>>>,
    done: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    loading: usize,
}

const PREVIEW_W: i32 = 400;
const PREVIEW_H: i32 = 225;

fn previews_dir(root: &std::path::Path) -> std::path::PathBuf {
    root.join("build").join("previews")
}

/// The room model the editor shows for a level (game_assets/models, from the project's own conversion).
fn room_model(root: &std::path::Path, level: &str) -> Option<std::path::PathBuf> {
    let scene = std::fs::read_to_string(root.join("game_assets/maps").join(level).join("scene.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    if let Some(bch) = scene.as_ref().and_then(|v| v["background_bch"].as_str().map(str::to_owned))
        && let Some(p) = background_obj(root, level, &bch) {
            return Some(p);
        }
    let direct = root.join("game_assets/models/packs/3d/bg").join(level).join(level).join(format!("{level}.obj"));
    if direct.is_file() {
        return Some(direct);
    }
    sibling_background(root, level)
}

fn mtime(p: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// Ask for a 3D battle place preview (no-op when it is fresh or already asked).
fn want_stage(g: &mut Gallery, root: &std::path::Path, level: &str) {
    if g.stages.asked.contains(level) {
        return;
    }
    g.stages.asked.insert(level.to_string());
    let Some(model) = room_model(root, level) else { return };
    let png = previews_dir(root).join("bg3d").join(format!("{level}.png"));
    if let (Some(a), Some(b)) = (mtime(&png), mtime(&model))
        && a >= b {
            return;
        }
    let loaded = g.stages.loaded.clone();
    let lv = level.to_string();
    g.stages.loading += 1;
    std::thread::spawn(move || {
        if let Ok(mesh) = crate::render::mesh::load_obj(&model)
            && let Ok(mut l) = loaded.lock() {
                l.push((lv, std::sync::Arc::new(mesh)));
            }
    });
}

static THUMB_RENDERER: std::sync::Mutex<Option<crate::render::gpu::GlRenderer>> = std::sync::Mutex::new(None);

/// A 1-pixel paint callback that renders one loaded stage per frame into build/previews/bg3d/<level>.png.
fn stage_render_callback(ui: &mut egui::Ui, g: &mut Gallery, root: &std::path::Path) {
    let (loaded, done) = (g.stages.loaded.clone(), g.stages.done.clone());
    if loaded.lock().map(|l| l.is_empty()).unwrap_or(true) {
        return;
    }
    let dir = previews_dir(root).join("bg3d");
    let rect = egui::Rect::from_min_size(ui.max_rect().min, egui::vec2(1.0, 1.0));
    ui.painter().add(egui::PaintCallback {
        rect,
        callback: std::sync::Arc::new(eframe::egui_glow::CallbackFn::new(move |_info, painter| {
            let Some((level, mesh)) = loaded.lock().ok().and_then(|mut l| l.pop()) else { return };
            let Ok(mut slot) = THUMB_RENDERER.lock() else { return };
            if slot.is_none() {
                match crate::render::gpu::GlRenderer::new(painter.gl().clone()) {
                    Ok(r) => *slot = Some(r),
                    Err(e) => {
                        eprintln!("preview renderer: {e}");
                        return;
                    }
                }
            }
            let Some(r) = slot.as_mut() else { return };
            let id = 0x5747_0000_0000u64 ^ level.bytes().fold(0u64, |h, b| h.wrapping_mul(131).wrapping_add(b as u64));
            if r.upload(id, &mesh).is_err() {
                return;
            }
            r.set_instances(Vec::new());
            r.set_vis_overrides(None);
            // eye 9 m in front of the stage centre at 2.6 m, looking slightly down over the middle (a battle view);
            // the target lies far behind so the far plane reaches the scenery
            let cam = Camera { azimuth: 0.0, elevation: 9.9, distance: 40.6, target: Vec3::new(0.0, -4.4, -31.0), fov: 50.0, ..Camera::default() };
            let opts = crate::render::gpu::RenderOptions { show_grid: false, show_axes: false, background: [0.55, 0.68, 0.82], ..Default::default() };
            match r.render_offscreen(PREVIEW_W, PREVIEW_H, &cam, &opts) {
                Ok(px) => {
                    let _ = std::fs::create_dir_all(&dir);
                    let path = dir.join(format!("{level}.png"));
                    if image::save_buffer(&path, &px, PREVIEW_W as u32, PREVIEW_H as u32, image::ExtendedColorType::Rgba8).is_ok()
                        && let Ok(mut d) = done.lock() {
                            d.push(level);
                        }
                }
                Err(e) => eprintln!("preview {level}: {e}"),
            }
        })),
    });
    ui.ctx().request_repaint();
}

/// After renders / the decode job: forget textures so new files are read.
fn gallery_poll(g: &mut Gallery, root: &std::path::Path) {
    let done: Vec<String> = g.stages.done.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default();
    for lv in done {
        g.stages.loading = g.stages.loading.saturating_sub(1);
        g.tex.remove(&format!("bg3d/{lv}.png"));
    }
    if let Some(res) = g.job.poll() {
        let kind = std::mem::take(&mut g.job_kind);
        if !res.ok {
            g.msg = format!("Failed: {}", res.summary());
        } else if kind == "list" {
            let last = res.stdout.lines().rev().find(|l| l.trim_start().starts_with('{')).unwrap_or("");
            g.list = serde_json::from_str(last).ok();
            if !g.made_this_session {
                g.made_this_session = true;
                g.job_kind = "make".into();
                g.msg = "Making previews from the game files\u{2026}".into();
                g.job.start(root, "Making previews", "tools.preview_cache", vec!["make".into(), "--mod".into(), level_events::mod_dir(root), "--out".into(), root.join("build").join("previews").to_string_lossy().into_owned()], None);
            }
        } else {
            g.msg.clear();
            // files appeared: retry everything that had none
            g.tex.retain(|_, t| t.is_some());
            g.tex.retain(|k, _| !k.starts_with("bg2d/") && !k.starts_with("map"));
        }
    }
}

pub(super) fn open_gallery(app: &mut ViewerApp, tab: u8) {
    let root = app.dirs.root.clone();
    let g = &mut app.panels.editor.level_card.gallery;
    g.open = true;
    g.tab = tab;
    g.filter.clear();
    // a place whose model changed since (Blender, an update of the model files) gets a new picture
    g.stages.asked.clear();
    if !g.job.running() {
        // the list follows the mod: read it each time the gallery opens
        g.job_kind = "list".into();
        g.job.start(&root, "Listing previews", "tools.preview_cache", vec!["list".into(), "--mod".into(), level_events::mod_dir(&root), "--out".into(), root.join("build").join("previews").to_string_lossy().into_owned()], None);
    }
}

pub(crate) fn shot_gallery(app: &mut ViewerApp, filter: &str) {
    open_gallery(app, 0);
    app.panels.editor.level_card.gallery.filter = filter.to_string();
}

/// Texture of a preview file (path relative to build/previews); at most `budget` new loads per frame.
fn preview_tex(g: &mut Gallery, ctx: &egui::Context, root: &std::path::Path, rel: &str, budget: &mut u32) -> Option<egui::TextureHandle> {
    match g.tex.get(rel) {
        Some(Some(t)) => return Some(t.clone()),
        // a failed load is retried every few seconds (the file may still be being written)
        Some(None) if g.failed_at.get(rel).is_some_and(|at| at.elapsed().as_secs_f32() < 3.0) => {
            ctx.request_repaint_after(std::time::Duration::from_secs(3));
            return None;
        }
        _ => {}
    }
    if *budget == 0 {
        ctx.request_repaint();
        return None;
    }
    *budget -= 1;
    let path = previews_dir(root).join(rel);
    let t = match crate::utils::decode_image(&path, Some(400)) {
        Ok(img) => {
            g.failed.remove(rel);
            Some(ctx.load_texture(format!("gallery/{rel}/{:?}", mtime(&path)), img, egui::TextureOptions::NEAREST))
        }
        Err(e) => {
            let why = if path.is_file() { format!("could not read {}: {e}", path.shown()) } else { format!("not made yet: {}", path.shown()) };
            g.failed.insert(rel.to_string(), why);
            g.failed_at.insert(rel.to_string(), std::time::Instant::now());
            None
        }
    };
    g.tex.insert(rel.to_string(), t.clone());
    t
}

/// Preview of the level's current backdrop (3D or 2D), for the Battles body. Asks for it when missing.
fn current_backdrop_tex(app: &mut ViewerApp, ui: &mut egui::Ui, two_d: bool) -> Option<egui::TextureHandle> {
    let root = app.dirs.root.clone();
    let le = &app.panels.editor.level_events;
    let rel = if two_d {
        let name = le.bg2d.iter().find(|b| b.0 == le.bg2d_pick).map(|b| b.2.clone())?;
        if !previews_dir(&root).join("bg2d").join(format!("{name}.png")).is_file() {
            let g = &mut app.panels.editor.level_card.gallery;
            if !g.job.running() && !g.made_this_session {
                g.made_this_session = true;
                g.job_kind = "make".into();
                g.job.start(&root, "Making previews", "tools.preview_cache", vec!["make".into(), "--only".into(), "bg2d".into(), "--mod".into(), level_events::mod_dir(&root), "--out".into(), root.join("build").join("previews").to_string_lossy().into_owned()], None);
            }
        }
        format!("bg2d/{name}.png")
    } else {
        let lv = le.stages_level.get(&le.battle_pick).cloned()?;
        let g = &mut app.panels.editor.level_card.gallery;
        want_stage(g, &root, &lv);
        format!("bg3d/{lv}.png")
    };
    let g = &mut app.panels.editor.level_card.gallery;
    gallery_poll(g, &root);
    stage_render_callback(ui, g, &root);
    let mut budget = 4;
    preview_tex(g, ui.ctx(), &root, &rel, &mut budget)
}

#[derive(Clone)]
struct GalleryItem {
    key: String,
    file: String,
    title: String,
    sub: String,
    selected: bool,
    stage: Option<String>,
}

fn lightbox_window(app: &mut ViewerApp, ctx: &egui::Context) {
    if !app.panels.editor.level_card.lightbox.open {
        return;
    }
    let lb = &mut app.panels.editor.level_card.lightbox;
    let mut open = true;
    let subtitle = lb.title.clone();
    let screen = ctx.content_rect().size();
    // A lightbox: big, centred, dimmed backdrop; a click beside the picture closes it.
    crate::ui::window::AppWindow::modal("level_preview_lightbox", "Preview")
        .subtitle(subtitle)
        .size((screen.x * 0.8).max(760.0), (screen.y * 0.8).max(540.0))
        .fixed_height((screen.y * 0.8).max(540.0))
        .dismiss_outside(true)
        .show(ctx, &mut open, |ui| {
            // Load full-resolution texture on demand
            let tex = if let Some(path) = lb.path.clone() {
                let needs_load = lb.tex.as_ref().is_none_or(|(p, _)| p != &path);
                if needs_load {
                    lb.tex = crate::utils::decode_image(&path, None)
                        .ok()
                        .map(|img| (path.clone(), ctx.load_texture(format!("lightbox/{}/{:?}", path.shown(), mtime(&path)), img, egui::TextureOptions::NEAREST)));
                }
                lb.tex.as_ref().map(|(_, t)| t.clone())
            } else {
                None
            };
            let native = tex.as_ref().map(|t| {
                let [w, h] = t.size();
                egui::vec2(w.max(1) as f32, h.max(1) as f32)
            });

            // Top bar: subtitle + zoom controls
            ui.horizontal(|ui| {
                if !lb.subtitle.is_empty() {
                    ui.label(theme::faint_label(&lb.subtitle));
                }
                if let Some(sz) = native {
                    ui.label(theme::faint_label(format!("\u{b7}  {}\u{d7}{}", sz.x as u32, sz.y as u32)));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.selectable_label(lb.zoom == Some(2.0), "200%").clicked() {
                        lb.zoom = Some(2.0);
                    }
                    if ui.selectable_label(lb.zoom == Some(1.0), "100%").clicked() {
                        lb.zoom = Some(1.0);
                    }
                    if crate::ui::widgets::btn_small(ui, "+").on_hover_text("Zoom in (mouse wheel)").clicked() {
                        let cur = lb.zoom.unwrap_or(1.0);
                        lb.zoom = Some((cur * 1.25).clamp(0.25, 8.0));
                    }
                    let pct = match lb.zoom {
                        Some(z) => format!("{}%", (z * 100.0).round() as i32),
                        None => "Fit".into(),
                    };
                    ui.label(theme::dim_label(pct));
                    if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Minus, true, "Zoom out (mouse wheel)").clicked() {
                        let cur = lb.zoom.unwrap_or(1.0);
                        lb.zoom = Some((cur / 1.25).clamp(0.25, 8.0));
                    }
                    if ui.selectable_label(lb.zoom.is_none(), "Fit").on_hover_text("Fit to window (double-click image to toggle)").clicked() {
                        lb.zoom = None;
                    }
                });
            });
            ui.separator();

            let Some(tex) = tex else {
                ui.centered_and_justified(|ui| {
                    ui.label(theme::faint_label("No picture available yet."));
                });
                return;
            };
            let native = native.unwrap_or(egui::vec2(400.0, 225.0));
            let avail = ui.available_size();
            let fit_scale = (avail.x / native.x).min(avail.y / native.y).max(0.1);
            let scale = lb.zoom.unwrap_or(fit_scale);
            let draw_size = native * scale;

            let scroll_out = egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                let pad_x = ((avail.x - draw_size.x) * 0.5).max(0.0);
                let pad_y = ((avail.y - draw_size.y) * 0.5).max(0.0);
                ui.add_space(pad_y);
                ui.horizontal(|ui| {
                    ui.add_space(pad_x);
                    let resp = ui.add(egui::Image::new(&tex).fit_to_exact_size(draw_size).corner_radius(3.0).sense(egui::Sense::click()));
                    if resp.double_clicked() {
                        lb.zoom = if lb.zoom.is_none() { Some(2.0) } else { None };
                    }
                    resp
                })
                .inner
            });
            if scroll_out.inner.hovered() || ui.rect_contains_pointer(scroll_out.inner_rect) {
                let dy = ui.input(|i| i.smooth_scroll_delta.y);
                if dy != 0.0 && ui.input(|i| i.modifiers.ctrl || lb.zoom.is_none() || (draw_size.x <= avail.x && draw_size.y <= avail.y)) {
                    let cur = lb.zoom.unwrap_or(fit_scale);
                    lb.zoom = Some((cur * (1.0 + dy * 0.0025)).clamp(0.25, 8.0));
                }
            }
        });
    app.panels.editor.level_card.lightbox.open = open;
}

pub(super) fn gallery_window(app: &mut ViewerApp, ctx: &egui::Context) {
    lightbox_window(app, ctx);
    // DQXI_EDITOR_GALLERY=<tab 0-3> opens the gallery at start (scripted screenshots)
    static START: std::sync::Once = std::sync::Once::new();
    let mut start_tab: Option<u8> = None;
    START.call_once(|| {
        start_tab = std::env::var("DQXI_EDITOR_GALLERY").ok().and_then(|v| v.parse::<u8>().ok());
    });
    if let Some(t) = start_tab {
        open_gallery(app, t.min(3));
    }
    if !app.panels.editor.level_card.gallery.open {
        return;
    }
    let root = app.dirs.root.clone();
    gallery_poll(&mut app.panels.editor.level_card.gallery, &root);
    let mut open = true;
    let mut pick3: Option<i64> = None;
    let mut pick2: Option<i64> = None;
    let mut pick_map: Option<String> = None;
    let mut enlarge: Option<(String, String, std::path::PathBuf)> = None;
    let lm_2d = app.panels.editor.level_map.is_2d();
    let has_floor = app
        .panels
        .editor
        .level_events
        .battle
        .as_ref()
        .is_some_and(|b| b["no_3d_floor"].as_bool() != Some(true) && b["stage"].as_i64() != Some(65535));
    let cur3 = app.panels.editor.level_events.battle_pick;
    let cur2 = app.panels.editor.level_events.bg2d_pick;
    let stages = app.panels.editor.level_events.stages.clone();
    let bg2d_names = app.panels.editor.level_events.bg2d.clone();
    let level = app.panels.editor.level_events.for_level.clone();
    crate::ui::window::AppWindow::floating("level_gallery", "Previews")
        .subtitle(crate::ui::panels::level_kind::readable_level(&level, false))
        .size(980.0, 640.0)
        .min_size(640.0, 360.0)
        .show(ctx, &mut open, |ui| {
            let g = &mut app.panels.editor.level_card.gallery;
            ui.horizontal(|ui| {
                if let Some(i) = crate::ui::icons::segmented(
                    ui,
                    &[
                        ("Battles \u{b7} 3D", g.tab == 0, true, "3D battle places, rendered here from their models (the sky is not drawn)"),
                        ("Battles \u{b7} 2D", g.tab == 1, true, "2D-mode battle backdrops (daytime picture)"),
                        ("Maps \u{b7} 3D", g.tab == 2, true, "Bottom-screen maps of 3D mode (as the mod has them)"),
                        ("Maps \u{b7} 2D", g.tab == 3, true, "Bottom-screen maps of 2D mode (as the mod has them)"),
                    ],
                ) {
                    g.tab = i as u8;
                }
                ui.add(egui::TextEdit::singleline(&mut g.filter).hint_text("search\u{2026}").desired_width(180.0));
                if ui.add_enabled(!g.job.running(), egui::Button::new("Refresh")).on_hover_text("Read the pictures again and remake any that are missing or older than the game / mod files").clicked() {
                    g.tex.clear();
                    g.failed.clear();
                    g.failed_at.clear();
                    g.list = None;
                    g.made_this_session = false;
                    g.job_kind = "list".into();
                    g.job.start(&root, "Listing previews", "tools.preview_cache", vec!["list".into(), "--mod".into(), level_events::mod_dir(&root), "--out".into(), root.join("build").join("previews").to_string_lossy().into_owned()], None);
                }
                if g.job.running() || g.stages.loading > 0 {
                    ui.spinner();
                    let what = if g.job.running() { g.job.label.clone() } else { format!("Rendering {} place(s)", g.stages.loading) };
                    ui.label(theme::faint_label(what));
                }
            });
            if g.msg.starts_with("Failed") {
                ui.label(egui::RichText::new(&g.msg).color(theme::ERR).small());
            }
            ui.separator();
            let Some(list) = g.list.clone() else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(theme::faint_label("Reading what the game has\u{2026}"));
                });
                return;
            };
            let active_map = g
                .picked_map
                .as_ref()
                .filter(|(lv, tab, _)| lv == &level && *tab == g.tab)
                .map(|(_, _, p)| p.as_str())
                .unwrap_or(level.as_str());
            let mut items: Vec<GalleryItem> = Vec::new();
            match g.tab {
                0 => {
                    for e in list["bg3d"].as_array().into_iter().flatten() {
                        let n = e["id"].as_i64().unwrap_or(-1);
                        let lv = e["level"].as_str().unwrap_or("").to_string();
                        items.push(GalleryItem {
                            key: n.to_string(),
                            file: format!("bg3d/{lv}.png"),
                            title: level_events::stage_name(&stages, n),
                            sub: lv.clone(),
                            selected: n == cur3,
                            stage: Some(lv),
                        });
                    }
                }
                1 => {
                    for e in list["bg2d"].as_array().into_iter().flatten() {
                        let n = e["id"].as_i64().unwrap_or(-1);
                        let file = e["name"].as_str().unwrap_or("").to_string();
                        let title = bg2d_names.iter().find(|b| b.0 == n).map(|b| b.1.clone()).unwrap_or_else(|| file.clone());
                        items.push(GalleryItem {
                            key: n.to_string(),
                            file: format!("bg2d/{file}.png"),
                            title,
                            sub: file,
                            selected: n == cur2,
                            stage: None,
                        });
                    }
                }
                t => {
                    let key = if t == 2 { "map3d" } else { "map2d" };
                    for lv in list[key].as_array().into_iter().flatten().filter_map(|x| x.as_str()) {
                        let title = crate::ui::panels::level_kind::readable_level(lv, false);
                        items.push(GalleryItem {
                            key: lv.to_string(),
                            file: format!("{key}/{lv}.png"),
                            title,
                            sub: lv.to_string(),
                            selected: lv == active_map,
                            stage: None,
                        });
                    }
                }
            }
            // Keep the selected item for the left preview pane even while filtering the list
            let selected_item = items.iter().find(|i| i.selected).cloned();
            let needle = g.filter.to_lowercase();
            items.retain(|i| needle.is_empty() || i.title.to_lowercase().contains(&needle) || i.sub.to_lowercase().contains(&needle));
            // Stable alphabetical order: selecting an item never reorders the grid
            items.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()).then(a.sub.cmp(&b.sub)));

            let wide = g.tab <= 1;
            let (cw, ch) = if wide { (204.0, 116.0) } else { (146.0, 146.0) };
            let mut budget: u32 = 8;
            stage_render_callback(ui, g, &root);
            let busy = g.job.running();
            let hint = match g.tab {
                0 if has_floor => "Click a backdrop to use it for this level's random battles (the 2D backdrop follows). Save to mod writes it.",
                1 if has_floor => "Click a backdrop to use it for this level's random battles in 2D mode. Save to mod writes it.",
                0 | 1 => "This level has no random battles that can be changed here: browsing only.",
                2 if !lm_2d => "Click a map to copy its picture into this level's 3D map (a draft until Save to mod).",
                3 if lm_2d => "Click a map to copy its picture into this level's 2D map (a draft until Save to mod).",
                _ => "Browsing only: switch the editor to this mode (3D / 2D) to use one here.",
            };
            let mode_label = match g.tab {
                0 => "3D battle backdrop",
                1 => "2D battle backdrop",
                2 => "3D bottom-screen map",
                _ => "2D bottom-screen map",
            };

            let total_w = ui.available_width();
            let total_h = ui.available_height().max(200.0);
            let left_w = 300.0f32.min((total_w * 0.38).max(220.0));
            let right_w = (total_w - left_w - 10.0).max(220.0);
            ui.horizontal_top(|ui| {
                // ---- Left pane: currently selected item + enlarge/zoom
                ui.allocate_ui_with_layout(
                    egui::vec2(left_w, total_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        egui::Frame::new()
                            .fill(theme::BG_PANEL)
                            .stroke(egui::Stroke::new(1.0, theme::BORDER))
                            .corner_radius(5.0)
                            .inner_margin(egui::Margin::same(10))
                            .show(ui, |ui| {
                                let inner_w = (left_w - 22.0).max(160.0);
                                ui.set_width(inner_w);
                                ui.set_max_width(inner_w);
                                ui.set_min_height((total_h - 22.0).max(120.0));
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new("Selected").strong().color(theme::ACCENT));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(theme::faint_label(mode_label));
                                    });
                                });
                                ui.add_space(6.0);
                                if let Some(sel) = &selected_item {
                                    if let Some(lv) = &sel.stage {
                                        want_stage(g, &root, lv);
                                    }
                                    let pw = inner_w;
                                    let ph = if wide { pw * 0.58 } else { pw.min(260.0) };
                                    let (img_rect, img_resp) = ui.allocate_exact_size(egui::vec2(pw, ph), egui::Sense::click());
                                    let p = ui.painter_at(img_rect);
                                    p.rect_filled(img_rect, 4.0, egui::Color32::from_gray(20));
                                    let has_tex = if let Some(t) = preview_tex(g, ui.ctx(), &root, &sel.file, &mut budget) {
                                        let [w, h] = t.size();
                                        let k = (img_rect.width() / w as f32).min(img_rect.height() / h as f32);
                                        let r = egui::Rect::from_center_size(img_rect.center(), egui::vec2(w as f32 * k, h as f32 * k));
                                        p.image(t.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                                        true
                                    } else {
                                        let waiting = busy || sel.stage.as_ref().is_some_and(|lv| room_model(&root, lv).is_some());
                                        p.text(img_rect.center(), egui::Align2::CENTER_CENTER, if waiting { "\u{2026}" } else { "no picture" }, egui::FontId::proportional(13.0), theme::TEXT_FAINT);
                                        false
                                    };
                                    p.rect_stroke(img_rect, 4.0, egui::Stroke::new(1.0, if img_resp.hovered() && has_tex { theme::ACCENT } else { theme::BORDER }), egui::StrokeKind::Inside);
                                    if img_resp.hovered() && has_tex {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if img_resp.on_hover_text("Click to enlarge / zoom").clicked() && has_tex {
                                        enlarge = Some((sel.title.clone(), format!("{mode_label} \u{b7} {}", sel.sub), previews_dir(&root).join(&sel.file)));
                                    }
                                    ui.add_space(6.0);
                                    ui.label(egui::RichText::new(&sel.title).strong().color(theme::TEXT));
                                    ui.label(theme::faint_label(&sel.sub));
                                    ui.add_space(8.0);
                                    if ui.add_enabled(has_tex, egui::Button::new("Enlarge / Zoom\u{2026}")).on_hover_text("Open a larger, zoomable view of this picture").clicked() {
                                        enlarge = Some((sel.title.clone(), format!("{mode_label} \u{b7} {}", sel.sub), previews_dir(&root).join(&sel.file)));
                                    }
                                } else {
                                    ui.label(theme::faint_label("No selection for this level."));
                                }
                                ui.add_space(10.0);
                                ui.separator();
                                ui.add_space(4.0);
                                ui.label(theme::faint_label(hint));
                                ui.add_space(4.0);
                                ui.label(theme::faint_label("Double-click any card on the right to enlarge it."));
                            });
                    },
                );

                ui.add_space(4.0);

                // ---- Right pane: all maps / backdrops in stable order
                ui.allocate_ui_with_layout(
                    egui::vec2(right_w, total_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        egui::ScrollArea::vertical().id_salt(("gallery_scroll", g.tab)).auto_shrink([false, false]).show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
                                for item in &items {
                                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(cw, ch + 34.0), egui::Sense::click());
                                    if !ui.is_rect_visible(rect) {
                                        continue;
                                    }
                                    if let Some(lv) = &item.stage {
                                        want_stage(g, &root, lv);
                                    }
                                    let p = ui.painter_at(rect);
                                    let bg = if item.selected {
                                        egui::Color32::from_rgb(0x2b, 0x26, 0x1a)
                                    } else if resp.hovered() {
                                        theme::BG_HOVER
                                    } else {
                                        theme::BG_RAISED
                                    };
                                    p.rect_filled(rect, 5.0, bg);
                                    let img = egui::Rect::from_min_size(rect.min + egui::vec2(4.0, 4.0), egui::vec2(cw - 8.0, ch - 8.0));
                                    let has_tex = match preview_tex(g, ui.ctx(), &root, &item.file, &mut budget) {
                                        Some(t) => {
                                            let [w, h] = t.size();
                                            let k = (img.width() / w as f32).min(img.height() / h as f32);
                                            let r = egui::Rect::from_center_size(img.center(), egui::vec2(w as f32 * k, h as f32 * k));
                                            p.image(t.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                                            true
                                        }
                                        None => {
                                            p.rect_filled(img, 3.0, egui::Color32::from_gray(24));
                                            let waiting = busy || item.stage.as_ref().is_some_and(|lv| room_model(&root, lv).is_some());
                                            let (text, size) = if waiting { ("\u{2026}", 16.0) } else { ("no picture", 11.0) };
                                            p.text(img.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(size), theme::TEXT_FAINT);
                                            false
                                        }
                                    };
                                    let clip = p.with_clip_rect(rect.shrink(4.0));
                                    clip.text(egui::pos2(rect.left() + 6.0, rect.bottom() - 25.0), egui::Align2::LEFT_CENTER, &item.title, egui::FontId::proportional(12.5), theme::TEXT);
                                    clip.text(egui::pos2(rect.left() + 6.0, rect.bottom() - 10.0), egui::Align2::LEFT_CENTER, &item.sub, egui::FontId::proportional(10.5), theme::TEXT_FAINT);
                                    if item.selected {
                                        p.rect_stroke(rect, 5.0, egui::Stroke::new(2.0, theme::ACCENT), egui::StrokeKind::Inside);
                                        let badge = egui::Rect::from_min_size(egui::pos2(rect.right() - 62.0, rect.top() + 6.0), egui::vec2(56.0, 16.0));
                                        p.rect_filled(badge, 3.0, theme::ACCENT);
                                        p.text(badge.center(), egui::Align2::CENTER_CENTER, "Selected", egui::FontId::proportional(10.0), egui::Color32::from_gray(18));
                                    }
                                    let why = g.failed.get(item.file.as_str()).filter(|_| g.tex.get(item.file.as_str()).is_some_and(|t| t.is_none()));
                                    let resp = resp.on_hover_text(match why {
                                        Some(w) => format!("{}\n{}\n\nNo picture: {w}", item.title, item.sub),
                                        None => format!("{}\n{}\nClick to select \u{b7} double-click to enlarge", item.title, item.sub),
                                    });
                                    if resp.double_clicked() && has_tex {
                                        enlarge = Some((item.title.clone(), format!("{mode_label} \u{b7} {}", item.sub), previews_dir(&root).join(&item.file)));
                                    } else if resp.clicked() {
                                        match g.tab {
                                            0 if has_floor => pick3 = item.key.parse().ok(),
                                            1 if has_floor => pick2 = item.key.parse().ok(),
                                            2 if !lm_2d => pick_map = Some(item.key.clone()),
                                            3 if lm_2d => pick_map = Some(item.key.clone()),
                                            _ => {}
                                        }
                                    }
                                    resp.context_menu(|ui| {
                                        if ui.add_enabled(has_tex, egui::Button::new("Enlarge / Zoom")).clicked() {
                                            enlarge = Some((item.title.clone(), format!("{mode_label} \u{b7} {}", item.sub), previews_dir(&root).join(&item.file)));
                                            ui.close();
                                        }
                                    });
                                }
                            });
                        });
                    },
                );
            });
        });
    let le = &mut app.panels.editor.level_events;
    if let Some(s) = pick3 {
        le.battle_pick = s;
        if let Some(b2) = le.stage_bg2d.get(&s) {
            le.bg2d_pick = *b2;
        }
    }
    if let Some(b) = pick2 {
        le.bg2d_pick = b;
    }
    if let Some(other) = pick_map {
        let tab = app.panels.editor.level_card.gallery.tab;
        app.panels.editor.level_card.gallery.picked_map = Some((level, tab, other.clone()));
        level_map::use_level_map(&mut app.panels.editor.level_map, &root, &other);
        app.panels.editor.level_card.open = Some(0);
    }
    if let Some((title, sub, path)) = enlarge {
        open_lightbox(&mut app.panels.editor.level_card.lightbox, title, sub, path);
    }
    app.panels.editor.level_card.gallery.open = open;
}

// ------------------------------------------------------------------------------------------------------- music browser
/// The Music window: every track the game can play in a level, by kind, with listening (decoded on demand from the
/// game files, mod/ first) and one-click "use for day / night".
pub(super) fn music_window(app: &mut ViewerApp, ctx: &egui::Context) {
    use crate::ui::icons::{icon_button, Icon};
    // DQXI_EDITOR_MUSIC=1 opens it at start (scripted screenshots)
    static START: std::sync::Once = std::sync::Once::new();
    START.call_once(|| {
        if std::env::var("DQXI_EDITOR_MUSIC").is_ok_and(|v| v == "1") {
            app.panels.editor.level_events.music_window = true;
        }
    });
    if !app.panels.editor.level_events.music_window {
        return;
    }
    let root = app.dirs.root.clone();
    let mut open = true;
    let mut play: Option<Option<String>> = None;
    let mut seek: Option<u64> = None;
    let has_list = app.panels.editor.level_events.music.as_ref().is_some_and(|m| m["entries"].as_array().is_some_and(|a| !a.is_empty()));
    crate::ui::window::AppWindow::floating("level_music_browser", "Music")
        .size(640.0, 660.0)
        .min_size(420.0, 320.0)
        .show(ctx, &mut open, |ui| {
            let le = &mut app.panels.editor.level_events;
            let bgm = le.bgm.clone();
            let name_of = |id: i64| level_events::bgm_name(&bgm, id);
            // ---- this level
            egui::Frame::new().fill(theme::BG_RAISED).corner_radius(5.0).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if !has_list {
                    ui.label(theme::faint_label("This level has no music list of its own (it keeps what was playing): browsing only."));
                    return;
                }
                egui::Grid::new("music_now").num_columns(3).spacing([8.0, 4.0]).show(ui, |ui| {
                    for (label, id) in [("Day", le.mus_day), ("Night", if le.mus_night < 0 { le.mus_day } else { le.mus_night })] {
                        ui.label(theme::dim_label(label));
                        let text = if label == "Night" && le.mus_night < 0 { format!("{} (same as day)", name_of(id)) } else { name_of(id) };
                        ui.label(egui::RichText::new(text).color(theme::TEXT));
                        level_events::play_button(ui, &bgm, id, &le.playing, &le.music_loading, &mut play);
                        ui.end_row();
                    }
                });
            });
            ui.add_space(6.0);
            volume_row(ui);
            // ---- now playing
            if let Some(cur) = le.playing.clone() {
                let title = bgm.iter().find(|b| b.wav.as_deref() == Some(cur.as_str())).map(|b| b.name.clone()).unwrap_or(cur.clone());
                ui.horizontal(|ui| {
                    if icon_button(ui, Icon::Stop, true, true, "Stop").clicked() {
                        play = Some(None);
                    }
                    if le.music_loading.is_some() {
                        ui.spinner();
                        ui.label(theme::faint_label(format!("Decoding {title}\u{2026}")));
                    } else {
                        let (pos, len) = crate::ui::panels::audio::preview_progress();
                        ui.label(egui::RichText::new(&title).color(theme::TEXT));
                        let w = (ui.available_width() - 90.0).max(60.0);
                        let (r, resp) = ui.allocate_exact_size(egui::vec2(w, 8.0), egui::Sense::click());
                        ui.painter().rect_filled(r, 3.0, theme::BG_HOVER);
                        if len > 0 {
                            let f = (pos as f32 / len as f32).clamp(0.0, 1.0);
                            ui.painter().rect_filled(egui::Rect::from_min_size(r.min, egui::vec2(r.width() * f, r.height())), 3.0, theme::ACCENT);
                        }
                        if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.clicked()) {
                            seek = Some((((p.x - r.left()) / r.width()).clamp(0.0, 1.0) * len as f32) as u64);
                        }
                        ui.label(theme::faint_label(format!("{}:{:02} / {}:{:02}", pos / 60000, pos / 1000 % 60, len / 60000, len / 1000 % 60)));
                    }
                });
                ui.add_space(4.0);
            }
            // ---- filters
            let kinds: [(&str, &str); 10] = [
                ("", "All"),
                ("town", "Town"),
                ("field", "Field"),
                ("world", "World"),
                ("dungeon", "Dungeon"),
                ("battle", "Battle"),
                ("event", "Cutscene"),
                ("story", "Story"),
                ("casino", "Casino"),
                ("ambient", "Ambient"),
            ];
            ui.horizontal_wrapped(|ui| {
                for (k, label) in kinds {
                    let n = bgm.iter().filter(|b| k.is_empty() || b.kind == k || (k == "ambient" && b.kind.is_empty())).count();
                    if ui.selectable_label(le.music_kind == k, format!("{label} {n}")).clicked() {
                        le.music_kind = k.to_string();
                    }
                }
            });
            ui.add(egui::TextEdit::singleline(&mut le.music_filter).hint_text("search a place or a track\u{2026}").desired_width(f32::INFINITY));
            ui.label(theme::faint_label("Changes are drafts until Save to mod. Tracks are decoded from the game files the first time you listen (a few seconds)."));
            ui.separator();
            let needle = le.music_filter.to_lowercase();
            let kind = le.music_kind.clone();
            let day = le.mus_day;
            let night = le.mus_night;
            let mut rows: Vec<&level_events::Bgm> = bgm
                .iter()
                .filter(|b| kind.is_empty() || b.kind == kind || (kind == "ambient" && b.kind.is_empty()))
                .filter(|b| needle.is_empty() || b.name.to_lowercase().contains(&needle) || b.file.to_lowercase().contains(&needle) || b.places.iter().any(|p| p.to_lowercase().contains(&needle)))
                .collect();
            // what this level uses first
            rows.sort_by_key(|b| (!(b.id == day || b.id == night), b.kind.is_empty(), b.kind.clone(), b.name.clone()));
            let mut set_day: Option<i64> = None;
            let mut set_night: Option<i64> = None;
            crate::ui::show_rows_scrolled(ui, "level_music_list", 46.0, 4.0, rows.len(), None, |ui, range| {
                for b in &rows[range] {
                    let used = b.id == day || b.id == night;
                    egui::Frame::new()
                        .fill(if used { egui::Color32::from_rgb(0x2b, 0x26, 0x1a) } else { theme::BG_RAISED })
                        .corner_radius(4.0)
                        .inner_margin(egui::Margin::symmetric(6, 4))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let on = b.wav.is_some() && le.playing == b.wav;
                                if le.music_loading.is_some() && on {
                                    ui.add_sized([22.0, 22.0], egui::Spinner::new());
                                } else {
                                    let tip = if b.wav.is_none() { "No preview for ambient sounds" } else if on { "Stop" } else { "Listen" };
                                    if icon_button(ui, if on { Icon::Stop } else { Icon::Play }, on, b.wav.is_some(), tip).clicked() {
                                        play = Some(if on { None } else { b.wav.clone() });
                                    }
                                }
                                ui.vertical(|ui| {
                                    ui.add(egui::Label::new(egui::RichText::new(&b.name).color(theme::TEXT)).truncate());
                                    let mut sub = Vec::new();
                                    if let Some(s) = b.secs {
                                        sub.push(format!("{}:{:02}", s as u64 / 60, s as u64 % 60));
                                    }
                                    if b.places.len() > 2 {
                                        sub.push(format!("also {} more place(s)", b.places.len() - 2));
                                    }
                                    sub.push(b.file.clone());
                                    ui.add(egui::Label::new(theme::faint_label(sub.join("  \u{b7}  "))).truncate());
                                })
                                .response
                                .on_hover_text(if b.places.is_empty() { b.file.clone() } else { format!("Plays in: {}", b.places.join(", ")) });
                                if has_list {
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let is_night = night >= 0 && b.id == night;
                                        if ui.selectable_label(is_night, "Night").on_hover_text(if is_night { "Click again: night plays the day track" } else { "Play this at night" }).clicked() {
                                            set_night = Some(if is_night { -1 } else { b.id });
                                        }
                                        if ui.selectable_label(b.id == day, "Day").on_hover_text("Play this in this level (day, and night unless set)").clicked() {
                                            set_day = Some(b.id);
                                        }
                                    });
                                }
                            });
                        });
                }
            });
            if let Some(d) = set_day {
                le.mus_day = d;
            }
            if let Some(n) = set_night {
                le.mus_night = n;
            }
        });
    let le = &mut app.panels.editor.level_events;
    if let Some(ms) = seek {
        crate::ui::panels::audio::preview_seek(ms);
    }
    if let Some(p) = play {
        level_events::play(le, &root, p);
    }
    if !open {
        le.music_window = false;
    }
}
