//! Edits must survive switching levels and Save All (no window: the panel is driven directly, on copies of two
//! real levels in a temporary project).

use super::*;
use std::path::PathBuf;

pub(super) const A: &str = "b002_101a";
pub(super) const B: &str = "b002_105a";

/// A temporary project with the files of levels A and B; `None` without game data.
pub(super) fn project(name: &str) -> Option<PathBuf> {
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?;
    let root = std::env::temp_dir().join(format!("dqxi_save_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for level in [A, B] {
        for dir in [format!("game_data/packs/3d/bg/{level}"), format!("game_assets/maps/{level}")] {
            let to = root.join(&dir);
            std::fs::create_dir_all(&to).unwrap();
            for f in std::fs::read_dir(real.join(&dir)).ok()?.flatten() {
                std::fs::copy(f.path(), to.join(f.file_name())).unwrap();
            }
        }
    }
    Some(root)
}

pub(super) fn scene(root: &Path, level: &str) -> Scene {
    serde_json::from_str(&std::fs::read_to_string(root.join("game_assets/maps").join(level).join("scene.json")).unwrap()).unwrap()
}

/// Opens `level` like a click in the project dock and draws a frame of it.
pub(super) fn open(p: &mut EditorPanel, root: &Path, level: &str) {
    p.request(root, level);
    if !p.restore(level) {
        let s = scene(root, level);
        p.original = s.objects.clone();
        p.scene = Some(Arc::new(s));
        p.selected_map = Some(level.into());
    }
    p.ensure_layers(root);
    // the big town pictures are over the texture size egui assumes without a graphics card
    let ctx = egui::Context::default();
    ctx.run_ui(egui::RawInput { max_texture_side: Some(16384), ..Default::default() }, |_| {}).textures_delta.clear();
    p.view2d.ensure(&ctx, root, level, &p.drafts);
}

fn edit_layers(p: &mut EditorPanel) {
    assert!(!p.collision.is_empty() && !p.lights.lights.is_empty() && !p.materials.materials.is_empty(), "the test level lacks a layer");
    p.collision_moves[0] = [1.0, 2.0, 3.0];
    p.collision_dropped[1] = true;
    p.collision_meshes.push(collision_edit::CollisionMesh::box_preset([0.0; 3], 0));
    p.lights.lights[0].ambient = [1, 2, 3];
    p.materials.materials[0].brightness = 0.5;
    p.view2d.test_edit();
    p.dirty = true;
}

fn check_layers(p: &EditorPanel) {
    let mut lost = Vec::new();
    if p.collision_moves[0] != [1.0, 2.0, 3.0] || !p.collision_dropped[1] || p.collision_meshes.len() != 1 {
        lost.push("collision");
    }
    if p.lights.lights[0].ambient != [1, 2, 3] {
        lost.push("lights");
    }
    if p.materials.materials[0].brightness != 0.5 {
        lost.push("materials");
    }
    if p.view2d.change_count() != 2 {
        lost.push("2D objects / walk grid");
    }
    assert!(lost.is_empty(), "lost: {}", lost.join(", "));
}

pub(super) fn saved(root: &Path, level: &str) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(root.join(format!("editor_projects/{level}.json"))).unwrap()).unwrap()
}

fn check_saved(root: &Path) {
    let v = saved(root, A);
    let n = |v: &serde_json::Value| v.as_array().map_or(0, Vec::len);
    let got = [&v["collision"], &v["collision_meshes"], &v["lights"], &v["materials"], &v["level2d"]["edits"], &v["level2d"]["cells"]].map(n);
    assert_eq!(got, [2, 1, 1, 1, 1, 1], "collision, added collision, lights, materials, 2D objects, 2D walk grid in the draft");
}

#[test]
fn unsaved_edits_survive_a_level_switch() {
    let Some(root) = project("switch") else { return };
    let mut p = EditorPanel::default();
    open(&mut p, &root, A);
    edit_layers(&mut p);
    open(&mut p, &root, B);
    assert!(p.lights.changed_count() + p.materials.changed_count() + p.view2d.change_count() + p.collision_meshes.len() == 0, "B shows edits of A");
    open(&mut p, &root, A);
    check_layers(&p);
    assert!(p.dirty, "A still counts as unsaved");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn save_all_writes_every_layer_of_a_background_level() {
    let Some(root) = project("all") else { return };
    let mut p = EditorPanel::default();
    open(&mut p, &root, A);
    edit_layers(&mut p);
    open(&mut p, &root, B);
    p.save_all_levels(&root);
    check_saved(&root);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn save_all_keeps_the_saved_layers_of_a_background_level() {
    let Some(root) = project("keep") else { return };
    let mut p = EditorPanel::default();
    open(&mut p, &root, A);
    edit_layers(&mut p);
    p.save_project(&root);
    check_saved(&root);
    // a later, unrelated edit, then another level and Save All
    Arc::make_mut(p.scene.as_mut().unwrap()).objects[0].position[0] += 1.0;
    p.dirty = true;
    open(&mut p, &root, B);
    p.save_all_levels(&root);
    check_saved(&root);
    assert!(!saved(&root, A)["edits"].as_array().unwrap().is_empty(), "the moved object is saved too");
    let _ = std::fs::remove_dir_all(root);
}
