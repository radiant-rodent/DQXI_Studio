//! "Changes in the mod", "Add a mod" and "Share the mod" in the app's own frame, without a window.

use super::mod_save_tests::Run;
use super::save_tests::A;
use super::*;
use dqxi_formats::edits::{self, Side};

impl Run {
    /// Frames until the work on the mod is done and its list is read again.
    pub(super) fn work(&mut self) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(40);
        for _ in 0..3 {
            self.frame(vec![]);
        }
        while self.app.changes.busy() || self.app.saving() {
            assert!(std::time::Instant::now() < until, "it hangs");
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.frame(vec![]);
            self.frame(vec![]);
        }
    }

    fn save_level(&mut self, x: f32) {
        self.open(A);
        self.move_object(x);
        self.key(egui::Key::S, false);
        self.settle();
        self.work();
    }

    pub(super) fn x_on_screen(&mut self) -> f32 {
        // the way the app reads a level, with its draft
        let root = self.root();
        self.app.panels.editor.select(&root, &crate::utils::Pool::new(1), A);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while self.app.panels.editor.loading {
            assert!(std::time::Instant::now() < until, "the level does not load");
            self.app.panels.editor.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.app.panels.editor.ensure_layers(&root);
        self.app.section = crate::app::Section::Editor;
        self.app.panels.editor.scene.as_ref().unwrap().objects[0].position[0]
    }
}

#[test]
fn a_saved_level_is_listed_and_taken_back() {
    let Some(mut r) = Run::new("changes") else { return };
    r.open(A);
    let old = r.app.panels.editor.scene.as_ref().unwrap().objects[0].position[0];
    r.save_level(old + 5.0);
    let rec = r.app.changes.list.iter().find(|l| l.record.file == format!("level3d/{A}.pack")).unwrap_or_else(|| panic!("{:?} {}", r.app.changes.list, r.app.changes.error)).record.clone();
    let edit = rec.edits.iter().find(|e| e.title().ends_with("position x")).unwrap_or_else(|| panic!("{rec:?}")).clone();
    r.app.show_changes();
    r.work();

    // not while something is unsaved: reading the mod again would drop it
    r.move_object(old + 9.0);
    r.app.panels.editor.dirty = true;
    r.app.undo_in_mod(rec.clone(), Some(edit.clone()));
    assert!(!r.app.changes.writing() && r.app.changes.error.contains("Save"));
    r.key(egui::Key::S, false);
    r.settle();
    r.work();
    let rec = r.app.changes.list.iter().find(|l| l.record.file == rec.file).unwrap().record.clone();
    let edit = rec.edits.iter().find(|e| e.title().ends_with("position x")).unwrap().clone();

    r.app.undo_in_mod(rec, Some(edit));
    r.work();
    assert_eq!(r.app.changes.error, "");
    assert!((r.x_on_screen() - old).abs() < 1e-4, "the Level Editor has the old place again");
    assert!(!r.root().join(format!("mod/romfs/level3d/{A}.pack")).exists(), "{:?}", r.app.changes.list);
}

#[test]
fn a_shared_mod_is_added_to_another() {
    let (Some(mut theirs), Some(mut mine)) = (Run::new("share_theirs"), Run::new("share_mine")) else { return };
    theirs.save_level(100.0);
    let info = ["Their mod: 1", "1.0", "someone", "Moves a thing"].map(String::from);
    theirs.app.share_mod();
    theirs.work();
    let (n, zip) = crate::ui::changes::package(&theirs.root(), &info).unwrap();
    assert!(n > 0 && zip.ends_with("Their mod_ 1.zip"), "{zip:?}");

    mine.save_level(50.0);
    mine.app.add_mod();
    let root = mine.root();
    mine.app.changes.compare(&root, &zip);
    mine.work();
    let plan = mine.app.changes.plan.as_mut().unwrap_or_else(|| panic!("{}", mine.app.changes.error));
    assert_eq!(plan.name, "Their mod: 1");
    let c = plan.line("position x").unwrap();
    assert!(c.clash && c.keep.is_none() && c.mine.as_ref().unwrap().starts_with("50") && c.theirs.as_ref().unwrap().starts_with("100"), "{c:?}");
    // a choice can be taken back and made again, and the window asks before it loses one
    let mut view = crate::ui::merge_view::MergeView::default();
    view.remember(plan);
    assert!(view.may_leave());
    let (c, mut view) = (plan.line("position x").unwrap(), crate::ui::merge_view::MergeView::default());
    c.keep = None;
    view.remember(plan);
    plan.line("position x").unwrap().choose(Side::Theirs);
    view.remember(plan);
    assert!(!view.may_leave() && view.may_leave(), "the second time it was meant");
    view.step(plan, true);
    assert_eq!(plan.line("position x").unwrap().keep, None);
    view.step(plan, true);
    view.step(plan, false);
    assert_eq!(plan.line("position x").unwrap().keep, Some(Side::Theirs));
    let waits = (mine.app.saving(), mine.app.unsaved(), mine.app.panels.editor.only_drafts());
    mine.app.add_planned_mod();
    mine.work();
    assert_eq!(mine.app.changes.error, "", "{waits:?}");
    assert!(!mine.app.changes.adding);
    assert_eq!(mine.x_on_screen(), 100.0, "the Level Editor shows the added value");
    // and a later save of the level keeps it
    let p = &mut mine.app.panels.editor;
    p.begin_change();
    std::sync::Arc::make_mut(p.scene.as_mut().unwrap()).objects[0].position[1] += 1.0;
    mine.key(egui::Key::S, false);
    mine.settle();
    mine.work();
    assert_eq!(mine.x_in_mod(A), Some(100.0));
}

#[test]
fn edit_files_from_outside_are_asked_about() {
    let Some(mut r) = Run::new("outside") else { return };
    r.save_level(50.0);
    let path = r.root().join(format!("mod/edits/level3d/{A}.pack/level3d.bxon.json"));
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replacen("\"now\": 50.0", "\"now\": 60.0", 1)).unwrap();
    r.app.show_changes();
    r.work();
    assert_eq!(r.app.changes.outside.len(), 1, "{text}");
    let root = r.root();
    r.app.changes.write(&root, "", edits::build);
    r.work();
    assert!(r.app.changes.outside.is_empty() && r.app.changes.error.is_empty());
    assert_eq!((r.x_in_mod(A), r.x_on_screen()), (Some(60.0), 60.0));
}

/// The look for old drafts runs in the background when a project opens; a save can be quicker.
#[test]
fn a_level_saved_while_drafts_are_looked_for_is_not_reported() {
    let Some(mut r) = Run::new("late_look") else { return };
    r.save_level(50.0);
    assert!(r.app.not_in_mod().is_empty());
    let late = dqxi_formats::drafts::Drafts { levels: vec![A.into(), super::save_tests::B.into()], events: vec![A.into()], shared: true, ..Default::default() };
    r.app.panels.editor.drafts_found(&late);
    assert_eq!(r.app.panels.editor.not_in_mod.iter().collect::<Vec<_>>(), [super::save_tests::B], "the level is in the mod");
}

/// The list speaks of the level and its values, not of files, and Undo there puts the level back.
#[test]
fn my_changes_names_the_level() {
    let Some(mut r) = Run::new("cards") else { return };
    r.save_level(50.0);
    r.app.show_changes();
    r.work();
    let name = crate::ui::panels::level_kind::readable_level(A, false);
    assert_eq!(r.app.changes.cards.len(), 1, "{:?}", r.app.changes.cards);
    let c = r.app.changes.cards[0].clone();
    assert_eq!((c.name.as_str(), c.stuck), (name.as_str(), None));
    let line = c.lines.iter().find(|l| l.what.ends_with("position x")).unwrap_or_else(|| panic!("{c:?}"));
    assert_eq!(line.now.as_deref(), Some("50"));
    assert!(line.was.is_some() && line.undo.len() == 1);
    for shown in [c.name.clone(), c.summary()].into_iter().chain(c.lines.iter().map(|l| l.what.clone())) {
        assert!(!shown.contains("0x") && !shown.contains(".bxon") && !shown.contains(".pack"), "{shown}");
    }
    r.app.undo_from_list(&c.undo.iter().copied().collect::<Vec<_>>());
    r.work();
    assert_eq!(r.app.changes.error, "");
    assert!(r.app.changes.cards.is_empty() && !r.root().join(format!("mod/romfs/level3d/{A}.pack")).exists());
}

#[test]
fn changed_code_is_shown_line_by_line() {
    use crate::ui::change_words::{self, PROGRAM};
    use crate::ui::code_changes::Of;
    use dqxi_formats::{codebin::BASE, game_version, mod_diff::{Mark, Row}};
    let Some(mut r) = Run::new("code_changes") else { return };
    let root = r.root();
    // a small program: "Second" is changed
    std::fs::create_dir_all(root.join("decomp/ghidra")).unwrap();
    let f = |at: u32, name: &str| format!("{{\"address\": \"0x{at:08X}\", \"size\": 32, \"name\": \"{name}\", \"mode\": \"arm\"}}\n");
    std::fs::write(root.join("decomp/ghidra/functions_merged.jsonl"), f(BASE, "First") + &f(BASE + 32, "Second")).unwrap();
    let was = 0xE1A00000u32.to_le_bytes().repeat(16);
    let mut now = was.clone();
    now[48..52].copy_from_slice(&0xE12FFF1Eu32.to_le_bytes());
    for (p, d) in [(game_version::code_path(&root, None), &was), (root.join("mod/code/code.bin"), &now)] {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, d).unwrap();
    }
    r.app.show_changes();
    r.work();
    let card = r.app.changes.cards.iter().find(|c| c.group == PROGRAM).unwrap_or_else(|| panic!("{:?} {}", r.app.changes.cards, r.app.changes.error));
    assert_eq!(card.lines.iter().map(|l| (l.what.as_str(), l.code.clone())).collect::<Vec<_>>(), [("Second", Some(Of::Program(Some(BASE + 48))))]);
    assert_eq!(card.lines[0].much, "1 of 8 instructions");
    assert_eq!(change_words::counted(&r.app.changes.cards), "1 place in the game's code");

    let of = card.lines[0].code.clone().unwrap();
    r.app.changes.code.show(&root, of);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while r.app.changes.code.busy() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        r.frame(vec![]);
    }
    let (d, rows) = r.app.changes.code.seen().expect("the diff");
    assert_eq!((d.name.as_str(), d.gone, d.new), ("Second", 1, 1));
    assert_eq!((rows[0], *rows.last().unwrap()), (Row::Gap(1), Row::Line(8)));
    let new = d.lines.iter().find(|l| l.mark == Mark::New).unwrap();
    assert!(new.at == format!("{:08X}", BASE + 48) && new.text.ends_with("bx lr"), "{new:?}");
}
