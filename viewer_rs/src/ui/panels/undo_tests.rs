//! Undo and redo through the app's own shortcuts and Edit menu, without a window.

use super::mod_save_tests::{Run, copy};
use super::save_tests::{A, B};
use super::*;
use crate::app::Section;
use crate::data::tables::{TableDoc, Value as Cell};
use egui::Key;
use serde_json::{Value, json};

fn data_project(name: &str) -> Option<Run> {
    let r = Run::new(&format!("undo_{name}"))?;
    let files = ["recipe", "recipebook", "quest_param", "quest_ui_param", "achievement"].map(|t| format!("game_data/packs/gamecmn/{t}.bxon"));
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?;
    let files: Vec<String> = files.into_iter().filter(|f| real.join(f).is_file()).collect();
    copy(&r.root(), &files)?;
    Some(r)
}

fn set(d: &mut Option<TableDoc>, row: usize, field: usize, v: i64) {
    let d = d.as_mut().unwrap();
    let f = d.fields()[field].clone();
    d.set(row, &f, &Cell::Int(v)).unwrap();
}

impl Run {
    fn undo(&mut self) {
        self.key(Key::Z, false);
    }
    fn redo(&mut self) {
        self.key(Key::Y, false);
    }
    /// What the Edit menu offers: (Undo, Redo).
    fn menu(&self) -> (bool, bool) {
        (self.app.can_undo_active(), self.app.can_redo_active())
    }
}

#[test]
fn recipes_undo_step_by_step() {
    let Some(mut r) = data_project("recipes") else { return };
    r.app.section = Section::Recipes;
    r.page = Some(crate::ui::panels::recipes::show);
    r.frame(vec![]);
    let start = (r.app.panels.recipes.recipes.clone(), r.app.panels.recipes.books.clone());
    assert!(start.0.len() > 5 && !start.1.is_empty());
    assert_eq!(r.menu(), (false, false));
    let p = |r: &Run| (r.app.panels.recipes.recipes[0].difficulty, r.app.panels.recipes.books[0].book_item_id);
    let was = p(&r);
    r.app.panels.recipes.recipes[0].difficulty = 9;
    r.frame(vec![]);
    r.app.panels.recipes.books[0].book_item_id = 7;
    r.frame(vec![]);
    assert_eq!(r.menu(), (true, false));
    r.undo();
    assert_eq!(p(&r), (9, was.1), "only the last edit");
    r.undo();
    assert_eq!((r.app.panels.recipes.recipes.clone(), r.app.panels.recipes.books.clone()), start);
    assert_eq!(r.menu(), (false, true));
    assert!(!r.app.panels.recipes.has_unsaved());
    r.redo();
    r.redo();
    assert_eq!(p(&r), (9, 7));
    r.undo();
    r.app.panels.recipes.recipes[1].difficulty = 8;
    r.frame(vec![]);
    assert_eq!(r.menu(), (true, false), "a new edit ends the redo");
    // removed rows must not leave the selection behind
    let last = r.app.panels.recipes.recipes[0].clone();
    r.app.panels.recipes.recipes.push(last);
    r.frame(vec![]);
    r.undo();
    r.frame(vec![]);
    assert_eq!(r.app.panels.recipes.recipes.len(), start.0.len());
}

#[test]
fn typing_in_one_field_is_one_step() {
    let Some(mut r) = data_project("typing") else { return };
    r.app.section = Section::Recipes;
    r.page = Some(crate::ui::panels::recipes::show);
    r.frame(vec![]);
    let was = r.app.panels.recipes.recipes[0].sort_order;
    r.typing = true;
    r.frame(vec![]);
    let field = egui::Id::unique("field");
    r.ctx.memory_mut(|m| m.request_focus(field));
    r.frame(vec![]);
    for v in [1, 12, 123] {
        r.app.panels.recipes.recipes[0].sort_order = v;
        r.frame(vec![]);
    }
    r.ctx.memory_mut(|m| m.surrender_focus(field));
    r.typing = false;
    r.frame(vec![]);
    r.undo();
    assert_eq!(r.app.panels.recipes.recipes[0].sort_order, was);
    assert_eq!(r.menu(), (false, true));
}

#[test]
fn quests_undo_in_the_order_of_the_edits() {
    let Some(mut r) = data_project("quests") else { return };
    r.app.section = Section::Quests;
    let dirs = r.app.dirs.clone();
    r.app.panels.quests.ensure_loaded(&dirs);
    let bytes = |r: &Run| (r.app.panels.quests.param_doc.as_ref().unwrap().bytes.clone(), r.app.panels.quests.ui_doc.as_ref().unwrap().bytes.clone());
    r.page = Some(crate::ui::panels::quests::show);
    r.frame(vec![]);
    let mut states = vec![bytes(&r)];
    assert_eq!(r.menu(), (false, false));
    for (param, v) in [(true, 11), (false, 12), (true, 13)] {
        let q = &mut r.app.panels.quests;
        let doc = if param { &mut q.param_doc } else { &mut q.ui_doc };
        let n = doc.as_ref().unwrap().fields().iter().position(|f| f.ty != crate::data::tables::FieldType::Text && !f.read_only && f.name != "id").unwrap();
        set(doc, 2, n, v);
        r.frame(vec![]);
        states.push(bytes(&r));
    }
    assert_eq!(r.menu(), (true, false), "the Edit menu greys out Undo");
    for i in (0..3).rev() {
        r.undo();
        assert!(bytes(&r) == states[i], "undo {i}");
    }
    assert_eq!(r.menu(), (false, true));
    for (i, s) in states.iter().enumerate().skip(1) {
        r.redo();
        assert!(bytes(&r) == *s, "redo {i}");
    }
}

#[test]
fn titles_undo_names_and_conditions() {
    let Some(mut r) = data_project("titles") else { return };
    r.app.section = Section::Titles;
    r.page = Some(crate::ui::panels::titles::show);
    r.frame(vec![]);
    let bytes = |r: &Run| r.app.panels.titles.doc.as_ref().unwrap().bytes.clone();
    let mut states = vec![bytes(&r)];
    {
        let d = r.app.panels.titles.doc.as_mut().unwrap();
        let f = d.fields().iter().find(|f| f.ty == crate::data::tables::FieldType::Text).unwrap().clone();
        d.set(3, &f, &Cell::Text("A much longer title than before".into())).unwrap();
    }
    states.push(bytes(&r));
    r.app.panels.titles.set_conditions(3, &[(1, 5), (2, 6)]);
    states.push(bytes(&r));
    r.app.panels.titles.set_conditions(3, &[]);
    states.push(bytes(&r));
    r.frame(vec![]);
    assert_eq!(r.menu(), (true, false), "the Edit menu greys out Undo");
    for i in (0..3).rev() {
        r.undo();
        assert!(bytes(&r) == states[i], "undo {i}");
    }
    assert!(!r.app.panels.titles.has_unsaved());
    for (i, s) in states.iter().enumerate().skip(1) {
        r.redo();
        assert!(bytes(&r) == *s, "redo {i}");
    }
    // dragging a condition's value is one step
    let t = &mut r.app.panels.titles;
    t.set_conditions(3, &[(1, 5)]);
    let (off, before) = (t.read_conditions(3)[0].0, t.doc.as_ref().unwrap().bytes.clone());
    for v in 6..20 {
        t.write_condition(off, 1, v, Some(egui::Id::unique("value")));
    }
    r.undo();
    assert!(bytes(&r) == before);
    r.redo();
    // Revert, with a longer text in the table
    r.app.panels.titles.doc.as_mut().unwrap().revert();
    assert!(bytes(&r) == states[0]);
}

#[test]
fn ctrl_z_works_for_dialogue_lines() {
    let Some(mut r) = Run::new("undo_lines") else { return };
    r.open_lines();
    let was = r.app.panels.dialogues.line_text(0);
    r.app.panels.dialogues.set_line_text(0, "New text".into());
    r.app.section = Section::Dialogues;
    r.undo();
    assert_eq!(r.app.panels.dialogues.line_text(0), was);
    r.redo();
    assert_eq!(r.app.panels.dialogues.line_text(0).as_deref(), Some("New text"));
}

/// What the level page does with the events each frame.
fn events_page(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let Some(scene) = app.panels.editor.scene.clone() else { return };
    level_events::poll(app, &ctx);
    level_events::ensure(app, &scene);
    level_events::window(app, &ctx, &scene);
}

fn events(r: &Run) -> Value {
    r.app.panels.editor.level_events.doc.as_ref().unwrap()["events"].clone()
}

fn add_event(r: &mut Run, name: &str, steps: Value) {
    let le = &mut r.app.panels.editor.level_events;
    le.doc.as_mut().unwrap()["events"].as_array_mut().unwrap().push(json!({"name": name, "trigger": {"kind": "enter"}, "only_if": [], "steps": steps}));
    le.sel = Some(0);
}

/// Frames until the event tools have read their lists.
fn load_events(r: &mut Run) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(25);
    r.frame(vec![]);
    while level_events::busy(&r.app.panels.editor.level_events) {
        assert!(std::time::Instant::now() < until, "the event lists do not load");
        std::thread::sleep(std::time::Duration::from_millis(5));
        r.frame(vec![]);
    }
}

#[test]
fn events_and_objects_undo_in_the_order_of_the_edits() {
    let Some(mut r) = Run::new("undo_events") else { return };
    r.open(A);
    r.page = Some(events_page);
    load_events(&mut r);
    assert_eq!(r.menu(), (false, false));
    let x = |r: &Run| r.app.panels.editor.scene.as_ref().unwrap().objects[0].position[0];
    let was = x(&r);
    r.move_object(12.5);
    r.frame(vec![]);
    add_event(&mut r, "One", json!([]));
    r.frame(vec![]);
    let one = events(&r);
    r.app.panels.editor.level_events.doc.as_mut().unwrap()["events"][0]["name"] = json!("Renamed");
    r.frame(vec![]);
    assert_eq!(r.menu(), (true, false));
    r.undo();
    assert_eq!((events(&r), x(&r)), (one, 12.5));
    r.undo();
    assert_eq!((events(&r), x(&r)), (json!([]), 12.5));
    r.frame(vec![]);
    let file = r.root().join(format!("editor_projects/events/{A}.json"));
    let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    assert_eq!(on_disk["events"], json!([]), "the event file follows");
    r.redo();
    r.redo();
    assert_eq!(events(&r)[0]["name"], "Renamed");
    r.move_object(14.5);
    r.frame(vec![]);
    r.undo();
    assert_eq!((events(&r)[0]["name"].clone(), x(&r)), (json!("Renamed"), 12.5), "the object was moved last");
    // the steps are kept while another level is open
    r.open(B);
    r.frame(vec![]);
    assert_eq!(r.menu(), (false, false));
    r.open(A);
    r.frame(vec![]);
    for _ in 0..3 {
        r.undo();
    }
    assert_eq!((events(&r), x(&r)), (json!([]), was));
}

/// Drawing an event must not count as an edit: it would end the redo.
#[test]
fn drawing_events_is_no_edit() {
    let Some(mut r) = Run::new("undo_draw") else { return };
    r.open(A);
    r.app.panels.editor.level_events.window = true;
    r.page = Some(events_page);
    load_events(&mut r);
    let steps = r.app.panels.editor.level_events.catalog.as_ref().expect("the step list")["steps"].clone();
    let kinds: Vec<String> = steps.as_object().unwrap().keys().cloned().collect();
    assert!(kinds.len() > 5);
    // the bare steps, as in a file written by hand
    add_event(&mut r, "All", kinds.iter().map(|k| json!({"do": k})).collect());
    load_events(&mut r);
    let doc = r.app.panels.editor.level_events.doc.as_mut().unwrap();
    doc["conditions"] = json!([{"actor": 1}]);
    doc["exits"] = json!([{"map": 1, "locator": 2}]);
    r.frame(vec![]);
    let done = events(&r);
    assert!(done.to_string().contains("frames"), "the steps are not drawn open");
    for tab in [1, 2, 0] {
        r.app.panels.editor.level_events.tab = tab;
        r.frame(vec![]);
    }
    r.undo();
    r.undo();
    r.redo();
    for _ in 0..3 {
        r.frame(vec![]);
    }
    assert_eq!(r.menu(), (true, true), "the undone rules can still come back");
    r.undo();
    assert_eq!((events(&r), r.menu()), (json!([]), (false, true)));
    assert!(!done.as_array().unwrap().is_empty());
}

/// A dialog is as tall as what is in it. A row of buttons that takes all the height left once filled the screen.
#[test]
fn dialogs_are_as_tall_as_their_content() {
    let Some(mut r) = data_project("dialogs") else { return };
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let tables: Vec<String> = std::fs::read_dir(real.join("game_data/packs/gamecmn")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("enemy") && n.ends_with(".bxon")).map(|n| format!("game_data/packs/gamecmn/{n}")).collect();
    copy(&r.root(), &tables).unwrap();
    // the page itself waits for the index of all tables
    let monsters = |a: &mut crate::app::ViewerApp, ui: &mut egui::Ui| {
        let dirs = a.dirs.clone();
        a.panels.monsters.ensure_loaded(&dirs);
        crate::ui::panels::monsters::dialogs(a, ui);
    };
    type Open = fn(&mut crate::app::ViewerApp);
    type Page = fn(&mut crate::app::ViewerApp, &mut egui::Ui);
    let dialogs: [(&str, Section, Page, Open); 6] = [
        ("monsters_new", Section::Monsters, monsters, |a| a.panels.monsters.shot_dialog(false)),
        ("monsters_delete", Section::Monsters, monsters, |a| a.panels.monsters.shot_dialog(true)),
        ("recipes_new", Section::Recipes, crate::ui::panels::recipes::show, |a| a.panels.recipes.shot_new(false)),
        ("quests_new", Section::Quests, crate::ui::panels::quests::show, |a| a.panels.quests.shot_new()),
        ("titles_new", Section::Titles, crate::ui::panels::titles::show, |a| a.panels.titles.shot_new()),
        ("recipes_new_book", Section::Recipes, crate::ui::panels::recipes::show, |a| a.panels.recipes.shot_new(true)),
    ];
    for (id, section, page, open) in dialogs {
        r.app.section = section;
        r.page = Some(page);
        r.frame(vec![]);
        open(&mut r.app);
        (0..4).for_each(|_| r.frame(vec![]));
        let rect = r.ctx.memory(|m| m.area_rect(egui::Id::unique(("app_window", id)))).unwrap_or_else(|| panic!("{id} is not open"));
        assert!(rect.height() > 90.0 && rect.height() < 560.0, "{id}: {} high", rect.height());
        // closed again for the next one
        r.frame(vec![egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
    }
    assert!(!r.app.panels.recipes.has_unsaved(), "a window that was closed adds nothing");
}
