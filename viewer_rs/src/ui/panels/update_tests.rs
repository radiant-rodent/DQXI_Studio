//! Work done with 0.2.5 is still there after the update. In 0.2.5, Ctrl+S on a level wrote only its draft, and a level that
//! was opened again showed its objects without the saved moves, so the next save took them out of the draft.

use super::mod_save_tests::Run;
use super::save_tests::A;
use super::*;

/// The draft as 0.2.5 wrote it.
fn old_draft(r: &Run, edits: serde_json::Value) {
    let dir = r.root().join("editor_projects");
    std::fs::create_dir_all(&dir).unwrap();
    let s = super::save_tests::scene(&r.root(), A);
    let doc = serde_json::json!({"format": "DQXI_LEVEL_EDIT", "map": A, "source": s.source, "objects": s.objects, "edits": edits, "ops": [], "collision": [],
        "collision_boxes": [], "collision_meshes": [], "lights": [], "materials": [], "level2d": null});
    std::fs::write(dir.join(format!("{A}.json")), doc.to_string()).unwrap();
}

/// Where the first object's x and its shadow are in the level file.
fn at_x(r: &Run) -> [String; 2] {
    let f = &super::save_tests::scene(&r.root(), A).objects[0].field_offsets;
    [f.position[0].clone(), f.position_shadow[0].clone()]
}

/// The level in the mod, with x moved.
fn old_mod(r: &Run, x: f32) {
    let pack = format!("level3d/{A}.pack");
    let game = std::fs::read(r.root().join("game_data/romfs").join(&pack)).unwrap();
    let p = dqxi_formats::pack::Pack::parse(&game).unwrap();
    let mut data = p.data(p.entries.iter().find(|e| e.name == "level3d.bxon").unwrap()).to_vec();
    for at in at_x(r) {
        let at = usize::from_str_radix(at.trim_start_matches("0x"), 16).unwrap();
        data[at..at + 4].copy_from_slice(&x.to_le_bytes());
    }
    dqxi_formats::modfs::stage_member(&r.root(), &pack, "level3d.bxon", &data, &r.root().join("mod"), None).unwrap();
}

fn moved(r: &Run, x: f32) -> serde_json::Value {
    at_x(r).iter().map(|at| serde_json::json!({"offset": at, "value": x})).collect()
}

#[test]
fn an_old_draft_that_never_reached_the_mod_is_named_and_saved() {
    let Some(mut r) = Run::new("old_draft") else { return };
    old_draft(&r, moved(&r, 42.0));
    r.work();
    let waiting = r.app.not_in_mod();
    assert_eq!(waiting.len(), 1, "Play asks about it: {waiting:?}");
    r.key(egui::Key::S, true);
    r.settle();
    r.work();
    assert_eq!(r.x_in_mod(A), Some(42.0));
    assert!(r.app.not_in_mod().is_empty(), "{:?}", r.app.not_in_mod());
}

#[test]
fn an_old_draft_that_is_in_the_mod_is_not_asked_about() {
    let Some(mut r) = Run::new("old_same") else { return };
    old_draft(&r, moved(&r, 42.0));
    old_mod(&r, 42.0);
    r.work();
    assert!(r.app.not_in_mod().is_empty(), "{:?}", r.app.not_in_mod());
    assert!(!r.app.changes.list.is_empty(), "the old mod has edit files now");
}

#[test]
fn a_move_that_only_the_old_mod_has_goes_back_into_the_draft() {
    for with_draft in [true, false] {
        let Some(mut r) = Run::new(&format!("old_mod_{with_draft}")) else { return };
        old_mod(&r, 42.0);
        if with_draft {
            let other = &super::save_tests::scene(&r.root(), A).objects[0].field_offsets.position[1];
            old_draft(&r, serde_json::json!([{"offset": other, "value": 7.0}]));
        }
        r.work();
        assert_eq!(r.x_on_screen(), 42.0, "the Level Editor shows what the mod has");
        let y = r.app.panels.editor.scene.as_ref().unwrap().objects[0].position[1];
        assert!(!with_draft || y == 7.0, "and what the draft had");
        // the files from before the update are kept
        let kept = std::fs::read_dir(r.root().join("build/mod_backup")).unwrap().flatten().any(|d| d.path().join(format!("mod/romfs/level3d/{A}.pack")).is_file());
        assert!(kept);
    }
}

#[test]
fn old_events_that_never_reached_the_mod_are_named() {
    let Some(mut r) = Run::new("old_events") else { return };
    let dir = r.root().join("editor_projects/events");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{A}.json")), r#"{"events": [{"name": "x", "steps": []}], "conditions": [], "exits": []}"#).unwrap();
    r.work();
    assert_eq!(r.app.not_in_mod().len(), 1, "{:?}", r.app.not_in_mod());
}

/// A copy of a level that only the editor has, like the ones of a level built with a tool.
#[test]
fn a_level_the_game_does_not_have_is_not_waiting() {
    let Some(mut r) = Run::new("old_copy") else { return };
    let maps = r.root().join("game_assets/maps");
    std::fs::create_dir_all(maps.join("my_copy")).unwrap();
    std::fs::copy(maps.join(A).join("scene.json"), maps.join("my_copy/scene.json")).unwrap();
    let dir = r.root().join("editor_projects");
    std::fs::create_dir_all(dir.join("events")).unwrap();
    std::fs::write(dir.join("my_copy.json"), r#"{"format": "DQXI_LEVEL_EDIT", "map": "my_copy", "edits": [], "ops": []}"#).unwrap();
    std::fs::write(dir.join("events/my_copy.json"), r#"{"events": [{"name": "x", "steps": []}], "conditions": [], "exits": []}"#).unwrap();
    r.work();
    assert!(r.app.not_in_mod().is_empty(), "the mod can never have these: {:?}", r.app.not_in_mod());

    // chests go into the mod while that level is open
    super::mod_save_tests::copy(&r.root(), &["game_data/romfs/fieldcmn.pack".into(), "game_data/packs/fieldcmn/fixed_drop_param.bxon".into()]).unwrap();
    std::fs::write(dir.join("loot_tables.json"), r#"{"format": "DQXI_LOOT_TABLES", "fixed_drop_param": {"5": {"item": 7, "count": 1, "gold": 0, "coins": 0}}}"#).unwrap();
    r.app.changes.look_for_drafts();
    r.open("my_copy");
    Arc::make_mut(r.app.panels.editor.scene.as_mut().unwrap()).id = "my_copy".into();
    r.app.panels.editor.level_events.for_level = "my_copy".into();
    r.app.panels.editor.level_events.doc = Some(serde_json::json!({"events": [{"name": "x", "steps": []}], "conditions": [], "exits": []}));
    r.work();
    assert_eq!(r.app.not_in_mod(), ["Chest contents"]);
    r.key(egui::Key::S, true);
    r.settle();
    r.work();
    assert!(r.root().join("mod/romfs/fieldcmn.pack").is_file(), "{:?}", r.app.panels.editor.level_card.last_errors);
    assert!(r.app.not_in_mod().is_empty() && r.app.panels.editor.level_card.last_errors.is_empty(), "{:?}", r.app.panels.editor.level_card.last_errors);
}

/// The mod has a level that was built with another tool. The Level Editor writes a level from the game's own file, so a
/// save would throw that away.
#[test]
fn a_level_built_elsewhere_is_only_replaced_when_told_to() {
    let Some(mut r) = Run::new("built_elsewhere") else { return };
    let pack = format!("level3d/{A}.pack");
    // what another level has
    let data = std::fs::read(r.root().join(format!("game_data/packs/level3d/{}/level3d.bxon", super::save_tests::B))).unwrap();
    dqxi_formats::modfs::stage_member(&r.root(), &pack, "level3d.bxon", &data, &r.root().join("mod"), None).unwrap();
    let file = r.root().join("mod/romfs").join(&pack);
    let built = std::fs::read(&file).unwrap();
    r.open(A);
    r.work();
    r.move_object(42.0);
    for all in [false, true] {
        r.key(egui::Key::S, all);
        r.settle();
        r.work();
        assert!(std::fs::read(&file).unwrap() == built, "Ctrl+S (all: {all}) replaced the level");
        assert!(!r.app.not_in_mod().is_empty(), "the edit is still named");
        assert!(r.app.panels.editor.level_card.last_errors.iter().any(|e| e.contains("built outside")), "{:?}", r.app.panels.editor.level_card.last_errors);
    }
    let root = r.root();
    r.app.panels.editor.replace_built_level(&root);
    r.settle();
    r.work();
    assert_eq!(r.x_in_mod(A), Some(42.0));
    assert!(r.app.not_in_mod().is_empty(), "{:?}", r.app.not_in_mod());
    let kept = std::fs::read_dir(root.join("build/mod_backup")).unwrap().flatten().any(|d| std::fs::read(d.path().join("mod/romfs").join(&pack)).ok().as_ref() == Some(&built));
    assert!(kept, "the level as it was is kept");
}

/// Tables page: another table is opened while one has unsaved edits.
#[test]
fn another_table_does_not_drop_unsaved_edits() {
    let Some(mut r) = Run::new("two_tables") else { return };
    super::mod_save_tests::copy(&r.root(), &["game_data/romfs/gamecmn.pack".into(), "game_data/packs/gamecmn/recipe.bxon".into()]).unwrap();
    let dirs = r.app.dirs.clone();
    let t = &mut r.app.panels.tables;
    let edit = |t: &mut super::super::tables::TablesPanel, v: i64| {
        let doc = t.doc.as_mut().unwrap();
        let f = doc.fields().iter().find(|f| !f.read_only && matches!(doc.value(3, f), crate::data::tables::Value::Int(n) if n != v)).unwrap().clone();
        doc.set(3, &f, &crate::data::tables::Value::Int(v)).unwrap();
        doc.bytes.clone()
    };
    t.open_doc(&dirs, 0, "syscmn/item.json");
    let item = edit(t, 7);
    t.open_doc(&dirs, 1, "gamecmn/recipe.json");
    assert!(t.has_unsaved(), "the first table still has its edit");
    let recipe = edit(t, 3);
    t.open_doc(&dirs, 0, "syscmn/item.json");
    assert!(t.doc.as_ref().unwrap().bytes == item && t.doc.as_ref().unwrap().can_undo());
    assert_eq!(t.rescue().len(), 2, "both are in the recovery file");
    r.key(egui::Key::S, true);
    r.settle();
    assert!(!r.app.panels.tables.has_unsaved(), "{:?}", r.app.panels.tables.save_error());
    for (pack, member, want) in [("syscmn.pack", "item.bxon", item), ("gamecmn.pack", "recipe.bxon", recipe)] {
        let raw = std::fs::read(r.root().join("mod/romfs").join(pack)).unwrap();
        let p = dqxi_formats::pack::Pack::parse(&raw).unwrap();
        assert!(p.data(p.entries.iter().find(|e| e.name == member).unwrap()) == want, "{member}");
    }
}
