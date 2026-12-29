//! "Map picture" of the Level settings: the bottom-screen map of a level (docs/agents/EDITOR_LEVEL_EVENTS_PLAN.md EV2 / EV3).
//! Backend `tools/level_map_image.py` (get / set / generate / reset). The picture can also be laid over the level floor
//! in the viewport, at the scale and centre the game uses, to check that it lines up.

use eframe::egui;

use super::*;

#[derive(Default)]
pub struct LevelMap {
    pub(super) job: crate::ui::tool_job::ToolJob,
    pub(super) job_kind: String,
    pub(super) msg: String,
    /// level the info below was read for
    pub(super) for_level: String,
    /// which bottom-screen map: "3d" or "2d" (follows the editor's 3D / 2D switch)
    pub(super) mode: String,
    pub(super) info: Option<serde_json::Value>,
    /// PNG shown as thumbnail / overlay (current picture, or a generated preview not written yet)
    pub(super) shown_png: Option<String>,
    pub(super) preview: bool,
    pub(super) tex: Option<(String, egui::TextureHandle)>,
    #[allow(dead_code)]
    pub(super) png_path: String,
    pub(super) scale: f32,
    pub(super) center: [f32; 2],
    pub(super) marks: bool,
    pub(super) marks_init: bool,
    pub(super) overlay: bool,
    pub(super) overlay_y: f32,
    /// scale + centre of the picture shown (for the overlay)
    pub(super) shown_geom: Option<(f32, [f32; 2], f32, f32)>,
    /// map rotation in degrees (ui_map_param floor +0x20) of the picture shown; 0 for pictures we write
    pub(super) shown_rot: f32,
    /// custom Bounding_00 scroll bounds & retail area-marker retention (F9)
    pub(super) custom_bounds: bool,
    pub(super) bounds_size: [f32; 2],
    pub(super) bounds_offset: [f32; 2],
    pub(super) keep_areas: bool,
    pub(super) show_viewport_frame: bool,
    /// a change shown in the Level card but not written yet (Save to mod writes it)
    pub(super) draft: Option<MapDraft>,
}

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub enum MapDraft {
    /// draw the map from the collision; true = with exit marks
    Generate(bool),
    /// a PNG the user picked
    Import(String),
    /// back to the retail map
    Reset,
}

fn mod_dir(root: &std::path::Path) -> String {
    root.join("mod").to_string_lossy().into_owned()
}

pub(super) fn start(lm: &mut LevelMap, root: &std::path::Path, kind: &str, label: &str, mut args: Vec<String>) {
    args.extend(["--mode".to_string(), lm.mode().to_string()]);
    if lm.job.running() {
        lm.msg = format!("Busy: {}", lm.job.label);
        return;
    }
    lm.job_kind = kind.to_string();
    lm.msg = format!("{label}\u{2026}");
    lm.job.start(root, label, "tools.level_map_image", args, None);
}

impl LevelMap {
    pub(super) fn mode(&self) -> &str {
        if self.mode == "2d" { "2d" } else { "3d" }
    }

    pub(super) fn is_2d(&self) -> bool {
        self.mode() == "2d"
    }

    /// file name stem for this level + mode
    fn stem(&self) -> String {
        if self.is_2d() { format!("{}_2d", self.for_level) } else { self.for_level.clone() }
    }
}

fn f32_of(v: &serde_json::Value) -> Option<f32> {
    v.as_f64().map(|x| x as f32)
}

pub(super) fn poll(app: &mut ViewerApp, ctx: &egui::Context) {
    let root = app.dirs.root.clone();
    let lm = &mut app.panels.editor.level_map;
    if lm.job.running() {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    let Some(res) = lm.job.poll() else { return };
    let kind = std::mem::take(&mut lm.job_kind);
    if !res.ok {
        lm.msg = format!("Failed: {}", res.summary());
        return;
    }
    let last = res.stdout.lines().rev().find(|l| l.trim_start().starts_with('{')).unwrap_or("").to_string();
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&last) else {
        lm.msg = format!("Done: {}", res.summary());
        return;
    };
    let geom = |v: &serde_json::Value| -> Option<(f32, [f32; 2], f32, f32)> {
        let s = f32_of(&v["scale"])?;
        let c = v["center"].as_array().map(|a| [f32_of(&a[0]).unwrap_or(0.0), f32_of(&a[1]).unwrap_or(0.0)]);
        Some((s, c?, f32_of(&v["width"])?, f32_of(&v["height"])?))
    };
    match kind.as_str() {
        "get" => {
            lm.scale = f32_of(&v["scale"]).unwrap_or(3.0);
            if let Some(c) = v["center"].as_array() {
                lm.center = [f32_of(&c[0]).unwrap_or(0.0), f32_of(&c[1]).unwrap_or(0.0)];
            }
            let def_w = f32_of(&v["width"]).unwrap_or(256.0).max(320.0);
            let def_h = f32_of(&v["height"]).unwrap_or(256.0).max(240.0);
            lm.bounds_size = v["bounds_size"]
                .as_array()
                .map(|a| [f32_of(&a[0]).unwrap_or(def_w), f32_of(&a[1]).unwrap_or(def_h)])
                .unwrap_or([def_w, def_h]);
            lm.bounds_offset = v["bounds_offset"]
                .as_array()
                .map(|a| [f32_of(&a[0]).unwrap_or(0.0), f32_of(&a[1]).unwrap_or(0.0)])
                .unwrap_or([0.0, 0.0]);
            lm.keep_areas = v["keep_areas"].as_bool().unwrap_or(false);
            lm.custom_bounds = v["changed"].as_bool().unwrap_or(false)
                && ((lm.bounds_size[0] - def_w).abs() > 0.5
                    || (lm.bounds_size[1] - def_h).abs() > 0.5
                    || lm.bounds_offset[0].abs() > 0.5
                    || lm.bounds_offset[1].abs() > 0.5);
            lm.shown_png = v["png"].as_str().map(str::to_string);
            lm.shown_geom = geom(&v);
            lm.shown_rot = f32_of(&v["rotation"]).unwrap_or(0.0);
            lm.preview = false;
            lm.tex = None;
            lm.msg.clear();
            lm.info = Some(v);
        }
        "use_other" => {
            lm.msg.clear();
            if let Some(png) = v["png"].as_str().map(str::to_string) {
                set_draft(lm, &root, MapDraft::Import(png));
            }
        }
        "preview" | "retail" => {
            lm.shown_png = v["png"].as_str().map(str::to_string);
            lm.shown_geom = geom(&v);
            lm.shown_rot = f32_of(&v["rotation"]).unwrap_or(0.0);
            lm.preview = true;
            lm.tex = None;
            lm.msg.clear();
        }
        _ => {
            // set / generate / reset: read back what the mod now has
            lm.msg = match kind.as_str() {
                "reset" => "Back to the retail map.".into(),
                _ if lm.is_2d() => "Written into mod/ (2D map picture).".into(),
                _ => format!("Written into mod/ ({} map, scale {:.2}).", v["shape"].as_str().unwrap_or("?"), f32_of(&v["scale"]).unwrap_or(0.0)),
            };
            let level = lm.for_level.clone();
            let png = root.join("build/map_image").join(format!("{}.current.png", lm.stem()));
            lm.job_kind = "get".into();
            let mode = lm.mode().to_string();
            lm.job.start(&root, "Reading map", "tools.level_map_image", vec!["get".into(), level, "--mod".into(), mod_dir(&root), "--png".into(), png.to_string_lossy().into_owned(), "--mode".into(), mode], None);
        }
    }
}

/// Read the level's current map when the level (or the 3D / 2D switch) changes.
pub(super) fn ensure(app: &mut ViewerApp, scene: &Scene) {
    let root = app.dirs.root.clone();
    let mode = if app.panels.editor.view2d.on { "2d" } else { "3d" };
    let lm = &mut app.panels.editor.level_map;
    if lm.mode() != mode && !lm.job.running() && lm.draft.is_none() {
        lm.mode = mode.to_string();
        lm.for_level.clear();
        lm.overlay = false;
    }
    if !lm.marks_init {
        lm.marks = true;
        lm.marks_init = true;
    }
    if lm.for_level != scene.id && !lm.job.running() {
        lm.for_level = scene.id.clone();
        lm.info = None;
        lm.tex = None;
        lm.shown_png = None;
        lm.shown_geom = None;
        lm.shown_rot = 0.0;
        lm.custom_bounds = false;
        lm.bounds_size = [320.0, 240.0];
        lm.bounds_offset = [0.0, 0.0];
        lm.keep_areas = false;
        lm.draft = None;
        read_current(lm, &root);
    }
}

pub(super) fn read_current(lm: &mut LevelMap, root: &std::path::Path) {
    let png = root.join("build/map_image").join(format!("{}.current.png", lm.stem()));
    let args = vec!["get".into(), lm.for_level.clone(), "--mod".into(), mod_dir(root), "--png".into(), png.to_string_lossy().into_owned()];
    start(lm, root, "get", "Reading map", args);
    lm.msg.clear();
}

/// Texture of the picture shown (current map or the draft's preview).
pub(super) fn texture(lm: &mut LevelMap, ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let path = lm.shown_png.clone()?;
    let key = format!("{path}#{}", lm.preview);
    if lm.tex.as_ref().is_none_or(|(k, _)| *k != key) {
        lm.tex = crate::utils::decode_image(std::path::Path::new(&path), Some(512))
            .ok()
            .map(|img| (key.clone(), ctx.load_texture(format!("level_map/{key}"), img, egui::TextureOptions::NEAREST)));
    }
    lm.tex.as_ref().map(|(_, t)| t.clone())
}

/// Show what a draft will look like (runs the generator without writing).
pub(super) fn set_draft(lm: &mut LevelMap, root: &std::path::Path, draft: MapDraft) {
    let id = lm.for_level.clone();
    match &draft {
        MapDraft::Generate(marks) => {
            let mut a = vec!["generate".into(), id, "--dry-run".into(), "--mod".into(), mod_dir(root)];
            if !marks {
                a.push("--no-marks".into());
            }
            start(lm, root, "preview", "Drawing the map", a);
        }
        MapDraft::Import(png) => {
            lm.shown_png = Some(png.clone());
            lm.preview = true;
            lm.tex = None;
            lm.shown_rot = 0.0;
            if let Some(info) = &lm.info {
                lm.shown_geom = Some((lm.scale, lm.center, f32_of(&info["width"]).unwrap_or(256.0), f32_of(&info["height"]).unwrap_or(256.0)));
            }
        }
        MapDraft::Reset => {
            let png = root.join("build/map_image").join(format!("{}.retail.png", lm.stem()));
            let none = root.join("build").join("__no_mod__").to_string_lossy().into_owned();
            start(lm, root, "retail", "Reading the retail map", vec!["get".into(), id, "--mod".into(), none, "--png".into(), png.to_string_lossy().into_owned()]);
        }
    }
    lm.draft = Some(draft);
}

/// Gallery: take another level's map picture (same mode) as this level's draft picture.
pub(super) fn use_level_map(lm: &mut LevelMap, root: &std::path::Path, other: &str) {
    let png = root.join("build/map_image").join(format!("{other}_{}.source.png", lm.mode()));
    let none = root.join("build").join("__no_mod__").to_string_lossy().into_owned();
    start(lm, root, "use_other", "Reading that map", vec!["get".into(), other.to_string(), "--mod".into(), none, "--png".into(), png.to_string_lossy().into_owned()]);
}

pub(super) fn discard(lm: &mut LevelMap, root: &std::path::Path) {
    if lm.draft.take().is_some() {
        read_current(lm, root);
    }
}

/// The tool run that writes the draft into mod/.
pub(super) fn draft_job(lm: &LevelMap, root: &std::path::Path) -> Option<(&'static str, &'static str, Vec<String>)> {
    let id = lm.for_level.clone();
    let md = mod_dir(root);
    let push_opts = |a: &mut Vec<String>| {
        if lm.custom_bounds {
            a.extend([
                "--bounds-size".into(),
                format!("{}", lm.bounds_size[0].max(1.0)),
                format!("{}", lm.bounds_size[1].max(1.0)),
            ]);
            if lm.bounds_offset[0].abs() > 1e-4 || lm.bounds_offset[1].abs() > 1e-4 {
                a.extend([
                    "--bounds-offset".into(),
                    format!("{}", lm.bounds_offset[0]),
                    format!("{}", lm.bounds_offset[1]),
                ]);
            }
        }
        if lm.keep_areas {
            a.push("--keep-areas".into());
        }
    };
    Some(match lm.draft.as_ref()? {
        MapDraft::Generate(marks) => {
            let mut a = vec!["generate".into(), id, "--mod".into(), md];
            if !marks {
                a.push("--no-marks".into());
            }
            push_opts(&mut a);
            ("generate", "Writing the map", a)
        }
        // 2D: only the texture changes (pane, size and scale stay retail)
        MapDraft::Import(png) if lm.is_2d() => ("set", "Writing the 2D map picture", vec!["set".into(), id, "--png".into(), png.clone(), "--mod".into(), md]),
        MapDraft::Import(png) => {
            let mut a = vec![
                "set".into(),
                id,
                "--png".into(),
                png.clone(),
                "--scale".into(),
                format!("{}", lm.scale),
                "--center".into(),
                format!("{}", lm.center[0]),
                format!("{}", lm.center[1]),
                "--mod".into(),
                md,
            ];
            push_opts(&mut a);
            ("set", "Writing the map picture", a)
        }
        MapDraft::Reset => ("reset", "Restoring the retail map", vec!["reset".into(), id, "--mod".into(), md]),
    })
}

#[allow(dead_code)]
fn status(lm: &LevelMap, ui: &mut egui::Ui) {
    if !lm.msg.is_empty() {
        let color = if lm.msg.starts_with("Failed") { theme::ERR } else { theme::TEXT_DIM };
        ui.label(egui::RichText::new(&lm.msg).color(color).small());
    }
}

/// The map picture as a textured grid on the floor (perspective is approximated per cell).
pub(super) fn draw_overlay(p: &EditorPanel, painter: &egui::Painter, mvp: Mat4, rect: egui::Rect) {
    let lm = &p.level_map;
    let (true, Some((_, tex)), Some((s, c, w, h))) = (lm.overlay, lm.tex.as_ref(), lm.shown_geom) else { return };
    if s <= 0.0 {
        return;
    }
    // picture offset from its middle, turned by the map rotation (world = centre + R(rot) * offset)
    let (sin, cos) = lm.shown_rot.to_radians().sin_cos();
    let (sx, sz) = (w / s, h / s);
    const N: usize = 24;
    let mut mesh = egui::Mesh::with_texture(tex.id());
    let tint = egui::Color32::from_rgba_unmultiplied(255, 255, 255, 170);
    let mut idx = vec![None; (N + 1) * (N + 1)];
    for j in 0..=N {
        for i in 0..=N {
            let (u, v) = (i as f32 / N as f32, j as f32 / N as f32);
            let (dx, dz) = ((u - 0.5) * sx, (v - 0.5) * sz);
            let (x, z) = (c[0] + dx * cos - dz * sin, c[1] + dx * sin + dz * cos);
            if let Some(pt) = project(mvp, Vec3::new(x, lm.overlay_y, z), rect) {
                idx[j * (N + 1) + i] = Some(mesh.vertices.len() as u32);
                mesh.vertices.push(egui::epaint::Vertex { pos: pt, uv: egui::pos2(u, v), color: tint });
            }
        }
    }
    for j in 0..N {
        for i in 0..N {
            let k = |a: usize, b: usize| idx[b * (N + 1) + a];
            if let (Some(a), Some(b), Some(cc), Some(d)) = (k(i, j), k(i + 1, j), k(i, j + 1), k(i + 1, j + 1)) {
                mesh.indices.extend_from_slice(&[a, b, d, a, d, cc]);
            }
        }
    }
    if !mesh.indices.is_empty() {
        painter.add(egui::Shape::mesh(mesh));
    }
}
