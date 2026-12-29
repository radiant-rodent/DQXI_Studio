//! Model library browser, 3D GPU viewport with skeletal animation & expressions,
//! materials inspector, Blender launcher, and BCH replace/import workflows.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use eframe::egui::{self, Color32, Vec2};

use crate::app::{paint_mesh_viewport_posed, ViewerApp};
use crate::render::camera::Camera;
use crate::render::gpu::RenderOptions;
use crate::render::mesh::Mesh;
use crate::theme;
use crate::ui::icons::{self, Icon};
use crate::ui::panels::asset_chrome;
use crate::utils::{human_count, human_size};

const LIST_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::left("models_list", "Models", crate::ui::icons::Icon::Tree);
const SIDE_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::right("models_inspector", "Inspector", crate::ui::icons::Icon::Inspector);

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Viewport,
    Catalog,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum SortKey {
    Name,
    Category,
    Size,
}

#[derive(PartialEq, Eq, Clone, Copy, Default)]
enum RightTab {
    #[default]
    Inspector,
    Replace,
}

const CATEGORY_ORDER: &[&str] = &[
    "Characters",
    "Monsters",
    "Weapons",
    "Props",
    "Mounts",
    "Animals",
    "Cutscene models",
    "Maps",
    "Other",
];

fn category_style(cat: &str) -> (&'static str, Color32) {
    match cat {
        "Characters" => ("CHR", Color32::from_rgb(108, 178, 245)),
        "Monsters" => ("MON", Color32::from_rgb(232, 106, 91)),
        "Weapons" => ("WPN", Color32::from_rgb(232, 184, 75)),
        "Props" => ("PRP", Color32::from_rgb(94, 201, 138)),
        "Mounts" => ("MNT", Color32::from_rgb(238, 152, 92)),
        "Animals" => ("ANI", Color32::from_rgb(95, 208, 214)),
        "Cutscene models" => ("CS", Color32::from_rgb(196, 134, 240)),
        "Maps" => ("MAP", Color32::from_rgb(142, 198, 118)),
        _ => ("OTH", theme::TEXT_DIM),
    }
}

/// What an edited file is meant to change in a BCH.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ModelEditMode {
    /// Edited OBJ vertex positions (same vertex count/order).
    Positions,
    /// Edited OBJ faces (same index count, same order).
    Indices,
    /// Edited PNG for one embedded texture (same dimensions, same PICA format).
    Texture,
}

pub struct ModelsPanel {
    pub query: String,
    pub category: Option<String>,
    sort: SortKey,
    sort_desc: bool,
    list: Vec<usize>,
    selected: Option<usize>,
    dirty: bool,
    pub camera: Camera,
    pub wireframe: bool,
    pub show_grid: bool,
    pub show_axes: bool,
    pub flat: bool,
    pub highlight: bool,
    /// show parts the game hides by default (alternate hand poses)
    pub show_hidden: bool,
    mesh: Option<Arc<Mesh>>,
    mesh_id: u64,
    loading: Option<usize>,
    stats: String,
    rx: Receiver<(usize, Result<Mesh, String>)>,
    tab: Tab,
    request: Option<String>,
    scroll_to_selected: bool,
    catalog_nav_row: Option<usize>,
    show_gl_stats: bool,
    right_tab: RightTab,
    /// Face poses from game_assets/models/face_expressions.json (eyes, mouth, uses).
    poses: Option<Vec<Pose>>,
    pose: Option<usize>,
    pose_rx: Receiver<(u64, Result<std::path::PathBuf, String>)>,
    /// Export/Replace workflow state (OBJ/PNG -> BCH -> PACK).
    tools: crate::ui::asset_jobs::AssetTools,
    edit_mode: ModelEditMode,
    texture_name: String,
    /// OBJ re-exported from the patched BCH, loaded on the next frame.
    pending_preview: Option<PathBuf>,
    /// Direct draw replacement via `tools/model_import.py`.
    import_obj_path: String,
    import_draw: i64,
    /// skeletal animation player (see model_anim.rs)
    pub(crate) anim: super::model_anim::AnimPlayer,
    /// a new mesh arrived; the animation player must be told on the next frame
    model_loaded: bool,
}

/// One facial expression: eye and mouth atlas translations, and how often the
/// game's animations use it.
#[derive(Clone, Copy)]
pub(crate) struct Pose {
    pub eyes: (f32, f32),
    pub mouth: (f32, f32),
    pub uses: u64,
}

impl Pose {
    fn label(&self, index: usize) -> String {
        if index == 0 {
            return "default (as exported)".into();
        }
        format!(
            "#{index}: eyes {:.2},{:.2}  mouth {:.2},{:.2}  ({} uses)",
            self.eyes.0, self.eyes.1, self.mouth.0, self.mouth.1, self.uses
        )
    }
}

/// The BCH a model export came from:
/// `game_assets/models/<rel>/<stem>/<stem>.obj` <- `game_data/<rel>/<stem>.bch`.
pub(crate) fn source_bch(root: &Path, rel_dir: &str, name: &str) -> Option<PathBuf> {
    let parent = Path::new(rel_dir).parent()?;
    Some(root.join("game_data").join(parent).join(format!("{name}.bch")))
}

/// The BCH path as `tools/asset_replace.py` expects it: relative to
/// `game_data/packs/` (e.g. `3d/model/ani00000a_h/ani00000a_h.bch`).
pub(crate) fn bch_asset(model: &crate::data::models::Model) -> Option<String> {
    let rel = model.rel_dir.replace('\\', "/");
    let rel = rel.strip_prefix("packs/")?;
    let dir = rel.rsplit_once('/').map(|(parent, _)| parent)?;
    Some(format!("{dir}/{}.bch", model.name))
}

/// Named embedded textures that the viewport already resolved for this model.
fn texture_names(mesh: &Mesh) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for group in &mesh.groups {
        if let Some(path) = &group.texture_path
            && let Some(stem) = path.file_stem().map(|s| s.to_string_lossy().into_owned())
                && !names.iter().any(|n| n.eq_ignore_ascii_case(&stem)) {
                    names.push(stem);
                }
    }
    names.sort();
    names
}

/// Top poses from the expression catalogue, with the export default first.
pub(crate) fn load_poses(models_dir: &Path) -> Vec<Pose> {
    let mut out = vec![Pose { eyes: (0.0, 0.0), mouth: (0.0, 0.0), uses: 0 }];
    let Ok(text) = std::fs::read_to_string(models_dir.join("face_expressions.json")) else {
        return out;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return out;
    };
    let pair = |v: &serde_json::Value| -> (f32, f32) {
        (
            v.get(0).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
            v.get(1).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
        )
    };
    for pose in json["poses"].as_array().into_iter().flatten().take(40) {
        let p = Pose {
            eyes: pair(&pose["eyes"]),
            mouth: pair(&pose["mouth"]),
            uses: pose["count"].as_u64().unwrap_or(0),
        };
        if p.eyes != (0.0, 0.0) || p.mouth != (0.0, 0.0) {
            out.push(p);
        }
    }
    out
}

impl Default for ModelsPanel {
    fn default() -> Self {
        Self {
            query: String::new(),
            category: None,
            sort: SortKey::Name,
            sort_desc: false,
            list: Vec::new(),
            selected: None,
            dirty: true,
            camera: Camera::default(),
            wireframe: false,
            show_grid: true,
            show_axes: true,
            flat: false,
            highlight: false,
            show_hidden: false,
            mesh: None,
            mesh_id: 0,
            loading: None,
            stats: String::new(),
            rx: channel().1,
            tab: Tab::Viewport,
            request: None,
            scroll_to_selected: false,
            catalog_nav_row: None,
            show_gl_stats: false,
            right_tab: RightTab::Inspector,
            poses: None,
            pose: None,
            pose_rx: channel().1,
            tools: Default::default(),
            edit_mode: ModelEditMode::Positions,
            texture_name: String::new(),
            pending_preview: None,
            import_obj_path: String::new(),
            import_draw: 0,
            anim: Default::default(),
            model_loaded: false,
        }
    }
}

impl ModelsPanel {
    pub fn request(&mut self, name: &str) {
        self.request = Some(name.to_string());
        self.dirty = true;
    }

    pub fn reset(&mut self) {
        self.query.clear();
        self.category = None;
        self.sort = SortKey::Name;
        self.sort_desc = false;
        self.dirty = true;
    }

    fn sort_list(&mut self, data: &crate::app::Data) {
        let desc = self.sort_desc;
        self.list.sort_by(|a, b| {
            let ma = &data.models.items[*a];
            let mb = &data.models.items[*b];
            let ord = match self.sort {
                SortKey::Name => ma.name.to_lowercase().cmp(&mb.name.to_lowercase()),
                SortKey::Category => ma.category.to_lowercase().cmp(&mb.category.to_lowercase()),
                SortKey::Size => ma.size.cmp(&mb.size),
            };
            if desc { ord.reverse() } else { ord }
        });
    }

    fn start_load(&mut self, pool: &crate::utils::Pool, index: usize, path: &std::path::Path) {
        if self.selected == Some(index) && self.mesh.is_some() && self.loading.is_none() {
            return;
        }
        self.selected = Some(index);
        self.loading = Some(index);
        self.model_loaded = true;
        self.texture_name.clear();
        let (tx, rx) = channel();
        self.rx = rx;
        let path = path.to_path_buf();
        pool.submit(move || {
            let result = crate::render::mesh::load_obj(&path);
            let _ = tx.send((index, result));
        });
    }

    fn poll(&mut self) {
        let Ok((index, result)) = self.rx.try_recv() else { return };
        self.loading = None;
        if self.selected != Some(index) {
            return;
        }
        match result {
            Ok(mesh) => {
                self.camera.frame(&mesh.bounds);
                self.stats = format!(
                    "{}{}  ·  {} tris  ·  {} verts",
                    human_count(mesh.parts),
                    if mesh.parts == 1 { " mesh" } else { " meshes" },
                    human_count(mesh.triangle_count),
                    human_count(mesh.vertex_count)
                );
                self.mesh = Some(Arc::new(mesh));
                self.mesh_id = crate::render::gpu::next_mesh_id();
                self.pose = None;
            }
            Err(e) => self.stats = format!("failed to load: {e}"),
        }
    }

    /// Bakes the selected pose (`dqxi_formats::faces::bake`) on the pool.
    fn bake_pose(
        &mut self,
        pool: &crate::utils::Pool,
        root: &Path,
        model: &crate::data::models::Model,
        index: usize,
        pose: Pose,
    ) {
        let Some(bch) = source_bch(root, &model.rel_dir, &model.name) else { return };
        let out = std::env::temp_dir().join(format!("dqxi_face_{}_{index}.png", model.name));
        let root = root.to_path_buf();
        let (tx, rx) = channel();
        self.pose_rx = rx;
        let id = self.mesh_id;
        self.stats = format!("baking expression #{index}…");
        pool.submit(move || {
            // the catalogue's decimal values (f32 here): through their shortest text, not a widening cast
            let f = |v: f32| v.to_string().parse::<f64>().unwrap_or(v as f64);
            let eyes = [f(pose.eyes.0), f(pose.eyes.1)];
            let mouth = [f(pose.mouth.0), f(pose.mouth.1)];
            let result = dqxi_formats::faces::bake(&root, &bch, eyes, mouth, &out).map(|_| out);
            let _ = tx.send((id, result));
        });
    }

    /// Swaps the face texture once a bake finishes.
    fn poll_pose(&mut self) {
        let Ok((id, result)) = self.pose_rx.try_recv() else { return };
        if id != self.mesh_id {
            return;
        }
        match result {
            Ok(png) => {
                if let Some(mesh) = self.mesh.as_ref() {
                    let mut mesh = (**mesh).clone();
                    for group in &mut mesh.groups {
                        let is_face = group
                            .texture_path
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .map(|n| n.to_string_lossy().contains("_composite") || n.to_string_lossy().starts_with("dqxi_face_"))
                            .unwrap_or(false);
                        if is_face {
                            group.texture_path = Some(png.clone());
                        }
                    }
                    self.mesh = Some(Arc::new(mesh));
                    self.mesh_id = crate::render::gpu::next_mesh_id();
                    self.stats = "expression applied".into();
                }
            }
            Err(e) => self.stats = format!("expression bake failed: {e}"),
        }
    }

    fn has_layered_face(&self) -> bool {
        self.mesh.as_ref().is_some_and(|m| {
            m.groups.iter().any(|g| {
                g.texture_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .is_some_and(|n| {
                        let n = n.to_string_lossy();
                        n.contains("_composite") || n.starts_with("dqxi_face_")
                    })
            })
        })
    }
}

fn find_blender() -> Option<PathBuf> {
    for candidate in [
        PathBuf::from(r"C:\Program Files\Blender Foundation\Blender 5.1\blender.exe"),
        PathBuf::from(r"C:\Program Files\Blender Foundation\Blender 5.0\blender.exe"),
        PathBuf::from(r"C:\Program Files\Blender Foundation\Blender 4.5\blender.exe"),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let exe = dir.join("blender.exe");
        if exe.is_file() {
            return Some(exe);
        }
    }
    None
}

/// Opens the model in Blender. The glTF carries textures and materials, so it is
/// preferred over the OBJ; the viewport switches to material preview and frames
/// the model.
pub fn open_in_blender(obj: &Path) -> Result<(), String> {
    let gltf = obj.with_extension("gltf");
    open_file_in_blender(if gltf.is_file() { &gltf } else { obj })
}

/// Opens an .obj, .gltf or .glb in a fresh Blender scene: game-hidden parts come in hidden,
/// armatures are drawn in front of the mesh so the joints stay visible.
pub fn open_file_in_blender(source: &Path) -> Result<(), String> {
    open_for_editing(source, None)
}

/// The same; with `save_to` Blender's DQXI tab gets a button that saves the model there.
pub fn open_for_editing(source: &Path, save_to: Option<&Path>) -> Result<(), String> {
    let blender = find_blender().ok_or_else(|| {
        "Blender not found. Install Blender or add blender.exe to PATH.".to_string()
    })?;
    let is_gltf = source.extension().is_some_and(|e| e.eq_ignore_ascii_case("gltf") || e.eq_ignore_ascii_case("glb"));
    let import = if is_gltf { "bpy.ops.import_scene.gltf" } else { "bpy.ops.wm.obj_import" };
    let extra = if is_gltf { ", disable_bone_shape=True" } else { "" };
    let script = std::env::temp_dir().join("dqxi_open_in_blender.py");
    let path = source.to_string_lossy().replace('\\', "/");
    // game blending the glTF keeps only as extras (alpha masks through UV 2, additive / multiply)
    let materials = include_str!("../../../../tools/blender_materials.py");
    let is_gltf_py = if is_gltf { "True" } else { "False" };
    let save_to = save_to.map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
    std::fs::write(
        &script,
        format!(
            r#"import bpy
{materials}
def load():
  for ob in list(bpy.data.objects):
    bpy.data.objects.remove(ob)
  {import}(filepath={path:?}{extra})
  tidy()
  if {is_gltf_py}:
    try:
      dqxi_materials({path:?})
    except Exception as e:
      print("DQXI materials:", e)
  return None
def tidy():
  for ob in bpy.context.scene.objects:
      if ob.get("dqxi_hidden") or (ob.type == 'MESH' and ob.name.startswith("Icosphere") and not ob.vertex_groups):
          ob.hide_set(True)
          ob.hide_render = True
      if ob.type == 'ARMATURE':
          ob.show_in_front = True
          ob.data.display_type = 'STICK'
          acts = list(bpy.data.actions)
          idle = next((a for a in acts if a.name.endswith("idle0")), None) or next((a for a in acts if "idle" in a.name), None) or (acts[0] if acts else None)
          if idle is not None:
              ob.animation_data_create()
              ob.animation_data.action = idle
              ad = ob.animation_data
              if hasattr(ad, "action_slot") and ad.action_slot is None and len(getattr(ad, "action_suitable_slots", [])):
                  ad.action_slot = ad.action_suitable_slots[0]
              bpy.context.scene.frame_start, bpy.context.scene.frame_end = (int(f) for f in idle.frame_range)
              bpy.context.scene.frame_set(bpy.context.scene.frame_start)
class DQXI_OT_play(bpy.types.Operator):
    bl_idname = "dqxi.play_action"
    bl_label = "Play clip"
    name: bpy.props.StringProperty()
    def execute(self, context):
        ob = context.object
        act = bpy.data.actions.get(self.name)
        if ob is None or ob.type != 'ARMATURE' or act is None:
            return {{'CANCELLED'}}
        ad = ob.animation_data_create()
        ad.use_nla = False
        ad.action = act
        if hasattr(ad, "action_slot") and len(getattr(ad, "action_suitable_slots", [])):
            ad.action_slot = ad.action_suitable_slots[0]
        sc = context.scene
        sc.frame_start, sc.frame_end = (int(f) for f in act.frame_range)
        sc.frame_set(sc.frame_start)
        return {{'FINISHED'}}
class DQXI_PT_clips(bpy.types.Panel):
    bl_label = "Animation clips"
    bl_space_type = 'VIEW_3D'
    bl_region_type = 'UI'
    bl_category = "DQXI"
    def draw(self, context):
        col = self.layout.column(align=True)
        cur = context.object.animation_data.action if context.object and context.object.animation_data else None
        for a in sorted(bpy.data.actions, key=lambda x: x.name):
            op = col.operator("dqxi.play_action", text=a.name, depress=(a == cur))
            op.name = a.name
SAVE_TO = {save_to:?}
class DQXI_OT_save(bpy.types.Operator):
    bl_idname = "dqxi.save_model"
    bl_label = "Save to DQXI Studio"
    bl_description = "Sends the model to the Studio. The preview there changes a moment later"
    def execute(self, context):
        import os
        os.makedirs(os.path.dirname(SAVE_TO), exist_ok=True)
        if context.object and context.object.mode != 'OBJECT':
            bpy.ops.object.mode_set(mode='OBJECT')
        bpy.ops.export_scene.gltf(filepath=SAVE_TO, export_format='GLB', export_animations=False, export_apply=False)
        self.report({{'INFO'}}, "Saved to DQXI Studio")
        return {{'FINISHED'}}
class DQXI_PT_save(bpy.types.Panel):
    bl_label = "DQXI Studio"
    bl_space_type = 'VIEW_3D'
    bl_region_type = 'UI'
    bl_category = "DQXI"
    bl_order = 0
    def draw(self, context):
        row = self.layout.row()
        row.scale_y = 1.6
        row.operator("dqxi.save_model", icon='EXPORT')
if SAVE_TO:
    bpy.utils.register_class(DQXI_OT_save)
    bpy.utils.register_class(DQXI_PT_save)
bpy.utils.register_class(DQXI_OT_play)
bpy.utils.register_class(DQXI_PT_clips)
def frame():
    for window in bpy.context.window_manager.windows:
        for area in window.screen.areas:
            if area.type != 'VIEW_3D':
                continue
            area.spaces.active.shading.type = 'MATERIAL'
            if SAVE_TO:
                area.spaces.active.show_region_ui = True
            region = next(r for r in area.regions if r.type == 'WINDOW')
            with bpy.context.temp_override(window=window, area=area, region=region):
                bpy.ops.view3d.view_all()
    return None
bpy.app.timers.register(load, first_interval=0.3)
bpy.app.timers.register(frame, first_interval=1.0)
"#
        ),
    )
    .map_err(|e| format!("cannot write Blender script: {e}"))?;
    std::process::Command::new(blender)
        .arg("--python")
        .arg(&script)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot launch Blender: {e}"))
}

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    // Load newly baked replacement OBJ if one just finished.
    if let Some(path) = app.panels.models.pending_preview.take()
        && let Some(index) = app.panels.models.selected {
            let pool = &app.pool;
            let panel = &mut app.panels.models;
            panel.mesh = None;
            panel.start_load(pool, index, &path);
        }

    app.panels.models.poll();
    app.panels.models.poll_pose();

    if !app.data().is_some_and(|d| d.models.ready) {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("Indexing models…"));
        });
        return;
    }

    // Resolve external cross-panel navigation requests before filtering.
    if let Some(req_name) = app.panels.models.request.take()
        && let Some(data) = app.data.as_deref() {
            let panel = &mut app.panels.models;
            let found = data
                .models
                .items
                .iter()
                .position(|m| m.name.eq_ignore_ascii_case(&req_name))
                .or_else(|| {
                    let q = req_name.to_lowercase();
                    data.models
                        .items
                        .iter()
                        .position(|m| m.name.to_lowercase().contains(&q))
                });
            if let Some(index) = found {
                panel.category = None;
                panel.query.clear();
                panel.dirty = true;
                panel.tab = Tab::Viewport;
                panel.scroll_to_selected = true;
                let path = data.models.items[index].obj.clone();
                panel.stats = format!("Loading {}…", data.models.items[index].name);
                panel.start_load(&app.pool, index, &path);
            }
        }

    if app.panels.models.dirty
        && let Some(data) = app.data.as_deref() {
            let panel = &mut app.panels.models;
            panel.list = data.models.search(&panel.query, panel.category.as_deref());
            panel.sort_list(data);
            panel.dirty = false;
            if panel.selected.is_none()
                && let Some(index) = panel.list.first().copied() {
                    let path = data.models.items[index].obj.clone();
                    panel.stats = format!("Loading {}…", data.models.items[index].name);
                    panel.start_load(&app.pool, index, &path);
                }
        }

    // Unconditional background job polling so replace/export completes across tabs.
    {
        let root = app.dirs.root.clone();
        let panel = &mut app.panels.models;
        if panel.tools.job.poll() {
            panel.tools.message = panel.tools.job.message.clone();
            panel.tools.error = panel.tools.job.error.clone();
            if let Some(path) = panel.tools.preview_path(&root)
                && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("obj")) {
                    panel.pending_preview = Some(path);
                }
            app.status = match panel.tools.error.clone() {
                Some(error) => format!("replace failed: {error}"),
                None => panel.tools.message.clone(),
            };
        }
    }

    // Global viewport shortcuts when not typing into a field.
    if !ui.ctx().egui_wants_keyboard_input() {
        let p = &mut app.panels.models;
        if ui.input(|i| i.key_pressed(egui::Key::F)) {
            if let Some(mesh) = &p.mesh {
                p.camera.frame(&mesh.bounds);
            }
        } else if ui.input(|i| i.key_pressed(egui::Key::W)) {
            p.wireframe = !p.wireframe;
        } else if ui.input(|i| i.key_pressed(egui::Key::G)) {
            p.show_grid = !p.show_grid;
        } else if ui.input(|i| i.key_pressed(egui::Key::H)) {
            p.show_hidden = !p.show_hidden;
        }
    }

    let panel = egui::Panel::left("models_list")
        .resizable(true)
        .default_size(284.0)
        .size_range(230.0..=400.0)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(8)));
    LIST_DOCK.show(ui, panel, |ui| show_left_dock(app, ui));

    let panel = egui::Panel::right("models_inspector")
        .resizable(true)
        .default_size(320.0)
        .size_range(260.0..=460.0)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(8)));
    SIDE_DOCK.show(ui, panel, |ui| show_right_dock(app, ui));

    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(theme::BG))
        .show(ui, |ui| show_center(app, ui));
}

fn show_left_dock(app: &mut ViewerApp, ui: &mut egui::Ui) {
    LIST_DOCK.header(ui, |_| {});
    let Some(data) = app.data.as_deref() else { return };
    let p = &mut app.panels.models;

    if asset_chrome::search_bar(ui, &mut p.query, "Search name, ID, category…") {
        p.dirty = true;
    }
    ui.add_space(4.0);

    ui.horizontal(|ui| {
        if let Some(c) = icons::segmented(
            ui,
            &[
                ("Name", p.sort == SortKey::Name, true, "Sort alphabetically"),
                ("Category", p.sort == SortKey::Category, true, "Sort by model category"),
                ("Size", p.sort == SortKey::Size, true, "Sort by OBJ size"),
            ],
        ) {
            p.sort = match c {
                1 => SortKey::Category,
                2 => SortKey::Size,
                _ => SortKey::Name,
            };
            p.dirty = true;
        }
        if asset_chrome::toggle_pill(
            ui,
            if p.sort_desc { "Desc" } else { "Asc" },
            p.sort_desc,
            "Toggle ascending/descending order",
        )
        .clicked()
        {
            p.sort_desc = !p.sort_desc;
            p.dirty = true;
        }
        if (!p.query.is_empty() || p.category.is_some()) && ui.link("Reset").clicked() {
            p.reset();
        }
    });

    ui.add_space(6.0);

    // Colored Category Chip Card
    let cats = data.models.categories();
    let mut ordered: Vec<(String, usize)> = Vec::new();
    for g in CATEGORY_ORDER {
        if let Some((_, c)) = cats.iter().find(|(n, _)| n == g) {
            ordered.push(((*g).to_string(), *c));
        }
    }
    for (n, c) in cats {
        if !ordered.iter().any(|(g, _)| g == n) {
            ordered.push((n.clone(), *c));
        }
    }
    let total_all = data.models.items.len();

    asset_chrome::category_card_frame().show(ui, |ui| {
        ui.label(egui::RichText::new("Categories").size(11.5).strong().color(theme::TEXT_DIM));
        ui.add_space(3.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
            if asset_chrome::category_chip(
                ui,
                &format!("All ({})", human_count(total_all)),
                theme::ACCENT,
                p.category.is_none(),
            )
            .clicked()
            {
                p.category = None;
                p.dirty = true;
            }
            for (cat, count) in &ordered {
                let active = p.category.as_deref() == Some(cat.as_str());
                let (_, col) = category_style(cat);
                if asset_chrome::category_chip(ui, &format!("{cat} ({})", human_count(*count)), col, active)
                    .clicked()
                {
                    p.category = if active { None } else { Some(cat.clone()) };
                    p.dirty = true;
                }
            }
        });
    });

    ui.add_space(5.0);
    ui.label(theme::faint_label(format!(
        "Showing {} / {} models",
        human_count(p.list.len()),
        human_count(total_all),
    )));
    ui.add_space(2.0);

    let selected = p.selected;
    let list = p.list.clone();
    let mut clicked: Option<usize> = None;
    let row_h = 38.0;

    let mut scroll_row = std::mem::take(&mut p.scroll_to_selected)
        .then(|| selected.and_then(|s| list.iter().position(|&v| v == s)))
        .flatten();
    if let Some((item, nav_row)) = crate::ui::list_nav(ui.ctx(), &list, selected.as_ref()) {
        clicked = Some(item);
        scroll_row = Some(nav_row);
        p.catalog_nav_row = Some(nav_row);
    }

    crate::ui::show_rows_scrolled(
        ui,
        "models_list_scroll",
        row_h,
        2.0,
        list.len(),
        scroll_row,
        |ui, range| {
            for r in range {
                let index = list[r];
                let Some(m) = data.models.items.get(index) else { continue };
                let (tag, col) = category_style(&m.category);
                let title = m.display_name.as_deref().unwrap_or(&m.name);
                // the id is the title when there is no name: never print it twice
                let mut sub = if m.display_name.is_some() {
                    format!("{} · {}", m.name, human_size(m.size))
                } else {
                    format!("{} · {}", m.category, human_size(m.size))
                };
                if m.has_gltf {
                    sub.push_str(" · glTF");
                }
                let dot = (app.panels.models.loading == Some(index)).then_some(theme::INFO);
                let resp = asset_chrome::list_row(ui, tag, col, title, &sub, selected == Some(index), dot);
                if resp.clicked() {
                    clicked = Some(index);
                }
            }
        },
    );

    if let Some(index) = clicked
        && let Some(m) = data.models.items.get(index) {
            let path = m.obj.clone();
            let name = m.name.clone();
            app.panels.models.stats = format!("Loading {name}…");
            app.panels.models.start_load(&app.pool, index, &path);
        }
}

fn show_right_dock(app: &mut ViewerApp, ui: &mut egui::Ui) {
    SIDE_DOCK.header(ui, |_| {});
    let model = app
        .panels
        .models
        .selected
        .and_then(|i| app.data.as_deref().and_then(|d| d.models.items.get(i)))
        .cloned();
    let Some(model) = model else {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("Select a model in the list to inspect or replace it."));
        });
        return;
    };

    let replace_busy = app.panels.models.tools.job.running;
    let replace_lbl = if replace_busy { "Replace (running…)" } else { "Replace & Import" };
    if let Some(c) = icons::segmented(
        ui,
        &[
            ("Inspector", app.panels.models.right_tab == RightTab::Inspector, true, "Inspect model metadata, geometry & materials"),
            (replace_lbl, app.panels.models.right_tab == RightTab::Replace, true, "Export, patch retail BCH, or import custom OBJ"),
        ],
    ) {
        app.panels.models.right_tab = if c == 0 { RightTab::Inspector } else { RightTab::Replace };
    }
    ui.add_space(6.0);

    let mut jump_texture: Option<String> = None;
    let root = app.dirs.root.clone();

    egui::ScrollArea::vertical()
        .id_salt("models_right_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| match app.panels.models.right_tab {
            RightTab::Inspector => {
                egui::CollapsingHeader::new(egui::RichText::new("Model").strong())
                    .default_open(true)
                    .show(ui, |ui| {
                        asset_chrome::kv_grid(
                            ui,
                            "mdl_meta_kv",
                            &[
                                ("title", model.display_name.clone().unwrap_or_else(|| "-".into())),
                                ("model id", model.name.clone()),
                                ("category", model.category.clone()),
                                ("obj size", human_size(model.size)),
                                ("sidecars", model.sidecars()),
                                ("directory", model.rel_dir.clone()),
                            ],
                        );
                    });

                if let Some(mesh) = app.panels.models.mesh.clone() {
                    egui::CollapsingHeader::new(egui::RichText::new("Geometry").strong())
                        .default_open(true)
                        .show(ui, |ui| {
                            let s = mesh.raw_bounds.size();
                            asset_chrome::kv_grid(
                                ui,
                                "mdl_geom_kv",
                                &[
                                    ("triangles", human_count(mesh.triangle_count)),
                                    ("vertices", human_count(mesh.vertex_count)),
                                    ("parts", mesh.parts.to_string()),
                                    ("materials", mesh.groups.len().to_string()),
                                    ("primary mtl", mesh.material.clone()),
                                    ("dimensions", mesh.dims_text()),
                                    ("raw extents", format!("{:.2} x {:.2} x {:.2}", s.x, s.y, s.z)),
                                ],
                            );
                            if mesh.non_finite > 0 || mesh.outliers > 0 {
                                ui.add_space(3.0);
                                ui.colored_label(
                                    theme::WARN,
                                    format!(
                                        "{} non-finite and {} stray vertices ignored when framing",
                                        human_count(mesh.non_finite),
                                        human_count(mesh.outliers)
                                    ),
                                );
                            }
                        });

                    egui::CollapsingHeader::new(egui::RichText::new(format!("Materials ({})", mesh.groups.len())).strong())
                        .default_open(true)
                        .show(ui, |ui| {
                            for (i, g) in mesh.groups.iter().enumerate() {
                                let title = if g.material.is_empty() {
                                    format!("material {i}")
                                } else {
                                    g.material.clone()
                                };
                                egui::CollapsingHeader::new(title)
                                    .id_salt(("model_material", i))
                                    .show(ui, |ui| {
                                        let tex = g
                                            .texture_path
                                            .as_ref()
                                            .and_then(|p| p.file_name())
                                            .map(|n| n.to_string_lossy().to_string())
                                            .unwrap_or_else(|| "none".into());
                                        asset_chrome::kv_grid(
                                            ui,
                                            ("mdl_mat_kv", i),
                                            &[
                                                ("texture", tex),
                                                ("blend", format!("{:?}", g.blend)),
                                                ("alpha cutoff", format!("{:.2}", g.alpha_cutoff)),
                                                ("hidden", g.hidden.to_string()),
                                                ("triangles", human_count(g.index_count / 3)),
                                            ],
                                        );
                                        if let Some(stem) = g
                                            .texture_path
                                            .as_ref()
                                            .and_then(|p| p.file_stem())
                                            .map(|s| s.to_string_lossy().into_owned())
                                            && ui.link("Inspect texture ->").clicked() {
                                                jump_texture = Some(stem);
                                            }
                                    });
                            }
                        });
                }

                egui::CollapsingHeader::new(egui::RichText::new("Quick Actions").strong())
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if crate::ui::widgets::btn(ui, "Open in Blender").clicked() {
                                match open_in_blender(&model.obj) {
                                    Ok(()) => app.status = "opened model in Blender".into(),
                                    Err(e) => app.status = e,
                                }
                            }
                            if crate::ui::widgets::btn(ui, "Export glTF/OBJ…")
                                .on_hover_text("Re-export the BCH to build/exports/models")
                                .clicked()
                            {
                                if let Some(asset) = bch_asset(&model) {
                                    app.panels.models.tools.start_export(&root, "model", &asset);
                                    app.panels.models.right_tab = RightTab::Replace;
                                } else {
                                    app.status = "this model is not in the game_assets/packs tree".into();
                                }
                            }
                        });
                        ui.add_space(3.0);
                        ui.horizontal_wrapped(|ui| {
                            if crate::ui::widgets::btn(ui, "Copy OBJ path").clicked() {
                                ui.ctx().copy_text(model.obj.to_string_lossy().into_owned());
                                app.status = "copied OBJ path".into();
                            }
                            if let Some(bch) = source_bch(&root, &model.rel_dir, &model.name)
                                && crate::ui::widgets::btn(ui, "Copy BCH path").clicked() {
                                    ui.ctx().copy_text(bch.to_string_lossy().into_owned());
                                    app.status = "copied source BCH path".into();
                                }
                        });
                    });
            }
            RightTab::Replace => {
                egui::CollapsingHeader::new(egui::RichText::new("Patch Retail BCH").strong())
                    .default_open(true)
                    .show(ui, |ui| {
                        let Some(asset) = bch_asset(&model) else {
                            ui.label(theme::faint_label(
                                "This model is outside game_assets/packs, so it has no retail BCH to patch.",
                            ));
                            return;
                        };
                        let names = app
                            .panels
                            .models
                            .mesh
                            .as_ref()
                            .map(|m| texture_names(m))
                            .unwrap_or_default();
                        let panel = &mut app.panels.models;
                        if panel.texture_name.is_empty()
                            && let Some(first) = names.first() {
                                panel.texture_name = first.clone();
                            }

                        if let Some(c) = icons::segmented(
                            ui,
                            &[
                                ("Positions", panel.edit_mode == ModelEditMode::Positions, true, "Patch edited OBJ vertex positions"),
                                ("Indices", panel.edit_mode == ModelEditMode::Indices, true, "Patch edited OBJ triangle indices"),
                                ("Texture", panel.edit_mode == ModelEditMode::Texture, true, "Replace an embedded BCH texture from PNG"),
                            ],
                        ) {
                            panel.edit_mode = match c {
                                1 => ModelEditMode::Indices,
                                2 => ModelEditMode::Texture,
                                _ => ModelEditMode::Positions,
                            };
                        }

                        if panel.edit_mode == ModelEditMode::Texture {
                            ui.add_space(4.0);
                            egui::ComboBox::from_id_salt("model_edit_texture")
                                .selected_text(if panel.texture_name.is_empty() {
                                    "choose texture".to_string()
                                } else {
                                    panel.texture_name.clone()
                                })
                                .width(ui.available_width())
                                .show_ui(ui, |ui| {
                                    for name in &names {
                                        if ui.selectable_label(&panel.texture_name == name, name).clicked() {
                                            panel.texture_name = name.clone();
                                        }
                                    }
                                });
                        }

                        ui.add_space(4.0);
                        let hint = match panel.edit_mode {
                            ModelEditMode::Positions => "edited .obj path (vertex order/count must not change)",
                            ModelEditMode::Indices => "edited .obj path (face count must not change)",
                            ModelEditMode::Texture => "edited .png path (keep the texture's dimensions)",
                        };
                        ui.add(
                            egui::TextEdit::singleline(&mut panel.tools.import_path)
                                .hint_text(hint)
                                .desired_width(f32::INFINITY),
                        );

                        ui.add_space(4.0);
                        asset_chrome::category_card_frame().show(ui, |ui| {
                            ui.label(theme::faint_label(match panel.edit_mode {
                                ModelEditMode::Positions => "Export to glTF/OBJ, move vertices in Blender keeping vertex count identical; bone-placed parts convert back automatically.",
                                ModelEditMode::Indices => "Only triangle indices change; vertex buffers, materials & UVs stay intact. Retopologise within the existing index budget.",
                                ModelEditMode::Texture => "PNG re-encodes to the embedded texture's original PICA format (ETC1/ETC1A4/RGB565/…).",
                            }));
                        });

                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            if crate::ui::widgets::btn(ui, "Export…")
                                .on_hover_text("Re-export the BCH to glTF + OBJ + textures")
                                .clicked()
                            {
                                panel.tools.start_export(&root, "model", &asset);
                            }
                            let family = if panel.edit_mode == ModelEditMode::Texture {
                                "model-texture"
                            } else {
                                "model"
                            };
                            let mut extra: Vec<String> = Vec::new();
                            match panel.edit_mode {
                                ModelEditMode::Indices => extra.push("--indices".into()),
                                ModelEditMode::Texture => {
                                    extra.push("--texture".into());
                                    extra.push(panel.texture_name.clone());
                                }
                                ModelEditMode::Positions => {}
                            }
                            if crate::ui::widgets::btn(ui, "Replace + preview").clicked() {
                                panel.tools.start_replace(&root, family, &asset, extra.clone(), false);
                            }
                            let busy = panel.tools.job.running;
                            if asset_chrome::accent_button(
                                ui,
                                "Replace + save to mod",
                                !busy,
                                "Patch BCH and stage into mod/romfs",
                            )
                            .clicked()
                            {
                                panel.tools.start_replace(&root, family, &asset, extra, true);
                            }
                        });
                        ui.add_space(4.0);
                        let _ = panel.tools.show_status(ui, &root);
                    });

                ui.add_space(6.0);

                egui::CollapsingHeader::new(egui::RichText::new("Import Custom OBJ Draw").strong())
                    .default_open(true)
                    .show(ui, |ui| {
                        let panel = &mut app.panels.models;
                        crate::ui::file_pick::path_field(ui, "model_import_obj", &mut panel.import_obj_path, "your OBJ model", "Choose the OBJ model", crate::ui::file_pick::Pick::File(crate::ui::file_pick::OBJ), f32::INFINITY);
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(theme::faint_label("replace draw"));
                            ui.add(egui::DragValue::new(&mut panel.import_draw).range(0..=200));
                            if crate::ui::widgets::btn(ui, "Import OBJ -> BCH")
                                .on_hover_text("Replaces that draw's geometry with the OBJ (tools/model_import.py, docs/reference/MODEL_IMPORT.md); writes build/exports/models/<name>_import.bch")
                                .clicked()
                            {
                                if let Some(bch) = source_bch(&root, &model.rel_dir, &model.name) {
                                    let out_dir = root.join("build/exports/models");
                                    let _ = std::fs::create_dir_all(&out_dir);
                                    let out = out_dir.join(format!("{}_import.bch", model.name));
                                    // the Rust port of tools/model_import.py, in-process (RP3f)
                                    let args: Vec<String> = vec![
                                        bch.to_string_lossy().into_owned(),
                                        panel.import_obj_path.clone(),
                                        "--draw".into(),
                                        panel.import_draw.to_string(),
                                        "--out".into(),
                                        out.to_string_lossy().into_owned(),
                                    ];
                                    let o = dqxi_formats::tools::run(&root, "model_import", &args, None);
                                    app.status = if o.code == 0 {
                                        format!("Imported into {} (stage via tools/new_map.py)", out.display())
                                    } else {
                                        format!("Import failed: {}", o.stderr.lines().last().unwrap_or(""))
                                    };
                                } else {
                                    app.status = "this model has no source BCH in game_data/packs".into();
                                }
                            }
                        });
                        ui.add_space(3.0);
                        ui.label(theme::faint_label("New shapes keep the draw's material; textures and materials cannot be changed yet (CL3)."));
                    });
            }
        });

    if let Some(tex_stem) = jump_texture {
        app.open_textures(&tex_stem, None);
    }
}

fn show_center(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let model = app
        .panels
        .models
        .selected
        .and_then(|i| app.data.as_deref().and_then(|d| d.models.items.get(i)))
        .cloned();

    // 1. Raised Top Studio Toolbar
    asset_chrome::toolbar_frame().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            let p = &mut app.panels.models;
            if let Some(c) = icons::segmented(
                ui,
                &[
                    ("Viewport", p.tab == Tab::Viewport, true, "Interactive 3D OpenGL model viewport"),
                    ("Catalog", p.tab == Tab::Catalog, true, "Sortable overview & breakdown of all extracted models"),
                ],
            ) {
                p.tab = if c == 0 { Tab::Viewport } else { Tab::Catalog };
            }

            if p.tab == Tab::Viewport {
                icons::vsep(ui);

                if icons::icon_button(ui, Icon::Wireframe, p.wireframe, true, "Toggle wireframe overlay [W]").clicked() {
                    p.wireframe = !p.wireframe;
                }
                if icons::icon_button(ui, Icon::Grid, p.show_grid, true, "Toggle ground grid [G]").clicked() {
                    p.show_grid = !p.show_grid;
                }
                if icons::icon_button(ui, Icon::Axes, p.show_axes, true, "Toggle XYZ origin axes").clicked() {
                    p.show_axes = !p.show_axes;
                }
                if asset_chrome::toggle_pill(ui, "Flat", p.flat, "Toggle flat vs smooth vertex normals").clicked() {
                    p.flat = !p.flat;
                }
                if asset_chrome::toggle_pill(ui, "Highlight", p.highlight, "Highlight silhouette & edges").clicked() {
                    p.highlight = !p.highlight;
                }
                if asset_chrome::toggle_pill(
                    ui,
                    "Hands",
                    p.show_hidden,
                    "Show hidden alternate hand pose meshes [H]",
                )
                .clicked()
                {
                    p.show_hidden = !p.show_hidden;
                }

                icons::vsep(ui);

                if icons::icon_button(ui, Icon::Focus, false, p.mesh.is_some(), "Fit model bounds in view [F]").clicked()
                    && let Some(mesh) = &p.mesh {
                        p.camera.frame(&mesh.bounds);
                    }
                if ui
                    .add(egui::Button::new(egui::RichText::new("Reset").size(11.5)).min_size(Vec2::new(42.0, 24.0)))
                    .on_hover_text("Reset orbit angle & fit model")
                    .clicked()
                {
                    let (ih, iv) = (p.camera.invert_horizontal, p.camera.invert_vertical);
                    p.camera = Camera::default();
                    p.camera.invert_horizontal = ih;
                    p.camera.invert_vertical = iv;
                    if let Some(mesh) = &p.mesh {
                        p.camera.frame(&mesh.bounds);
                    }
                }
                if icons::icon_button_sized(ui, Icon::Minus, Vec2::new(22.0, 24.0), false, true, None, "Zoom out").clicked() {
                    p.camera.zoom_steps(-1.0);
                }
                if icons::icon_button_sized(ui, Icon::Plus, Vec2::new(22.0, 24.0), false, true, None, "Zoom in").clicked() {
                    p.camera.zoom_steps(1.0);
                }
            }

            icons::vsep(ui);

            let is_vp = p.tab == Tab::Viewport;
            let mut show_left = LIST_DOCK.shown();
            let mut show_right = SIDE_DOCK.shown();
            icons::icon_menu_button(ui, "model_view_menu", Icon::Eye, Some("View"), "Camera & dock options", |ui| {
                if is_vp {
                    ui.checkbox(&mut p.camera.invert_horizontal, "Invert horizontal orbit drag");
                    ui.checkbox(&mut p.camera.invert_vertical, "Invert vertical orbit drag");
                    ui.checkbox(&mut p.show_gl_stats, "Show OpenGL renderer diagnostics");
                    ui.separator();
                }
                ui.checkbox(&mut show_left, "Show Model Browser dock");
                ui.checkbox(&mut show_right, "Show Inspector & Replace dock");
            });
            LIST_DOCK.set_shown(show_left);
            SIDE_DOCK.set_shown(show_right);

            // Right-aligned external tools + face expression selector
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(m) = &model {
                    if ui
                        .add(egui::Button::new(egui::RichText::new("Export…").size(11.5)).min_size(Vec2::new(0.0, 24.0)))
                        .on_hover_text("Re-export BCH to build/exports/models")
                        .clicked()
                    {
                        if let Some(asset) = bch_asset(m) {
                            let root = app.dirs.root.clone();
                            app.panels.models.tools.start_export(&root, "model", &asset);
                            app.panels.models.right_tab = RightTab::Replace;
                        } else {
                            app.status = "this model is not in the game_assets/packs tree".into();
                        }
                    }
                    if ui
                        .add(egui::Button::new(egui::RichText::new("Open in Blender").size(11.5)).min_size(Vec2::new(0.0, 24.0)))
                        .on_hover_text("Open glTF/OBJ with materials & rigged idle action in Blender")
                        .clicked()
                    {
                        match open_in_blender(&m.obj) {
                            Ok(()) => app.status = "opened model in Blender".into(),
                            Err(e) => app.status = e,
                        }
                    }

                    let p = &mut app.panels.models;
                    if p.tab == Tab::Viewport && p.has_layered_face() {
                        let poses = p.poses.get_or_insert_with(|| load_poses(&app.dirs.models)).clone();
                        let current = p.pose.unwrap_or(0);
                        let mut chosen = None;
                        egui::ComboBox::from_id_salt("face_pose")
                            .selected_text(format!(
                                "Expression: {}",
                                if current == 0 { "default".to_string() } else { format!("#{current}") }
                            ))
                            .width(155.0)
                            .show_ui(ui, |ui| {
                                for (i, pose) in poses.iter().enumerate() {
                                    if ui.selectable_label(current == i, pose.label(i)).clicked() {
                                        chosen = Some(i);
                                    }
                                }
                            })
                            .response
                            .on_hover_text("Bake a facial expression UV pose onto the face atlas");
                        if let Some(i) = chosen {
                            p.pose = Some(i);
                            p.bake_pose(&app.pool, &app.dirs.root, m, i, poses[i]);
                        }
                    }
                }
            });
        });
    });

    // 2. Dark Model Header & Animation Strip
    if let Some(m) = &model {
        asset_chrome::header_strip_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                let title = m.display_name.as_deref().unwrap_or(&m.name);
                ui.label(egui::RichText::new(title).size(13.5).strong().color(theme::TEXT));
                let (_, col) = category_style(&m.category);
                asset_chrome::pill_badge(ui, &m.category, col);
                if m.display_name.is_some() {
                    ui.label(egui::RichText::new(&m.name).monospace().size(11.0).color(theme::TEXT_FAINT));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(theme::dim_label(app.panels.models.stats.clone()));
                });
            });
            if app.panels.models.tab == Tab::Viewport {
                ui.add_space(2.0);
                app.panels.models.anim.ui(ui, &app.pool, &app.dirs.root);
            }
        });
    }

    match app.panels.models.tab {
        Tab::Viewport => show_viewport(app, ui, model.as_ref()),
        Tab::Catalog => show_catalog(app, ui),
    }
}

fn show_viewport(
    app: &mut ViewerApp,
    ui: &mut egui::Ui,
    model: Option<&crate::data::models::Model>,
) {
    // Show GL bar only on explicit toggle or renderer error.
    let gl = app.renderer();
    if let Ok(renderer) = gl.lock()
        && (app.panels.models.show_gl_stats || renderer.error.is_some()) {
            let err_msg = renderer.error.as_deref().unwrap_or("");
            asset_chrome::category_card_frame().show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::faint_label(format!(
                        "GL {} · on GPU: {} · drawn: {} tris · paints: {} · {}",
                        renderer.version.trim(),
                        if renderer.has_mesh() { 1 } else { 0 },
                        human_count(renderer.last_drawn),
                        renderer.last_paints,
                        renderer.mesh_label,
                    )));
                    if !err_msg.is_empty() {
                        ui.colored_label(theme::ERR, format!("Error: {err_msg}"));
                    }
                });
            });
        }

    if std::mem::take(&mut app.panels.models.model_loaded) {
        let (name, bch) = model
            .map(|m| (m.name.clone(), source_bch(&app.dirs.root, &m.rel_dir, &m.name)))
            .unwrap_or_default();
        let now = ui.ctx().input(|i| i.time);
        app.panels.models.anim.model_changed(&app.dirs.root, &name, bch, now);
    }

    {
        let panel = &mut app.panels.models;
        if panel.anim.tick(ui.ctx(), panel.mesh.as_ref(), panel.mesh_id, &app.pool, &app.dirs.root) {
            panel.mesh_id = crate::render::gpu::next_mesh_id();
        }
    }

    let mut camera = app.panels.models.camera;
    let opts = RenderOptions {
        wireframe: app.panels.models.wireframe,
        show_grid: app.panels.models.show_grid,
        show_axes: app.panels.models.show_axes,
        flat: app.panels.models.flat,
        highlight: app.panels.models.highlight,
        show_hidden: app.panels.models.show_hidden,
        ..Default::default()
    };
    let posed = app.panels.models.anim.posed();
    let mesh = app
        .panels
        .models
        .mesh
        .as_ref()
        .map(|m| (app.panels.models.mesh_id, m.clone()));

    let avail = ui.available_size();
    let vp_h = (avail.y - 24.0).max(120.0);
    let response = ui
        .allocate_ui(Vec2::new(avail.x, vp_h), |ui| {
            paint_mesh_viewport_posed(ui, app.renderer(), &camera, opts, mesh, posed)
        })
        .inner;

    let mut refresh = false;
    if response.dragged_by(egui::PointerButton::Primary) {
        let d = response.drag_delta();
        if d != Vec2::ZERO {
            camera.orbit(d.x, d.y);
            refresh = true;
        }
    }
    if response.dragged_by(egui::PointerButton::Secondary)
        || response.dragged_by(egui::PointerButton::Middle)
    {
        let d = response.drag_delta();
        if d != Vec2::ZERO {
            camera.pan(d.x, d.y, response.rect.height());
            refresh = true;
        }
    }
    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
    if response.hovered() && scroll != 0.0 {
        camera.zoom(scroll);
        refresh = true;
    }
    if response.double_clicked() {
        let (ih, iv) = (camera.invert_horizontal, camera.invert_vertical);
        camera = Camera::default();
        camera.invert_horizontal = ih;
        camera.invert_vertical = iv;
        if let Some(m) = &app.panels.models.mesh {
            camera.frame(&m.bounds);
        }
        refresh = true;
    }
    app.panels.models.camera = camera;

    if refresh {
        ui.ctx().request_repaint();
    }
    if app.panels.models.loading.is_some() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
    }
    let gl = app.renderer();
    if let Ok(renderer) = gl.lock()
        && !renderer.has_mesh() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
        }

    asset_chrome::bottom_hint_bar(
        ui,
        "Drag: orbit  ·  Right/Middle-drag: pan  ·  Wheel: zoom  ·  Double-click: reset  ·  W: wireframe  ·  G: grid  ·  H: hands  ·  F: fit  ·  Space: play",
    );
}

fn show_catalog(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let Some(data) = app.data.as_deref() else { return };
    let total_models = data.models.items.len();
    let named_count = data.models.items.iter().filter(|m| m.display_name.is_some()).count();
    let gltf_count = data.models.items.iter().filter(|m| m.has_gltf).count();
    let total_bytes = data.models.total_bytes;

    // Ordered category breakdown with item counts & total OBJ bytes per category
    let mut cat_stats: Vec<(String, usize, u64)> = Vec::new();
    for g in CATEGORY_ORDER {
        let mut count = 0usize;
        let mut bytes = 0u64;
        for m in data.models.items.iter().filter(|m| m.category == *g) {
            count += 1;
            bytes += m.size;
        }
        if count > 0 {
            cat_stats.push(((*g).to_string(), count, bytes));
        }
    }
    for (cat_name, _) in data.models.categories() {
        if !cat_stats.iter().any(|(c, _, _)| c == cat_name) {
            let mut count = 0usize;
            let mut bytes = 0u64;
            for m in data.models.items.iter().filter(|m| &m.category == cat_name) {
                count += 1;
                bytes += m.size;
            }
            if count > 0 {
                cat_stats.push((cat_name.clone(), count, bytes));
            }
        }
    }

    let p = &mut app.panels.models;
    let body_h = (ui.available_height() - 24.0).max(160.0);
    let mut clicked: Option<usize> = None;
    let mut open_vp: Option<usize> = None;
    let mut toggle_sort: Option<SortKey> = None;

    ui.allocate_ui(Vec2::new(ui.available_width(), body_h), |ui| {
        egui::Frame::new()
            .fill(theme::BG)
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                // Summary & category breakdown strip
                asset_chrome::category_card_frame().show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("Model Catalog").size(13.0).strong().color(theme::TEXT));
                        asset_chrome::pill_badge(
                            ui,
                            &format!("{} total", human_count(total_models)),
                            theme::ACCENT,
                        );
                        asset_chrome::pill_badge(
                            ui,
                            &format!("{} named", human_count(named_count)),
                            Color32::from_rgb(108, 178, 245),
                        );
                        asset_chrome::pill_badge(
                            ui,
                            &format!("{} glTF", human_count(gltf_count)),
                            Color32::from_rgb(94, 201, 138),
                        );
                        asset_chrome::pill_badge(ui, &human_size(total_bytes), theme::TEXT_DIM);

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(theme::faint_label(format!(
                                "Showing {} / {}",
                                human_count(p.list.len()),
                                human_count(total_models)
                            )));
                        });
                    });
                    ui.add_space(5.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                        if asset_chrome::category_chip(
                            ui,
                            &format!("All: {} · {}", human_count(total_models), human_size(total_bytes)),
                            theme::ACCENT,
                            p.category.is_none(),
                        )
                        .clicked()
                        {
                            p.category = None;
                            p.dirty = true;
                        }
                        for (cat, count, bytes) in &cat_stats {
                            let active = p.category.as_deref() == Some(cat.as_str());
                            let (_, col) = category_style(cat);
                            let lbl = format!("{cat}: {} · {}", human_count(*count), human_size(*bytes));
                            if asset_chrome::category_chip(ui, &lbl, col, active).clicked() {
                                p.category = if active { None } else { Some(cat.clone()) };
                                p.dirty = true;
                            }
                        }
                    });
                });

                ui.add_space(8.0);

                let sort = p.sort;
                let sort_desc = p.sort_desc;
                let selected = p.selected;
                let list = &p.list;
                let mut nav_row = p.catalog_nav_row.take();
                if !LIST_DOCK.shown()
                    && let Some((item, r)) = crate::ui::list_nav(ui.ctx(), list, selected.as_ref()) {
                        clicked = Some(item);
                        nav_row = Some(r);
                    }

                use crate::ui::TableNav;
                use egui_extras::{Column, TableBuilder};
                TableBuilder::new(ui)
                    .id_salt("models_catalog_table")
                    .nav_scroll(nav_row)
                    .striped(true)
                    .sense(egui::Sense::click())
                    .auto_shrink([false, false])
                    .column(Column::initial(118.0).at_least(90.0))
                    .column(Column::initial(200.0).at_least(120.0))
                    .column(Column::initial(150.0).at_least(100.0))
                    .column(Column::exact(84.0))
                    .column(Column::exact(118.0))
                    .column(Column::remainder().at_least(140.0))
                    .header(24.0, |mut header| {
                        let headers = [
                            ("Category", Some(SortKey::Category)),
                            ("Name", Some(SortKey::Name)),
                            ("Model ID", Some(SortKey::Name)),
                            ("OBJ Size", Some(SortKey::Size)),
                            ("Sidecars", None),
                            ("Directory", None),
                        ];
                        for (title, key) in headers {
                            header.col(|ui| {
                                if let Some(k) = key {
                                    let arrow = if sort == k {
                                        if sort_desc { " v" } else { " ^" }
                                    } else {
                                        ""
                                    };
                                    let lbl = egui::RichText::new(format!("{title}{arrow}"))
                                        .size(11.5)
                                        .strong()
                                        .color(if sort == k { theme::ACCENT } else { theme::TEXT_DIM });
                                    if ui.add(egui::Button::new(lbl).frame(false)).clicked() {
                                        toggle_sort = Some(k);
                                    }
                                } else {
                                    ui.label(
                                        egui::RichText::new(title)
                                            .size(11.5)
                                            .strong()
                                            .color(theme::TEXT_DIM),
                                    );
                                }
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(24.0, list.len(), |mut row| {
                            let idx = list[row.index()];
                            let Some(m) = data.models.items.get(idx) else { return };
                            row.set_selected(selected == Some(idx));

                            row.col(|ui| {
                                let (_, col) = category_style(&m.category);
                                asset_chrome::pill_badge(ui, &m.category, col);
                            });
                            row.col(|ui| {
                                if let Some(title) = &m.display_name {
                                    ui.add(egui::Label::new(egui::RichText::new(title).size(12.0).color(theme::TEXT)).truncate());
                                } else {
                                    ui.label(theme::faint_label("-"));
                                }
                            });
                            row.col(|ui| {
                                ui.add(egui::Label::new(theme::mono(&m.name)).truncate());
                            });
                            row.col(|ui| {
                                ui.label(theme::dim_label(human_size(m.size)));
                            });
                            row.col(|ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    if m.has_mtl {
                                        asset_chrome::pill_badge(ui, "mtl", theme::TEXT_DIM);
                                    }
                                    if m.has_gltf {
                                        asset_chrome::pill_badge(ui, "glTF", Color32::from_rgb(94, 201, 138));
                                    }
                                    if m.has_bin {
                                        asset_chrome::pill_badge(ui, "bin", theme::INFO);
                                    }
                                    if !m.has_mtl && !m.has_gltf && !m.has_bin {
                                        ui.label(theme::faint_label("-"));
                                    }
                                });
                            });
                            row.col(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&m.rel_dir)
                                            .monospace()
                                            .size(10.5)
                                            .color(theme::TEXT_FAINT),
                                    )
                                    .truncate(),
                                );
                            });

                            let resp = row.response();
                            if resp.double_clicked() {
                                open_vp = Some(idx);
                            } else if resp.clicked() {
                                clicked = Some(idx);
                            }
                        });
                    });
            });
    });

    if let Some(k) = toggle_sort {
        if p.sort == k {
            p.sort_desc = !p.sort_desc;
        } else {
            p.sort = k;
            p.sort_desc = false;
        }
        p.dirty = true;
    }

    if let Some(idx) = open_vp.or(clicked) {
        if let Some(m) = data.models.items.get(idx) {
            let path = m.obj.clone();
            p.stats = format!("Loading {}…", m.name);
            p.start_load(&app.pool, idx, &path);
        }
        if open_vp.is_some() {
            p.tab = Tab::Viewport;
        }
    }

    asset_chrome::bottom_hint_bar(
        ui,
        "Click row to inspect  ·  Double-click row to open in 3D Viewport  ·  Click column headers to sort",
    );
}
