//! Play starts the game where the level is being edited. Nothing is exported or booted here.

use super::mod_save_tests::{EMULATOR, GAME_FILE, Run, copy};
use super::play_spot::Lacks;
use crate::ui::play_needs::Missing;
use super::save_tests::{A, B};
use crate::app::Section;
use crate::ui::quit::Quit;

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn floors(r: &Run) -> crate::data::walk::WalkResult {
    let p = &r.app.panels.editor;
    let starts: Vec<[f32; 3]> = p.scene.as_ref().unwrap().objects.iter().filter(|o| o.kind == "trigger").map(|o| o.position).collect();
    crate::data::walk::check(&super::level_tools::hero_triangles(p), &starts)
}

fn run(name: &str) -> Option<Run> {
    let mut r = Run::new(name)?;
    let bg = |l: &str| format!("game_data/packs/3d/bg/{l}/{l}_chit.rcb");
    copy(&r.root(), &[bg(A), bg(B)])?;
    r.open(A);
    r.frame(vec![]);
    let root = r.root();
    r.app.panels.editor.ensure_layers(&root);
    Some(r)
}

#[test]
fn play_starts_in_the_open_level() {
    let Some(mut r) = run("here") else { return };
    r.app.run_command("play");
    r.frame(vec![]);
    let spot = r.app.panels.playtest.started_at.clone().expect("Play forgot the level");
    assert_eq!((spot.level.as_str(), spot.flat), (A, false));
    // from another page too, but Export and "title screen" have nothing to do with it
    r.app.section = Section::Items;
    r.app.panels.playtest.started_at = None;
    r.app.run_command("play");
    assert_eq!(r.app.panels.playtest.started_at.as_ref().map(|s| s.level.as_str()), Some(A));
    r.app.run_command("export");
    assert_eq!(r.app.panels.playtest.started_at, None);
    r.app.run_command("play_title");
    assert_eq!((r.started().last(), r.app.panels.playtest.started_at.clone()), (Some(&true), None));
}

#[test]
fn play_without_a_level_starts_at_the_title() {
    let Some(mut r) = Run::new("here_none") else { return };
    r.app.run_command("play");
    assert_eq!((r.started(), r.app.panels.playtest.started_at.clone()), (&[true][..], None));
}

#[test]
fn the_spot_survives_the_question_about_unsaved_edits() {
    let Some(mut r) = run("here_ask") else { return };
    r.move_object(1.25);
    r.app.run_command("play");
    r.settle();
    assert!(r.started().is_empty() && r.app.quit.open());
    r.app.quit.choose(Quit::Drain);
    r.settle();
    assert_eq!(r.started(), [true]);
    assert_eq!(r.app.panels.playtest.started_at.as_ref().map(|s| s.level.as_str()), Some(A));
}

#[test]
fn the_hero_stands_on_the_floor_next_to_the_selected_object() {
    let Some(mut r) = run("here_object") else { return };
    let (root, walk) = (r.root(), floors(&r));
    assert!(!walk.reached.is_empty(), "the test level has no floor");
    let count = r.app.panels.editor.scene.as_ref().unwrap().objects.len();
    let mut near = 0;
    for i in 0..count {
        let o = r.app.panels.editor.scene.as_ref().unwrap().objects[i].clone();
        if o.kind != "actor" || !walk.reachable_within(o.position[0], o.position[1], o.position[2], 2.0) {
            continue;
        }
        r.app.panels.editor.selected_object = Some(i);
        let s = r.app.panels.editor.play_spot(&root).unwrap().spot;
        let d = dist(s.at, o.position);
        assert!((0.6..4.0).contains(&d), "{d} from object {i}");
        assert!(walk.reachable(s.at[0], s.at[1], s.at[2]), "object {i}: not on the floor");
        // looks at it
        let to = [o.position[0] - s.at[0], o.position[2] - s.at[2]];
        let look = [s.facing.sin(), s.facing.cos()];
        assert!(to[0] * look[0] + to[1] * look[1] > 0.0, "object {i}: turned away");
        near += 1;
    }
    assert!(near > 0, "no person in the test level");
}

#[test]
fn without_a_selection_the_hero_stands_where_the_view_points() {
    let Some(mut r) = run("here_view") else { return };
    let (root, walk) = (r.root(), floors(&r));
    let p = &mut r.app.panels.editor;
    p.selected_object = None;
    for k in [0, walk.reached.len() / 2, walk.reached.len() - 1] {
        let (cell, y) = walk.reached[k];
        let [x, z] = walk.center(cell);
        p.camera.target = crate::math::Vec3::new(x, y, z);
        (p.camera.elevation, p.camera.distance) = (85.0, 1.5);
        let s = p.play_spot(&root).unwrap().spot;
        assert!(dist(s.at, [x, y, z]) < 2.5, "{:?} instead of {:?}", s.at, [x, y, z]);
        assert!(walk.reachable(s.at[0], s.at[1], s.at[2]));
    }
}

/// Every level of the game: the hero gets a floor to stand on, quickly. Reads the real game data (about a minute).
#[test]
#[ignore]
fn every_level_has_a_spot() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let Ok(maps) = std::fs::read_dir(root.join("game_assets/maps")) else { return };
    let mut levels: Vec<String> = maps.flatten().filter(|e| e.path().join("scene.json").is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    levels.sort();
    // every third is enough for a minute; DQXI_ALL_LEVELS=1 takes them all (about two)
    if std::env::var_os("DQXI_ALL_LEVELS").is_none() {
        levels = levels.into_iter().step_by(3).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let rows = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..5 {
            s.spawn(|| {
                while let Some(level) = levels.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let mut p = super::EditorPanel::default();
                    super::save_tests::open(&mut p, root, level);
                    let person = p.scene.as_ref().unwrap().objects.iter().position(|o| o.kind == "actor");
                    for (flat, chosen) in [(false, None), (false, person), (true, None)] {
                        if (flat && !p.view2d.has_grid()) || (chosen.is_none() && !flat && person.is_some()) {
                            continue;
                        }
                        p.view2d.on = flat;
                        p.selected_object = chosen;
                        let t = std::time::Instant::now();
                        let spot = p.play_spot(root);
                        let ms = t.elapsed().as_millis();
                        let ok = spot.as_ref().is_some_and(|s| s.spot.flat || {
                            let tris = super::level_tools::hero_triangles(&p);
                            let walk = crate::data::walk::check(&tris, &[]);
                            walk.cell_of(s.spot.at[0], s.spot.at[2]).is_some_and(|c| walk.floors[c].iter().any(|y| (y - s.spot.at[1]).abs() < 0.3))
                        });
                        rows.lock().unwrap().push((level.clone(), flat, chosen.is_some(), ok, ms, spot.map(|s| (s.spot.flat, s.spot.at, s.spot.facing)), p.collision.len()));
                    }
                }
            });
        }
    });
    let mut rows = rows.into_inner().unwrap();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let slow = rows.iter().max_by_key(|r| r.4).unwrap();
    println!("{} spots in {} levels, slowest {slow:?}", rows.len(), levels.len());
    for r in &rows {
        println!("ROW {r:?}");
    }
    // a level without any hero collision has no floor to find
    let bad: Vec<_> = rows.iter().filter(|r| !r.3 && r.6 > 0).collect();
    assert!(bad.is_empty(), "{} without a floor: {bad:?}", bad.len());
}

#[test]
fn the_2d_hero_stands_where_arrivals_lead() {
    let Some(mut r) = run("here_2d") else { return };
    let root = r.root();
    let p = &mut r.app.panels.editor;
    p.view2d.on = true;
    let spot = p.play_spot(&root).unwrap().spot;
    assert!(spot.flat);
    let reached = p.view2d.test_walked();
    assert!(!reached.is_empty() && reached.contains(&[spot.at[0] as i64, spot.at[1] as i64]), "{:?} is behind a wall", spot.at);
}

/// The start of a decrypted cartridge image of the game.
fn game_file(encrypted: bool) -> Vec<u8> {
    let mut d = vec![0u8; 0x4200];
    d[0x100..0x104].copy_from_slice(b"NCSD");
    d[0x120..0x124].copy_from_slice(&0x20u32.to_le_bytes());
    d[0x4100..0x4104].copy_from_slice(b"NCCH");
    d[0x4150..0x415A].copy_from_slice(b"CTR-P-BTZJ");
    d[0x418F] = if encrypted { 0 } else { 4 };
    d
}

#[test]
fn play_asks_for_a_game_file_that_is_gone_and_goes_on() {
    let Some(mut r) = run("here_rom") else { return };
    let root = r.root();
    std::fs::remove_file(root.join(GAME_FILE)).unwrap();
    r.app.run_command("play");
    r.frame(vec![]);
    assert!(r.started().is_empty(), "exported for nothing");
    assert_eq!(r.app.play_needs.as_ref().map(|n| n.what), Some(Missing::GameFile));
    // the wrong file is refused with a reason
    let file = root.join("my dump.3ds");
    std::fs::write(&file, game_file(true)).unwrap();
    r.app.game_file_chosen(&file);
    r.frame(vec![]);
    assert!(r.started().is_empty() && r.app.play_needs.as_ref().unwrap().error.contains("encrypted"));
    std::fs::write(&file, game_file(false)).unwrap();
    r.app.game_file_chosen(&file);
    r.frame(vec![]);
    assert!(r.app.play_needs.is_none());
    assert_eq!(r.started(), [true]);
    assert_eq!(r.app.panels.playtest.started_at.as_ref().map(|s| s.level.as_str()), Some(A), "the level is still the one to start in");
    assert_eq!(dqxi_formats::paths::boot_rom(&root), file, "it is remembered");
    // an export for the console needs neither
    std::fs::remove_file(&file).unwrap();
    r.app.run_command("export");
    assert_eq!(r.started(), [true, false]);
}

#[test]
fn play_without_an_emulator_offers_the_setup() {
    let Some(mut r) = run("here_emu") else { return };
    std::fs::remove_file(r.root().join(EMULATOR)).unwrap();
    r.app.run_command("play");
    r.frame(vec![]);
    assert!(r.started().is_empty());
    assert_eq!(r.app.play_needs.as_ref().map(|n| n.what), Some(Missing::Emulator));
}

/// levels whose file of that kind is empty
const NO_3D: &str = "m045_002a";
const NO_2D: &str = "b005_111a";

/// Opens another level of the game in the test project, the way the 3D view shows it.
fn open_real(r: &mut Run, level: &str) -> Option<()> {
    let mut files = Vec::new();
    for dir in [format!("game_assets/maps/{level}"), format!("game_data/packs/level3d/{level}"), format!("game_data/packs/level2d/{level}")] {
        let real = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent()?;
        files.extend(std::fs::read_dir(real.join(&dir)).ok()?.flatten().map(|e| format!("{dir}/{}", e.file_name().to_string_lossy())));
    }
    copy(&r.root(), &files)?;
    r.open(level);
    r.app.panels.editor.view2d = Default::default();
    Some(())
}

/// Files a new spawn point is made from, and the room this level borrows.
fn borrowed_room(r: &Run) -> Option<()> {
    let bg = "game_data/packs/3d/bg/m044_004a/m044_004a_chit.rcb".to_string();
    let bare = "game_data/packs/level3d/x004_001a/level3d.bxon".to_string();
    copy(&r.root(), &[bg, bare, "game_assets/maps/donors.json".into(), "game_data/packs/level3d/d002_003a/level3d.bxon".into(), "game_data/packs/syscmn/level_map.bxon".into(), format!("game_data/romfs/level3d/{NO_3D}.pack"), "game_data/romfs/syscmn.pack".into()])
}

/// The level has neither a 3D room nor a spawn point: Play says so one after the other, stays in 3D, and works once both
/// are there.
#[test]
fn a_level_without_a_spawn_point_says_so_and_gets_one() {
    let Some(mut r) = run("here_bare") else { return };
    if borrowed_room(&r).is_none() || open_real(&mut r, NO_3D).is_none() {
        return;
    }
    r.app.run_command("play");
    r.frame(vec![]);
    let n = r.app.no_spot.as_ref().expect("Play did not say what is missing");
    assert_eq!((n.lacks, n.other), (Lacks::Room, true));
    assert_eq!(n.fits.as_ref().map(|f| f.1.as_str()), Some("m044_004a"));
    assert!(r.started().is_empty() && !r.app.panels.editor.view2d.on);
    r.app.use_fitting_room();
    r.frame(vec![]);
    assert_eq!(r.app.no_spot.as_ref().map(|n| n.lacks), Some(Lacks::SpawnPoint), "{}", r.app.status);
    assert!(r.started().is_empty());
    r.app.add_spawn_point();
    let made = r.app.panels.editor.scene.as_ref().unwrap().objects.last().unwrap().clone();
    let floor = floors(&r);
    assert!(floor.cell_of(made.position[0], made.position[2]).is_some_and(|c| floor.floors[c].iter().any(|y| (y - made.position[1]).abs() < 0.3)), "not on the floor");
    r.app.save_all();
    r.settle();
    let root = r.root();
    assert_eq!(dqxi_formats::start_here::playable(&root, NO_3D, false), Some(true), "{}", r.app.status);
    r.app.run_command("play");
    r.settle();
    let spot = r.app.panels.playtest.started_at.clone().unwrap_or_else(|| panic!("{}", r.app.status));
    assert!(!spot.flat && dist(spot.at, made.position) < 1.0);
}

/// No room and no collision: another way is named, and the 2D version is only offered.
#[test]
fn a_level_without_collision_says_so() {
    let Some(mut r) = run("here_no_floor") else { return };
    if open_real(&mut r, "b020_005a").is_none() {
        return;
    }
    r.app.run_command("play");
    r.frame(vec![]);
    let n = r.app.no_spot.as_ref().unwrap();
    assert_eq!((n.lacks, n.fits.is_none(), n.steps().len()), (Lacks::Room, true, 3));
    assert!(r.started().is_empty());
}

#[test]
fn a_level_without_a_2d_version_says_so() {
    let Some(mut r) = run("here_deep") else { return };
    r.app.panels.editor.view2d.on = true;
    let to = r.root().join(format!("game_data/packs/level2d/{A}/level2d.bxon"));
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    // a 2D file without anything in it
    let real = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    std::fs::copy(real.join(format!("game_data/packs/level2d/{NO_2D}/level2d.bxon")), to).unwrap();
    r.app.run_command("play");
    assert_eq!(r.app.no_spot.as_ref().map(|n| (n.lacks, n.other)), Some((Lacks::Map2d, true)));
    assert!(r.started().is_empty());
    r.app.run_command("play_title");
    assert_eq!(r.started(), [true]);
}
