//! File > Projects in the app's own frame, without a window.

use super::mod_save_tests::Run;
use super::save_tests::A;
use super::*;
use dqxi_formats::projects;

impl Run {
    /// The window's X, or what "close" sends.
    fn close(&mut self) {
        let mut input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 900.0))), ..Default::default() };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(input, |ui| crate::ui::quit::show(app, &ui.ctx().clone()));
        out.textures_delta.clear();
    }
}

#[test]
fn a_new_project_opens_without_the_mod_of_the_first() {
    let Some(mut r) = Run::new("projects") else { return };
    let main = r.root();
    for d in ["tools", "viewer_rs"] {
        std::fs::create_dir_all(main.join(d)).unwrap();
    }
    r.open(A);
    r.move_object(50.0);
    r.key(egui::Key::S, false);
    r.settle();
    r.work();
    assert!(main.join(format!("mod/romfs/level3d/{A}.pack")).is_file());

    r.app.show_projects();
    r.frame(vec![]);
    r.app.projects.name = "Second".into();
    r.app.create_project();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while r.app.projects.making() {
        assert!(std::time::Instant::now() < until, "{}", r.app.projects.error);
        std::thread::sleep(std::time::Duration::from_millis(5));
        r.frame(vec![]);
    }
    assert_eq!(r.app.projects.error, "");
    let to = r.app.projects.next.clone().expect("it is opened once it is made");
    assert_eq!(to, main.join("projects").join("Second"));
    assert!(!to.join(format!("mod/romfs/level3d/{A}.pack")).exists());

    // unsaved edits are asked about, and Cancel stays here
    r.move_object(70.0);
    r.app.panels.editor.dirty = true;
    r.close();
    assert!(r.app.quit.open() && r.app.projects.next.is_some());
    r.frame(vec![]);
    r.frame(vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
    r.frame(vec![]);
    assert!(!r.app.quit.open() && r.app.projects.next.is_none(), "closing the window later must not switch");
    assert_eq!(projects::last(&main), None);

    // saved: it goes through, and the next start opens the new project
    r.key(egui::Key::S, false);
    r.settle();
    r.work();
    let e = projects::all(&main).projects.into_iter().find(|p| p.name == "Second").unwrap();
    let ctx = r.ctx.clone();
    r.app.switch_project(&ctx, &e);
    r.close();
    assert_eq!(projects::last(&main), Some(to.clone()));

    // deleting takes it off the list, and its mod is kept
    std::fs::create_dir_all(to.join("mod/romfs")).unwrap();
    std::fs::write(to.join("mod/romfs/mine"), b"1").unwrap();
    r.app.delete_project("");
    assert_ne!(r.app.projects.error, "", "never the main one");
    r.app.delete_project(&e.path);
    assert_eq!(r.app.projects.error, "");
    assert!(r.app.projects.note.contains("deleted") && !to.exists());
    assert!(main.join("projects/deleted/Second/mod/romfs/mine").is_file() && main.join("tools").is_dir());
    assert!(!projects::all(&main).projects.iter().any(|p| p.name == "Second"));
}
