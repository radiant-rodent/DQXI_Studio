//! Edits that were never saved come back after a crash. A crash is an app that is dropped without closing its window.

use super::mod_save_tests::Run;
use super::save_tests::{A, B};
use crate::app::Section;
use super::*;
use crate::data::tables::{TableDoc, Value as Cell};
use std::collections::BTreeMap;

fn project(name: &str) -> Option<Run> {
    let r = Run::new(&format!("rec_{name}"))?;
    let gamecmn = ["recipe", "recipebook", "quest_param", "quest_ui_param", "achievement", "another_name_camu", "enemy_base", "enemy_category"].map(|t| format!("game_data/packs/gamecmn/{t}.bxon"));
    let battlecmn = ["enemy_battle", "enemy_battle_action", "enemy_action_array"].map(|t| format!("game_data/packs/battlecmn/{t}.bxon"));
    let packs = ["gamecmn", "battlecmn"].map(|p| format!("game_data/romfs/{p}.pack"));
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?;
    let files: Vec<String> = gamecmn.into_iter().chain(battlecmn).chain(packs).filter(|f| real.join(f).is_file()).collect();
    super::mod_save_tests::copy(&r.root(), &files)?;
    Some(r)
}

fn set(d: &mut Option<TableDoc>, row: usize, v: i64) -> BTreeMap<usize, u8> {
    let d = d.as_mut().expect("the table is not open");
    let f = d.fields().iter().find(|f| f.ty != crate::data::tables::FieldType::Text && !f.read_only && f.name != "id" && f.ty.width() == 2).unwrap().clone();
    d.set(row, &f, &Cell::Int(v)).unwrap();
    d.bytes.iter().copied().enumerate().collect()
}

impl Run {
    /// The app is gone without a word and started again.
    pub(super) fn crash(&mut self) {
        self.app.recovery.wait();
        self.app.recovery = Default::default(); // the lock goes with the process
        self.app = ViewerApp::headless(self.root());
        self.frame(vec![]);
    }

    pub(super) fn autosave(&mut self) {
        self.app.autosave();
        self.app.recovery.wait();
    }

    pub(super) fn restore(&mut self) {
        self.app.recovery.choose(true);
        self.settle();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while self.app.recovery.restoring() {
            assert!(std::time::Instant::now() < until, "the restore hangs");
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.frame(vec![]);
        }
    }
}

#[test]
fn level_edits_come_back_after_a_crash() {
    let Some(mut r) = project("levels") else { return };
    // an older draft of the same level
    std::fs::create_dir_all(r.root().join("editor_projects")).unwrap();
    std::fs::write(r.root().join(format!("editor_projects/{B}.json")), "{\"edits\": []}").unwrap();
    r.open(A);
    r.move_object(12.5);
    r.app.panels.editor.collision_dropped[1] = true;
    r.open(B);
    r.move_object(7.5);
    r.autosave();
    let draft = std::fs::read_to_string(r.root().join(format!("editor_projects/{B}.json"))).unwrap();
    assert_eq!(draft, "{\"edits\": []}", "autosave must not touch the drafts");
    r.crash();
    assert!(r.app.recovery.asking());
    r.restore();
    let x = |v: &serde_json::Value, id: &str| {
        let mut objects = super::save_tests::scene(&r.root(), id).objects;
        restore_objects(v, &mut objects);
        objects[0].position[0]
    };
    let (a, b) = (super::save_tests::saved(&r.root(), A), super::save_tests::saved(&r.root(), B));
    assert_eq!((x(&a, A), x(&b, B)), (12.5, 7.5));
    assert_eq!(a["collision"].as_array().map(Vec::len), Some(1));
    // the draft that was there is kept, and both levels still count as not in the mod
    let kept = std::fs::read_to_string(r.root().join(format!("build/recovery/replaced/{B}.json"))).unwrap();
    assert_eq!(kept, draft);
    assert_eq!(r.app.not_in_mod().len(), 2, "{:?}", r.app.not_in_mod());
}

#[test]
fn table_edits_come_back_unsaved() {
    let Some(mut r) = project("tables") else { return };
    let dirs = r.app.dirs.clone();
    let p = &mut r.app.panels;
    p.quests.ensure_loaded(&dirs);
    p.monsters.ensure_loaded(&dirs);
    p.recipes.ensure_loaded(&dirs);
    p.titles.ensure_loaded(&dirs);
    let quest = set(&mut p.quests.param_doc, 2, 11);
    let monster = set(&mut p.monsters.base, 2, 12);
    p.monsters.category_bytes[0x60] ^= 1;
    let category = p.monsters.category_bytes.clone();
    p.recipes.recipes[1].difficulty = 9;
    p.titles.set_conditions(3, &[(1, 5), (2, 6)]);
    let mut item = TableDoc::open(&dirs, "syscmn/item.json");
    let item_bytes = set(&mut item, 3, 77);
    p.tables.doc = item;
    let mut before = r.app.unsaved();
    r.autosave();
    r.crash();
    r.restore();
    let p = &r.app.panels;
    let bytes = |d: &Option<TableDoc>| d.as_ref().unwrap().bytes.iter().copied().enumerate().collect::<BTreeMap<_, _>>();
    assert!(bytes(&p.quests.param_doc) == quest, "quests");
    assert!(bytes(&p.monsters.base) == monster, "monsters");
    assert!(p.monsters.category_bytes == category, "monster sizes");
    assert!(bytes(&p.tables.doc) == item_bytes, "tables");
    assert_eq!(p.recipes.recipes[1].difficulty, 9);
    assert_eq!(p.titles.read_conditions(3).iter().map(|c| (c.1, c.2)).collect::<Vec<_>>(), [(1, 5), (2, 6)]);
    let mut after = r.app.unsaved();
    before.sort();
    after.sort();
    assert_eq!(after, before, "still unsaved");
    assert!(!r.root().join("mod/romfs").exists(), "a restore writes nothing into the mod");
    // and each can be undone
    r.app.panels.quests.param_doc.as_mut().unwrap().undo();
    assert!(!r.app.panels.quests.has_unsaved());
}

/// Another edit reached the mod after the last autosave.
#[test]
fn a_restore_keeps_what_was_saved_since() {
    let Some(mut r) = project("newer") else { return };
    let dirs = r.app.dirs.clone();
    r.app.panels.quests.ensure_loaded(&dirs);
    set(&mut r.app.panels.quests.param_doc, 2, 11);
    r.autosave();
    let mut other = TableDoc::open(&dirs, "gamecmn/quest_param.json");
    set(&mut other, 4, 44);
    let save = other.unwrap().save();
    save.write_copy(&r.root()).unwrap();
    save.run(&r.root()).unwrap();
    r.crash();
    r.restore();
    let d = r.app.panels.quests.param_doc.as_ref().unwrap();
    let f = d.fields().iter().find(|f| f.ty != crate::data::tables::FieldType::Text && !f.read_only && f.name != "id" && f.ty.width() == 2).unwrap();
    assert_eq!((d.value(2, f).display(), d.value(4, f).display()), ("11".into(), "44".into()));
}

/// Opens another bank although the one in front has unsaved lines, as a click in the page's bank list does.
fn switch(r: &mut Run, key: &str) {
    r.app.panels.dialogues.pick_bank(key);
}

#[test]
fn dialogue_lines_of_every_bank_come_back() {
    let Some(mut r) = project("lines") else { return };
    let keys = r.open_banks(2);
    r.app.panels.dialogues.set_line_text(0, "Second".into());
    switch(&mut r, &keys[0]);
    r.app.panels.dialogues.set_line_text(1, "First".into());
    r.autosave();
    r.crash();
    r.restore();
    assert_eq!(r.app.panels.dialogues.unsaved_lines(), 2);
    assert_eq!(r.app.panels.dialogues.line_text(1).as_deref(), Some("First"), "the bank that was open");
    switch(&mut r, &keys[1]);
    assert_eq!(r.app.panels.dialogues.line_text(0).as_deref(), Some("Second"));
    // Save All writes both
    r.key(egui::Key::S, true);
    r.settle();
    assert!(r.app.unsaved().is_empty(), "{:?}", r.app.unsaved());
    let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
    for (key, text) in keys.iter().zip(["First", "Second"]) {
        let raw = std::fs::read(r.root().join(format!("mod/romfs/{}.pack", key.split('/').next().unwrap()))).unwrap();
        let pack = dqxi_formats::pack::Pack::parse(&raw).unwrap();
        let name = format!("{}.bxon", key.rsplit('/').next().unwrap());
        let data = pack.data(pack.entries.iter().find(|e| e.name == name).unwrap());
        assert!([utf16(text), text.into()].iter().any(|t| data.windows(t.len()).any(|w| w == t)), "{key}");
    }
}

/// Name, music and the like wait until the level has read what the mod has.
#[test]
fn level_details_come_back() {
    let Some(mut r) = project("details") else { return };
    r.open(A);
    let ed = &mut r.app.panels.editor;
    let settings = level_tools::Settings { name: "Old".into(), map_type: 3, ..Default::default() };
    ed.level_tools.settings_edit = Some(level_tools::Settings { name: "New".into(), ..settings.clone() });
    ed.level_tools.settings = Some(settings.clone());
    r.autosave();
    r.crash();
    r.restore();
    assert_eq!(r.app.unsaved().len(), 1, "{:?}", r.app.unsaved());
    r.open(A);
    let ed = &mut r.app.panels.editor;
    ed.level_tools.settings_for = A.into();
    ed.level_tools.settings = Some(settings.clone());
    ed.level_tools.settings_edit = Some(settings);
    r.app.section = Section::Editor;
    let ctx = r.ctx.clone();
    super::poll_jobs(&mut r.app, &ctx);
    assert_eq!(r.app.panels.editor.level_tools.settings_edit.as_ref().unwrap().name, "New");
    assert!(r.app.panels.editor.rescued.is_none());
}

#[test]
fn a_save_or_a_normal_exit_leaves_nothing_to_restore() {
    let Some(mut r) = project("clean") else { return };
    let files = |r: &Run| std::fs::read_dir(r.root().join("build/recovery")).map_or(0, |d| d.flatten().filter(|f| f.file_name().to_string_lossy().starts_with("edits")).count());
    r.open(A);
    r.frame(vec![]);
    r.move_object(12.5);
    r.autosave();
    assert_eq!(files(&r), 1);
    // saved: the file goes without waiting for the next round
    r.key(egui::Key::S, false);
    r.settle();
    r.app.recovery.wait();
    r.frame(vec![]);
    assert_eq!(files(&r), 0);
    r.move_object(13.5);
    r.autosave();
    assert_eq!(files(&r), 1);
    // the user closes the window and throws the edits away
    r.app.leave();
    assert_eq!(files(&r), 0);
    r.crash();
    assert!(!r.app.recovery.asking());
}

#[test]
fn throwing_the_edits_away_keeps_one_copy() {
    let Some(mut r) = project("discard") else { return };
    r.open(A);
    r.move_object(12.5);
    r.autosave();
    r.crash();
    assert!(r.app.recovery.asking());
    r.app.recovery.choose(false);
    r.settle();
    assert!(!r.app.recovery.asking() && r.app.unsaved().is_empty());
    assert!(r.root().join("build/recovery/previous.json.gz").is_file());
    r.crash();
    assert!(!r.app.recovery.asking());
}

/// A second window of the same project must not take the first one's edits for a crash.
#[test]
fn a_running_studio_is_no_crash() {
    let Some(mut r) = project("two") else { return };
    r.open(A);
    r.move_object(12.5);
    r.autosave();
    let mut second = ViewerApp::headless(r.root());
    crate::ui::recovery::tick(&mut second, &r.ctx);
    assert!(!second.recovery.asking());
    second.recovery.wait();
}

#[test]
fn a_damaged_file_is_set_aside() {
    let Some(mut r) = project("damaged") else { return };
    std::fs::create_dir_all(r.root().join("build/recovery")).unwrap();
    std::fs::write(r.root().join("build/recovery/edits-0.json.gz"), b"half a fi").unwrap();
    r.frame(vec![]);
    assert!(!r.app.recovery.asking());
    r.open(A);
    r.move_object(12.5);
    r.autosave();
    r.crash();
    assert!(r.app.recovery.asking());
}
