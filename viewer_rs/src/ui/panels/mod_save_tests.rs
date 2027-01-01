//! Ctrl+S writes every page into the mod, and Play / Export do not leave edits behind. Runs the app's own frame
//! (menus, shortcuts, dialogs) in a temporary project without a window; nothing is exported or booted.

use super::save_tests::{A, B, open, project};
use super::*;
use crate::app::Section;
use crate::ui::quit::Quit;
use std::time::{Duration, Instant};

pub(super) const GAME_FILE: &str = "original/DQXI.3ds";
pub(super) const EMULATOR: &str = "third_party/emutest/azahar/azahar.exe";
const ITEM: &str = "syscmn/item.json";

pub(super) struct Run {
    pub app: ViewerApp,
    pub ctx: egui::Context,
    /// the frame also has a text field that is being typed in
    pub typing: bool,
    /// a page to draw in the middle
    pub page: Option<fn(&mut ViewerApp, &mut egui::Ui)>,
}

impl Drop for Run {
    fn drop(&mut self) {
        // the edit files are written on a thread
        let until = Instant::now() + Duration::from_secs(10);
        while self.app.changes.busy() && Instant::now() < until {
            self.app.changes.poll_for_test();
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = std::fs::remove_dir_all(&self.app.dirs.root);
    }
}

pub(super) fn copy(root: &Path, files: &[String]) -> Option<()> {
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?;
    for f in files {
        let to = root.join(f);
        std::fs::create_dir_all(to.parent()?).ok()?;
        std::fs::copy(real.join(f), to).ok()?;
    }
    Some(())
}

impl Run {
    pub(super) fn new(name: &str) -> Option<Run> {
        let root = project(&format!("mod_{name}"))?;
        let mut files: Vec<String> = ["game_data/romfs/syscmn.pack", "game_data/packs/syscmn/item.bxon", "tools/table_schemas.json"].map(String::from).into();
        for level in [A, B] {
            files.extend([format!("game_data/romfs/level3d/{level}.pack"), format!("game_data/packs/level3d/{level}/level3d.bxon")]);
        }
        copy(&root, &files)?;
        // Play looks whether they are there
        for f in [GAME_FILE, EMULATOR] {
            std::fs::create_dir_all(root.join(f).parent()?).ok()?;
            std::fs::write(root.join(f), b"").ok()?;
        }
        Some(Run { app: ViewerApp::headless(root), ctx: egui::Context::default(), typing: false, page: None })
    }

    pub(super) fn root(&self) -> PathBuf {
        self.app.dirs.root.clone()
    }

    pub(super) fn frame(&mut self, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 900.0))),
            events,
            ..Default::default()
        };
        let (app, typing, page) = (&mut self.app, self.typing, self.page);
        let mut out = self.ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            crate::ui::projects::show(app, &ctx);
            crate::ui::quit::show(app, &ctx);
            crate::ui::play_needs::show(app, &ctx);
            crate::ui::no_spot::show(app, &ctx);
            crate::ui::panels::shopkeeper::show(app, &ctx);
            crate::ui::recovery::tick(app, &ctx);
            crate::ui::changes::tick(app, &ctx);
            crate::ui::forged_items::show(app, &ctx);
            crate::ui::shell::show(app, ui);
            if let Some(page) = page {
                page(app, ui);
            }
            if typing {
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut String::from("abc")).id(egui::Id::unique("field")));
                });
            }
        });
        out.textures_delta.clear();
    }

    pub(super) fn key(&mut self, key: egui::Key, shift: bool) {
        let modifiers = egui::Modifiers { shift, ..egui::Modifiers::COMMAND };
        self.frame(vec![egui::Event::ModifiersChanged(modifiers), egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
        self.frame(vec![egui::Event::ModifiersChanged(Default::default())]);
    }

    /// Frames until the saves are through.
    pub(super) fn settle(&mut self) {
        let until = Instant::now() + Duration::from_secs(90);
        for _ in 0..3 {
            self.frame(vec![]);
        }
        while self.app.saving() {
            assert!(Instant::now() < until, "a save hangs");
            std::thread::sleep(Duration::from_millis(5));
            self.frame(vec![]);
        }
        self.frame(vec![]);
    }

    pub(super) fn open(&mut self, level: &str) {
        let root = self.root();
        open(&mut self.app.panels.editor, &root, level);
        self.app.section = Section::Editor;
    }

    /// Moves the first object of the level in front.
    pub(super) fn move_object(&mut self, x: f32) {
        let p = &mut self.app.panels.editor;
        p.begin_change();
        Arc::make_mut(p.scene.as_mut().unwrap()).objects[0].position[0] = x;
    }

    /// Where the first object of `level` is in the mod; `None` without the level.
    pub(super) fn x_in_mod(&self, level: &str) -> Option<f32> {
        let raw = std::fs::read(self.root().join(format!("mod/romfs/level3d/{level}.pack"))).ok()?;
        let pack = dqxi_formats::pack::Pack::parse(&raw).unwrap();
        let data = pack.data(pack.entries.iter().find(|e| e.name == "level3d.bxon").unwrap());
        let first = &super::save_tests::scene(&self.root(), level).objects[0];
        let at = usize::from_str_radix(first.field_offsets.position[0].trim_start_matches("0x"), 16).unwrap();
        Some(f32::from_le_bytes(data[at..at + 4].try_into().unwrap()))
    }

    fn edit_table(&mut self) {
        let mut doc = crate::data::tables::TableDoc::open(&self.app.dirs, ITEM).unwrap();
        let f = doc.fields().iter().find(|f| f.name.contains("price")).unwrap().clone();
        doc.set(3, &f, &crate::data::tables::Value::Int(77)).unwrap();
        self.app.panels.tables.doc = Some(doc);
    }

    /// Opens a small text bank in the Dialogues page.
    pub(super) fn open_lines(&mut self) {
        self.open_banks(1);
    }

    /// Opens the `n` smallest text banks one after another; their keys.
    pub(super) fn open_banks(&mut self, n: usize) -> Vec<String> {
        let real = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let index: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(real.join("game_assets/text/index.json")).unwrap()).unwrap();
        let mut banks: Vec<_> = index["banks"].as_array().unwrap().iter().filter(|b| (b["pack"] == "syscmn.pack" || b["pack"] == "gamecmn.pack") && b["count"].as_u64() > Some(3)).collect();
        banks.sort_by_key(|b| (b["pack"] != "syscmn.pack", b["count"].as_u64()));
        let keys: Vec<String> = banks[..n].iter().map(|b| b["key"].as_str().unwrap().to_string()).collect();
        for (bank, key) in banks.iter().zip(&keys) {
            let file = bank["file"].as_str().unwrap();
            let pack = key.split('/').next().unwrap();
            copy(&self.root(), &["game_assets/text/index.json".into(), format!("game_assets/text/{file}"), format!("game_data/packs/{key}.bxon"), format!("game_data/packs/{pack}/_pack.json")]).unwrap();
        }
        let until = Instant::now() + Duration::from_secs(30);
        while !self.app.panels.dialogues.ready() {
            assert!(Instant::now() < until, "the text index does not load");
            let mut panel = std::mem::take(&mut self.app.panels.dialogues);
            panel.ensure_loaded(&mut self.app);
            self.app.panels.dialogues = panel;
            std::thread::sleep(Duration::from_millis(5));
        }
        for key in &keys {
            assert_eq!(self.app.panels.dialogues.open_bank_key(key), Ok(true));
        }
        keys
    }

    fn table_in_mod(&self) -> bool {
        self.root().join("mod/romfs/syscmn.pack").is_file()
    }

    pub(super) fn started(&self) -> &[bool] {
        &self.app.panels.playtest.started
    }
}

#[test]
fn ctrl_s_saves_the_level_to_the_mod() {
    let Some(mut r) = Run::new("level") else { return };
    r.open(A);
    r.move_object(12.5);
    r.key(egui::Key::S, false);
    r.settle();
    assert_eq!(r.x_in_mod(A), Some(12.5));
    assert!(r.app.unsaved().is_empty(), "{:?}", r.app.unsaved());
    // again while another page is in front: the save must not wait for the level page to be drawn
    r.move_object(13.5);
    r.key(egui::Key::S, false);
    r.app.section = Section::Overview;
    r.settle();
    assert_eq!(r.x_in_mod(A), Some(13.5));
}

#[test]
fn ctrl_s_works_while_typing() {
    let Some(mut r) = Run::new("typing") else { return };
    r.open(A);
    r.move_object(12.5);
    r.typing = true;
    r.frame(vec![]);
    r.ctx.memory_mut(|m| m.request_focus(egui::Id::unique("field")));
    r.frame(vec![]);
    assert!(r.ctx.egui_wants_keyboard_input());
    r.key(egui::Key::S, false);
    r.settle();
    assert_eq!(r.x_in_mod(A), Some(12.5));
}

#[test]
fn ctrl_s_saves_a_table() {
    let Some(mut r) = Run::new("table") else { return };
    r.edit_table();
    r.app.section = Section::Tables;
    r.key(egui::Key::S, false);
    r.settle();
    assert!(r.table_in_mod());
    assert!(r.app.unsaved().is_empty(), "{:?}", r.app.unsaved());
    // taking the edit back is an edit too
    r.app.panels.tables.doc.as_mut().unwrap().undo();
    assert_eq!(r.app.unsaved().len(), 1);
    r.key(egui::Key::S, false);
    r.settle();
    let raw = std::fs::read(r.root().join("mod/romfs/syscmn.pack")).unwrap();
    let pack = dqxi_formats::pack::Pack::parse(&raw).unwrap();
    let item = pack.data(pack.entries.iter().find(|e| e.name == "item.bxon").unwrap()).to_vec();
    assert!(item == std::fs::read(r.root().join("game_data/packs/syscmn/item.bxon")).unwrap(), "the mod still has the edit");
    assert!(r.app.unsaved().is_empty());
}

/// Dialogue lines are edited on their own page and inside the Level Editor.
#[test]
fn ctrl_s_saves_dialogue_lines() {
    for (name, section) in [("lines", Section::Dialogues), ("lines_level", Section::Editor)] {
        let Some(mut r) = Run::new(name) else { return };
        r.open_lines();
        r.app.panels.dialogues.set_line_text(0, "New text".into());
        assert_eq!(r.app.panels.dialogues.dirty_count(), 1);
        r.app.section = section;
        r.key(egui::Key::S, false);
        r.settle();
        assert_eq!(r.app.panels.dialogues.save_error(), None);
        assert_eq!(r.app.panels.dialogues.dirty_count(), 0, "{section:?}");
        assert!(r.table_in_mod());
    }
}

#[test]
fn save_all_puts_every_level_into_the_mod() {
    let Some(mut r) = Run::new("all") else { return };
    r.open(A);
    r.move_object(12.5);
    r.open(B);
    r.move_object(14.5);
    r.edit_table();
    r.app.section = Section::Overview;
    r.key(egui::Key::S, true);
    r.settle();
    assert_eq!((r.x_in_mod(A), r.x_in_mod(B), r.table_in_mod()), (Some(12.5), Some(14.5), true));
    assert!(r.app.unsaved().is_empty(), "{:?}", r.app.unsaved());
}

/// A new session (the app is started again) shows the objects as they were saved, and saving keeps them.
#[test]
fn a_reopened_level_has_its_saved_objects() {
    let Some(mut r) = Run::new("reopen") else { return };
    r.open(A);
    r.move_object(12.5);
    {
        let p = &mut r.app.panels.editor;
        p.selected_object = p.scene.as_ref().unwrap().objects.iter().position(|o| o.kind == "actor" && o.shape != 0);
        p.duplicate_selected().unwrap();
        let s = Arc::make_mut(p.scene.as_mut().unwrap());
        s.objects[1].deleted = true;
    }
    let root = r.root();
    assert!(r.app.panels.editor.save_project(&root));
    let before = super::save_tests::saved(&root, A);
    r.app.panels.editor = EditorPanel::default();
    let pool = crate::utils::Pool::new(1);
    r.app.panels.editor.select(&root, &pool, A);
    let until = Instant::now() + Duration::from_secs(30);
    while r.app.panels.editor.loading {
        assert!(Instant::now() < until, "the level does not load");
        r.app.panels.editor.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(r.app.unsaved().is_empty(), "a saved level is not unsaved: {:?}", r.app.unsaved());
    assert!(r.app.panels.editor.save_project(&root));
    let after = super::save_tests::saved(&root, A);
    assert_eq!((&after["edits"], &after["ops"]), (&before["edits"], &before["ops"]));
    assert!(before["ops"].as_array().unwrap().len() == 2 && !before["edits"].as_array().unwrap().is_empty());
}

#[test]
fn play_and_export_ask_about_unsaved_edits() {
    let Some(mut r) = Run::new("ask") else { return };
    // nothing to save: no question
    r.app.run_command("play");
    r.frame(vec![]);
    assert_eq!(r.started(), [true]);
    r.edit_table();
    for (id, play) in [("play", true), ("export", false)] {
        r.app.panels.playtest.started.clear();
        r.app.run_command(id);
        r.settle();
        assert!(r.started().is_empty() && r.app.quit.open(), "{id} left the edits behind without a word");
        r.app.quit.choose(Quit::Idle);
        r.settle();
        assert!(r.started().is_empty(), "{id} went on after Cancel");
        r.app.run_command(id);
        r.app.quit.choose(Quit::Drain);
        r.settle();
        assert_eq!(r.started(), [play], "{id} without the edits");
        assert!(!r.table_in_mod() && !r.app.quit.open());
    }
    r.app.panels.playtest.started.clear();
    r.app.run_command("play");
    r.app.quit.choose(Quit::Settle);
    for _ in 0..2 {
        r.frame(vec![]);
        assert!(r.started().is_empty() || r.table_in_mod(), "started before the save was done");
    }
    r.settle();
    assert_eq!(r.started(), [true]);
    assert!(r.table_in_mod() && !r.app.quit.open());
}

#[test]
fn a_failed_save_holds_play_back() {
    let Some(mut r) = Run::new("fail") else { return };
    r.edit_table();
    std::fs::remove_file(r.root().join("game_data/romfs/syscmn.pack")).unwrap();
    r.app.run_command("play");
    r.app.quit.choose(Quit::Settle);
    r.settle();
    assert!(r.started().is_empty() && r.app.quit.open());
}

/// A draft is safe on disk, so closing the window does not ask, but the game would not have it.
#[test]
fn play_asks_about_a_level_that_is_only_a_draft() {
    let Some(mut r) = Run::new("draft") else { return };
    r.open(A);
    r.move_object(12.5);
    let root = r.root();
    assert!(r.app.panels.editor.save_project(&root));
    assert!(r.app.unsaved().is_empty(), "{:?}", r.app.unsaved());
    r.app.run_command("play");
    r.settle();
    assert!(r.started().is_empty() && r.app.quit.open());
    r.app.quit.choose(Quit::Settle);
    r.settle();
    assert_eq!((r.started(), r.x_in_mod(A)), (&[true][..], Some(12.5)));
    r.app.panels.playtest.started.clear();
    r.app.run_command("play");
    r.frame(vec![]);
    assert_eq!(r.started(), [true], "the level is in the mod now");
}

/// Edits of every kind, each taken back with Ctrl+Z.
#[test]
fn an_undone_edit_is_not_unsaved_any_more() {
    let Some(mut r) = Run::new("undone") else { return };
    r.open(A);
    r.frame(vec![]);
    assert_eq!(r.app.unsaved(), Vec::<String>::new());
    let edits: [(&str, fn(&mut EditorPanel)); 5] = [
        ("object", |p| {
            p.begin_change();
            Arc::make_mut(p.scene.as_mut().unwrap()).objects[0].position[0] += 5.0;
        }),
        ("light", |p| {
            p.lights.push_undo();
            p.lights.lights[0].ambient = [1, 2, 3];
        }),
        ("material", |p| {
            let before = p.materials.materials.clone();
            p.materials.undo.push(before);
            p.materials.materials[0].brightness = 0.5;
        }),
        ("collision", |p| {
            collision_edit::push_undo(p);
            p.collision_moves[0] = [1.0, 2.0, 3.0];
        }),
        ("2D", |p| {
            p.view2d.on = true;
            p.view2d.test_step();
        }),
    ];
    let mut stuck = Vec::new();
    for saved_before in [false, true] {
        for (what, edit) in edits {
            edit(&mut r.app.panels.editor);
            r.app.panels.editor.dirty = true;
            r.frame(vec![]);
            assert_eq!(r.app.unsaved().len(), 1, "{what}");
            r.key(egui::Key::F9, false);
            assert!(r.app.panels.editor.dirty, "{what} is a change");
            let named = r.app.unsaved().join("");
            assert!(named.contains(what) || what == "2D" && named.contains("2D version"), "{what}: {named}");
            for _ in 0..4 {
                if r.app.panels.editor.can_undo() {
                    r.key(egui::Key::Z, false);
                    r.frame(vec![]);
                }
            }
            if !r.app.unsaved().is_empty() {
                stuck.push(format!("{what}, saved before: {saved_before}"));
            }
            r.app.panels.editor.view2d.on = false;
            r.app.panels.editor.dirty = false;
        }
        // the same with something in the mod already: only what is not saved counts
        r.move_object(50.0);
        r.key(egui::Key::S, false);
        r.settle();
        r.app.panels.editor.undo.clear();
    }
    assert!(stuck.is_empty(), "still unsaved after undo: {stuck:?}");

    // undoing past the last save is a change again
    r.move_object(60.0);
    r.key(egui::Key::S, false);
    r.settle();
    r.key(egui::Key::Z, false);
    r.frame(vec![]);
    assert_eq!(r.app.unsaved().len(), 1, "the mod has the object at 60");
}

/// An item of an older version that is still a "+3": nothing changes before the answer, and "leave" is remembered.
#[test]
fn a_leftover_forge_level_is_asked_about() {
    use dqxi_formats::repair;
    for fix in [true, false] {
        let Some(mut r) = Run::new(if fix { "forged_fix" } else { "forged_leave" }) else { return };
        let mut doc = crate::data::tables::TableDoc::open(&r.app.dirs, ITEM).unwrap();
        let row = doc.claim_row(300).unwrap();
        r.app.panels.tables.doc = Some(doc);
        r.app.section = Section::Tables;
        r.app.boot_step.0 = usize::MAX;
        r.settle();
        assert!(r.app.forged.found.is_empty(), "not while something is unsaved");
        r.key(egui::Key::S, false);
        r.settle();
        let until = Instant::now() + Duration::from_secs(30);
        while r.app.forged.found.is_empty() {
            assert!(Instant::now() < until, "it does not ask");
            std::thread::sleep(Duration::from_millis(5));
            r.frame(vec![]);
        }
        assert_eq!(r.app.forged.found.iter().map(|(f, on)| (f.row, f.level, *on)).collect::<Vec<_>>(), [(row, 3, true)]);
        let pack = r.root().join("mod/romfs/syscmn.pack");
        let before = std::fs::read(&pack).unwrap();
        r.frame(vec![]);
        assert!(std::fs::read(&pack).unwrap() == before);
        r.app.answer_forged(fix);
        assert_eq!(std::fs::read(&pack).unwrap() != before, fix);
        assert!(r.app.forged.found.is_empty() && repair::forged_items(&r.root()).unwrap().is_empty());
    }
}
