//! 3D scene animations (material UV scroll/rotate/scale, material color/alpha pulse,
//! mesh visibility, and embedded skeletal animations) for 3D maps (`3d/bg/*.bch`)
//! and placed 3D props/gimmicks (`3d/model/*.bch`).
//!
//! Extracted on demand via `SpicaRef sceneanim <file.bch> <out.json>` and cached
//! under `build/scene_anim_cache/`. Embedded skeletal animations reuse `SpicaRef rig`
//! (`data/rig.rs` + `build/rig_cache/`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use crate::data::rig::{Rig, Skin};
use crate::render::gpu::MatAnimOverride;
use crate::render::mesh::Mesh;
use crate::ui::panels::model_anim;

const CACHE_VERSION: u32 = 1;
/// The 3DS game plays BCH animations at 30 frames per second.
pub const FPS: f64 = 30.0;
const MAX_LOADING: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Interp {
    Step,
    Linear,
    Hermite,
}

#[derive(Clone, Debug)]
struct Curve {
    interp: Interp,
    /// [frame, value, in_slope, out_slope]
    keys: Vec<[f32; 4]>,
}

impl Curve {
    fn parse(v: &serde_json::Value) -> Option<Self> {
        let obj = v.as_object()?;
        let keys: Vec<[f32; 4]> = obj
            .get("keys")?
            .as_array()?
            .iter()
            .filter_map(|k| {
                let a = k.as_array()?;
                Some([
                    a.first()?.as_f64()? as f32,
                    a.get(1)?.as_f64()? as f32,
                    a.get(2).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
                    a.get(3).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
                ])
            })
            .collect();
        if keys.is_empty() {
            return None;
        }
        let interp = match obj.get("interp").and_then(|s| s.as_str()).unwrap_or("Linear") {
            "Step" => Interp::Step,
            "Hermite" => Interp::Hermite,
            _ => Interp::Linear,
        };
        Some(Self { interp, keys })
    }

    fn sample(&self, frame: f32) -> f32 {
        let first = self.keys[0];
        if self.keys.len() == 1 || frame <= first[0] {
            return first[1];
        }
        let last = *self.keys.last().unwrap();
        if frame >= last[0] {
            return last[1];
        }
        let idx = self.keys.partition_point(|k| k[0] <= frame).saturating_sub(1);
        let k0 = self.keys[idx];
        let k1 = self.keys[idx + 1];
        let dt = k1[0] - k0[0];
        if dt <= 1e-6 {
            return k0[1];
        }
        let s = (frame - k0[0]) / dt;
        match self.interp {
            Interp::Step => k0[1],
            Interp::Linear => k0[1] + (k1[1] - k0[1]) * s,
            Interp::Hermite => {
                let s2 = s * s;
                let s3 = s2 * s;
                let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
                let h10 = s3 - 2.0 * s2 + s;
                let h01 = -2.0 * s3 + 3.0 * s2;
                let h11 = s3 - s2;
                h00 * k0[1] + h10 * dt * k0[3] + h01 * k1[1] + h11 * dt * k1[2]
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TcKind {
    Maya,
    Max3ds,
    SoftImage,
}

#[derive(Clone, Copy, Debug)]
struct TexCoordRest {
    kind: TcKind,
    scale: [f32; 2],
    rot: f32,
    trans: [f32; 2],
    inv_rest: [f32; 6],
}

impl Default for TexCoordRest {
    fn default() -> Self {
        Self {
            kind: TcKind::Maya,
            scale: [1.0, 1.0],
            rot: 0.0,
            trans: [0.0, 0.0],
            inv_rest: IDENTITY_2X3,
        }
    }
}

const IDENTITY_2X3: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// SPICA `TextureTransform.GetTransform`: returns `[m11, m21, m12, m22, m41, m42]`
/// so `u' = m11*u + m21*v + m41`, `v' = m12*u + m22*v + m42`.
fn uv_matrix(kind: TcKind, scale: [f32; 2], rot: f32, trans: [f32; 2]) -> [f32; 6] {
    let (sx, sy) = (scale[0], scale[1]);
    let (tx, ty) = (trans[0], trans[1]);
    let (ca, sa) = (rot.cos(), rot.sin());
    let (m41, m42) = match kind {
        TcKind::SoftImage => (sx * (-ca * tx - sa * ty), sy * (sa * tx - ca * ty)),
        TcKind::Max3ds => (
            sx * ca * (-tx - 0.5) - sx * sa * (ty - 0.5) + 0.5,
            sy * sa * (-tx - 0.5) + sy * ca * (ty - 0.5) + 0.5,
        ),
        TcKind::Maya => (
            sx * ((0.5 * sa - 0.5 * ca) + 0.5 - tx),
            sy * ((0.5 * -sa - 0.5 * ca) + 0.5 - ty),
        ),
    };
    [sx * ca, sx * -sa, sy * sa, sy * ca, m41, m42]
}

fn invert_2x3(m: [f32; 6]) -> [f32; 6] {
    let [m11, m21, m12, m22, m41, m42] = m;
    let det = m11 * m22 - m21 * m12;
    if det.abs() < 1e-8 {
        return IDENTITY_2X3;
    }
    let id = 1.0 / det;
    let i11 = m22 * id;
    let i21 = -m21 * id;
    let i12 = -m12 * id;
    let i22 = m11 * id;
    let i41 = -(i11 * m41 + i21 * m42);
    let i42 = -(i12 * m41 + i22 * m42);
    [i11, i21, i12, i22, i41, i42]
}

fn mul_2x3(a: [f32; 6], b: [f32; 6]) -> [f32; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[0] * b[4] + a[1] * b[5] + a[4],
        a[2] * b[4] + a[3] * b[5] + a[5],
    ]
}

#[derive(Clone, Debug)]
struct MatRest {
    tex0: String,
    tc0: TexCoordRest,
    tc1: TexCoordRest,
    diffuse: [f32; 4],
    const0: [f32; 4],
}

#[derive(Clone, Debug)]
enum MatTrackKind {
    Tc0Trans(Option<Curve>, Option<Curve>),
    Tc0Rot(Curve),
    Tc0Scale(Option<Curve>, Option<Curve>),
    Tc1Trans(Option<Curve>, Option<Curve>),
    Tc1Rot(Curve),
    Tc1Scale(Option<Curve>, Option<Curve>),
    Diffuse([Option<Curve>; 4]),
    Const0([Option<Curve>; 4]),
    Ambient([Option<Curve>; 4]),
    Emission([Option<Curve>; 4]),
}

#[derive(Clone, Debug)]
struct MatTrack {
    material: String,
    kind: MatTrackKind,
}

#[derive(Clone, Debug)]
struct MatAnimClip {
    frames: f32,
    tracks: Vec<MatTrack>,
}

#[derive(Clone, Debug)]
struct VisTrack {
    node: String,
    values: Vec<bool>,
}

#[derive(Clone, Debug)]
struct VisAnimClip {
    frames: f32,
    tracks: Vec<VisTrack>,
}

#[derive(Clone, Debug)]
pub struct SceneAnim {
    pub has_skeletal: bool,
    /// (node, tex0, material_name) bindings from the BCH
    nodes: Vec<(String, String, String)>,
    materials: HashMap<String, MatRest>,
    mat_clips: Vec<MatAnimClip>,
    vis_clip: Option<VisAnimClip>,
}

fn parse_tc(v: &serde_json::Value) -> TexCoordRest {
    let kind = match v.get("type").and_then(|s| s.as_str()).unwrap_or("DccMaya") {
        "Dcc3dsMax" => TcKind::Max3ds,
        "DccSoftImage" => TcKind::SoftImage,
        _ => TcKind::Maya,
    };
    let arr2 = |k: &str, def: [f32; 2]| -> [f32; 2] {
        v.get(k)
            .and_then(|a| a.as_array())
            .and_then(|a| Some([a.first()?.as_f64()? as f32, a.get(1)?.as_f64()? as f32]))
            .unwrap_or(def)
    };
    let scale = arr2("scale", [1.0, 1.0]);
    let rot = v.get("rot").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
    let trans = arr2("trans", [0.0, 0.0]);
    let inv_rest = invert_2x3(uv_matrix(kind, scale, rot, trans));
    TexCoordRest { kind, scale, rot, trans, inv_rest }
}

fn parse_rgba4(v: Option<&serde_json::Value>) -> [f32; 4] {
    let Some(a) = v.and_then(|x| x.as_array()) else {
        return [1.0, 1.0, 1.0, 1.0];
    };
    [
        a.first().and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
        a.get(1).and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
        a.get(2).and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
        a.get(3).and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
    ]
}

fn parse_rgba_curves(e: &serde_json::Value) -> Option<[Option<Curve>; 4]> {
    let arr = e.get("rgba")?.as_array()?;
    let c = [
        arr.first().and_then(Curve::parse),
        arr.get(1).and_then(Curve::parse),
        arr.get(2).and_then(Curve::parse),
        arr.get(3).and_then(Curve::parse),
    ];
    if c.iter().any(|x| x.is_some()) { Some(c) } else { None }
}

fn parse_xy_curves(e: &serde_json::Value) -> Option<(Option<Curve>, Option<Curve>)> {
    let arr = e.get("xy")?.as_array()?;
    let x = arr.first().and_then(Curve::parse);
    let y = arr.get(1).and_then(Curve::parse);
    if x.is_some() || y.is_some() { Some((x, y)) } else { None }
}

impl SceneAnim {
    pub fn parse_json(text: &str) -> Result<Self, String> {
        let root: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let has_skeletal = root.get("has_skeletal").and_then(|b| b.as_bool()).unwrap_or(false);
        let nodes = root
            .get("nodes")
            .and_then(|a| a.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|row| {
                        let r = row.as_array()?;
                        Some((
                            r.first()?.as_str()?.to_string(),
                            r.get(1)?.as_str()?.to_string(),
                            r.get(2)?.as_str()?.to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();

        let mut materials = HashMap::new();
        if let Some(obj) = root.get("materials").and_then(|m| m.as_object()) {
            for (name, mv) in obj {
                materials.insert(
                    name.clone(),
                    MatRest {
                        tex0: mv.get("tex0").and_then(|s| s.as_str()).unwrap_or("").to_string(),
                        tc0: mv.get("tc0").map(parse_tc).unwrap_or_default(),
                        tc1: mv.get("tc1").map(parse_tc).unwrap_or_default(),
                        diffuse: parse_rgba4(mv.get("diffuse")),
                        const0: parse_rgba4(mv.get("const0")),
                    },
                );
            }
        }

        let mat_clips: Vec<MatAnimClip> = root
            .get("material_anims")
            .and_then(|a| a.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|clip| {
                        let frames = clip.get("frames").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                        let mut tracks = Vec::new();
                        for e in clip.get("elements").and_then(|x| x.as_array())? {
                            let Some(mat) = e.get("target_name").and_then(|s| s.as_str()) else { continue };
                            let Some(target) = e.get("target").and_then(|s| s.as_str()) else { continue };
                            let kind = match target {
                                "MaterialTexCoord0Trans" => parse_xy_curves(e).map(|(x, y)| MatTrackKind::Tc0Trans(x, y)),
                                "MaterialTexCoord0Rot" => e.get("value").and_then(Curve::parse).map(MatTrackKind::Tc0Rot),
                                "MaterialTexCoord0Scale" => parse_xy_curves(e).map(|(x, y)| MatTrackKind::Tc0Scale(x, y)),
                                "MaterialTexCoord1Trans" => parse_xy_curves(e).map(|(x, y)| MatTrackKind::Tc1Trans(x, y)),
                                "MaterialTexCoord1Rot" => e.get("value").and_then(Curve::parse).map(MatTrackKind::Tc1Rot),
                                "MaterialTexCoord1Scale" => parse_xy_curves(e).map(|(x, y)| MatTrackKind::Tc1Scale(x, y)),
                                "MaterialDiffuse" => parse_rgba_curves(e).map(MatTrackKind::Diffuse),
                                "MaterialConstant0" => parse_rgba_curves(e).map(MatTrackKind::Const0),
                                "MaterialAmbient" => parse_rgba_curves(e).map(MatTrackKind::Ambient),
                                "MaterialEmission" => parse_rgba_curves(e).map(MatTrackKind::Emission),
                                _ => None,
                            };
                            if let Some(kind) = kind {
                                tracks.push(MatTrack { material: mat.to_string(), kind });
                            }
                        }
                        if tracks.is_empty() { None } else { Some(MatAnimClip { frames, tracks }) }
                    })
                    .collect()
            })
            .unwrap_or_default();

        let vis_clip = root
            .get("visibility_anims")
            .and_then(|a| a.as_array())
            .and_then(|a| a.first())
            .and_then(|clip| {
                let frames = clip.get("frames").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                let mut tracks = Vec::new();
                for e in clip.get("elements").and_then(|x| x.as_array())? {
                    let Some(node) = e.get("target_name").and_then(|s| s.as_str()) else { continue };
                    let Some(vals) = e.get("values").and_then(|x| x.as_array()) else { continue };
                    let values: Vec<bool> = vals.iter().filter_map(|b| b.as_bool()).collect();
                    if !values.is_empty() {
                        tracks.push(VisTrack { node: node.to_string(), values });
                    }
                }
                if tracks.is_empty() { None } else { Some(VisAnimClip { frames, tracks }) }
            });

        Ok(Self { has_skeletal, nodes, materials, mat_clips, vis_clip })
    }

    pub fn is_animated(&self) -> bool {
        self.has_skeletal || !self.mat_clips.is_empty() || self.vis_clip.is_some()
    }

    /// Evaluates material overrides at `time_secs`, keyed by `(node, tex_stem)` (plus `("", tex_stem)` fallback).
    /// Plays all material animation clips in the BCH simultaneously (e.g. `x004_001a` has separate clips for
    /// the glowing altar rock lines and the scrolling sea of clouds).
    pub fn sample_materials(&self, time_secs: f64) -> Option<HashMap<(String, String), MatAnimOverride>> {
        if self.mat_clips.is_empty() {
            return None;
        }
        // Accumulate per-material animated state across all clips
        struct State {
            tc0_scale: [f32; 2],
            tc0_rot: f32,
            tc0_trans: [f32; 2],
            tc0_dirty: bool,
            tc1_scale: [f32; 2],
            tc1_rot: f32,
            tc1_trans: [f32; 2],
            tc1_dirty: bool,
            color: [f32; 4],
        }
        let mut by_mat: HashMap<&str, State> = HashMap::new();
        for clip in &self.mat_clips {
            let frame = if clip.frames > 0.0 {
                ((time_secs * FPS) % clip.frames as f64) as f32
            } else {
                0.0
            };
            for tr in &clip.tracks {
                let Some(rest) = self.materials.get(&tr.material) else { continue };
                let st = by_mat.entry(tr.material.as_str()).or_insert_with(|| State {
                    tc0_scale: rest.tc0.scale,
                    tc0_rot: rest.tc0.rot,
                    tc0_trans: rest.tc0.trans,
                    tc0_dirty: false,
                    tc1_scale: rest.tc1.scale,
                    tc1_rot: rest.tc1.rot,
                    tc1_trans: rest.tc1.trans,
                    tc1_dirty: false,
                    color: [1.0, 1.0, 1.0, 1.0],
                });
                match &tr.kind {
                    MatTrackKind::Tc0Trans(cx, cy) => {
                        if let Some(c) = cx { st.tc0_trans[0] = c.sample(frame); }
                        if let Some(c) = cy { st.tc0_trans[1] = c.sample(frame); }
                        st.tc0_dirty = true;
                    }
                    MatTrackKind::Tc0Rot(cr) => {
                        st.tc0_rot = cr.sample(frame);
                        st.tc0_dirty = true;
                    }
                    MatTrackKind::Tc0Scale(cx, cy) => {
                        if let Some(c) = cx { st.tc0_scale[0] = c.sample(frame); }
                        if let Some(c) = cy { st.tc0_scale[1] = c.sample(frame); }
                        st.tc0_dirty = true;
                    }
                    MatTrackKind::Tc1Trans(cx, cy) => {
                        if let Some(c) = cx { st.tc1_trans[0] = c.sample(frame); }
                        if let Some(c) = cy { st.tc1_trans[1] = c.sample(frame); }
                        st.tc1_dirty = true;
                    }
                    MatTrackKind::Tc1Rot(cr) => {
                        st.tc1_rot = cr.sample(frame);
                        st.tc1_dirty = true;
                    }
                    MatTrackKind::Tc1Scale(cx, cy) => {
                        if let Some(c) = cx { st.tc1_scale[0] = c.sample(frame); }
                        if let Some(c) = cy { st.tc1_scale[1] = c.sample(frame); }
                        st.tc1_dirty = true;
                    }
                    MatTrackKind::Diffuse(rgba) | MatTrackKind::Ambient(rgba) => {
                        for i in 0..4 {
                            if let Some(c) = &rgba[i] {
                                let v = c.sample(frame).clamp(0.0, 2.0);
                                let base = rest.diffuse[i];
                                st.color[i] *= if base > 0.01 { (v / base).clamp(0.0, 4.0) } else { v };
                            }
                        }
                    }
                    MatTrackKind::Const0(rgba) | MatTrackKind::Emission(rgba) => {
                        for i in 0..4 {
                            if let Some(c) = &rgba[i] {
                                let v = c.sample(frame).clamp(0.0, 2.0);
                                let base = rest.const0[i];
                                st.color[i] *= if base > 0.01 { (v / base).clamp(0.0, 4.0) } else { v };
                            }
                        }
                    }
                }
            }
        }
        if by_mat.is_empty() {
            return None;
        }
        // Compute final MatAnimOverride per animated material
        let mut mat_ov: HashMap<&str, MatAnimOverride> = HashMap::with_capacity(by_mat.len());
        for (mat_name, st) in by_mat {
            let rest = &self.materials[mat_name];
            let uv0 = if st.tc0_dirty {
                mul_2x3(uv_matrix(rest.tc0.kind, st.tc0_scale, st.tc0_rot, st.tc0_trans), rest.tc0.inv_rest)
            } else {
                IDENTITY_2X3
            };
            let uv1 = if st.tc1_dirty {
                mul_2x3(uv_matrix(rest.tc1.kind, st.tc1_scale, st.tc1_rot, st.tc1_trans), rest.tc1.inv_rest)
            } else {
                IDENTITY_2X3
            };
            mat_ov.insert(mat_name, MatAnimOverride { uv0, uv1, color: st.color });
        }
        // Map each (node, tex0) pair to its material override
        let mut out = HashMap::new();
        for (node, tex0, mat_name) in &self.nodes {
            if let Some(&ov) = mat_ov.get(mat_name.as_str()) {
                out.insert((node.clone(), tex0.clone()), ov);
                if !node.is_empty() {
                    out.entry((node.clone(), String::new())).or_insert(ov);
                }
            }
        }
        // Also register ("", tex0) fallback for materials where node was omitted in OBJ
        for (mat_name, ov) in mat_ov {
            let tex0 = &self.materials[mat_name].tex0;
            if !tex0.is_empty() {
                out.entry((String::new(), tex0.clone())).or_insert(ov);
            }
        }
        Some(out)
    }

    /// Evaluates visibility overrides at `time_secs`.
    pub fn sample_vis(&self, time_secs: f64) -> Option<HashMap<String, bool>> {
        let clip = self.vis_clip.as_ref()?;
        let frame = if clip.frames > 0.0 {
            ((time_secs * FPS) % clip.frames as f64) as usize
        } else {
            0
        };
        let mut out = HashMap::with_capacity(clip.tracks.len());
        for tr in &clip.tracks {
            let idx = frame.min(tr.values.len().saturating_sub(1));
            out.insert(tr.node.clone(), tr.values[idx]);
        }
        Some(out)
    }
}

fn cache_file(root: &Path, bch: &Path) -> PathBuf {
    let rel = bch.strip_prefix(root).unwrap_or(bch).to_string_lossy();
    let tag: String = rel
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect();
    root.join("build")
        .join("scene_anim_cache")
        .join(format!("{tag}__v{CACHE_VERSION}.json"))
}

fn cache_fresh(cache: &Path, bch: &Path) -> bool {
    let Ok(cm) = std::fs::metadata(cache).and_then(|m| m.modified()) else { return false };
    let Ok(bm) = std::fs::metadata(bch).and_then(|m| m.modified()) else { return false };
    cm >= bm
}

/// Loads (or extracts + caches) the `SceneAnim` for one BCH. Blocking: call from worker pool.
pub fn load_scene_anim(root: &Path, bch: &Path) -> Result<SceneAnim, String> {
    let out = cache_file(root, bch);
    if !cache_fresh(&out, bch) {
        let exe = dqxi_formats::anim_compat::spica_exe(root);
        if !exe.is_file() {
            return Err("SpicaRef.exe not built".to_string());
        }
        if let Some(dir) = out.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = out.with_extension("tmp");
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg("sceneanim").arg(bch).arg(&tmp);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let output = cmd.output().map_err(|e| format!("SpicaRef sceneanim failed: {e}"))?;
        if !output.status.success() || !tmp.is_file() {
            let _ = std::fs::remove_file(&tmp);
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
        std::fs::rename(&tmp, &out).map_err(|e| e.to_string())?;
    }
    let text = std::fs::read_to_string(&out).map_err(|e| e.to_string())?;
    SceneAnim::parse_json(&text)
}

enum AnimState {
    Loading,
    Ready(Arc<SceneAnim>),
    Failed,
}

enum RigState {
    Loading,
    Ready(Arc<Rig>),
    Failed,
}

struct Posed {
    frame: i64,
    serial: u64,
    vertices: Arc<Vec<f32>>,
    vis: HashMap<String, bool>,
}

/// Async cache & per-frame evaluator for 3D map and placed-prop animations.
pub struct SceneAnims {
    pub enabled: bool,
    anims: HashMap<PathBuf, AnimState>,
    tx: Sender<(PathBuf, Result<SceneAnim, String>)>,
    rx: Receiver<(PathBuf, Result<SceneAnim, String>)>,
    rigs: HashMap<PathBuf, RigState>,
    rig_tx: Sender<(PathBuf, Result<Rig, String>)>,
    rig_rx: Receiver<(PathBuf, Result<Rig, String>)>,
    /// mesh_key -> skin binding
    skins: HashMap<String, Skin>,
    posed: HashMap<String, Posed>,
    serial: u64,
}

impl Default for SceneAnims {
    fn default() -> Self {
        let (tx, rx) = channel();
        let (rig_tx, rig_rx) = channel();
        Self {
            enabled: true,
            anims: HashMap::new(),
            tx,
            rx,
            rigs: HashMap::new(),
            rig_tx,
            rig_rx,
            skins: HashMap::new(),
            posed: HashMap::new(),
            serial: 0,
        }
    }
}

pub struct SceneAnimSample {
    pub mats: Option<HashMap<(String, String), MatAnimOverride>>,
    pub vis: Option<HashMap<String, bool>>,
    pub posed: Option<(u64, Arc<Vec<f32>>)>,
}

impl SceneAnims {
    pub fn poll(&mut self) {
        while let Ok((bch, res)) = self.rx.try_recv() {
            let state = match res {
                Ok(a) => AnimState::Ready(Arc::new(a)),
                Err(_) => AnimState::Failed,
            };
            self.anims.insert(bch, state);
        }
        while let Ok((bch, res)) = self.rig_rx.try_recv() {
            let state = match res {
                Ok(r) => RigState::Ready(Arc::new(r)),
                Err(_) => RigState::Failed,
            };
            self.rigs.insert(bch, state);
        }
    }

    pub fn loading(&self) -> bool {
        self.anims.values().any(|s| matches!(s, AnimState::Loading))
            || self.rigs.values().any(|s| matches!(s, RigState::Loading))
    }

    pub fn clear_skin(&mut self, mesh_key: &str) {
        self.skins.remove(mesh_key);
        self.posed.remove(mesh_key);
    }

    /// Evaluates material, visibility, and (if present) embedded skeletal animation for `bch` at `time_secs`.
    /// When `looping_skel_only` is true (placed props/gimmicks), non-looping action clips like door/chest
    /// open/close are skipped so they stay in their closed rest pose.
    pub fn sample(
        &mut self,
        root: &Path,
        pool: &crate::utils::Pool,
        mesh_key: &str,
        bch: &Path,
        mesh: &Mesh,
        time_secs: f64,
        looping_skel_only: bool,
    ) -> Option<SceneAnimSample> {
        if !self.enabled {
            return None;
        }
        let anim = match self.anims.get(bch) {
            Some(AnimState::Ready(a)) => a.clone(),
            Some(AnimState::Loading | AnimState::Failed) => return None,
            None => {
                // checked once per file, not every frame for every placed model
                if !bch.is_file() {
                    self.anims.insert(bch.to_path_buf(), AnimState::Failed);
                    return None;
                }
                let busy = self.anims.values().filter(|s| matches!(s, AnimState::Loading)).count();
                if busy < MAX_LOADING {
                    let bch_buf = bch.to_path_buf();
                    self.anims.insert(bch_buf.clone(), AnimState::Loading);
                    let root = root.to_path_buf();
                    let tx = self.tx.clone();
                    pool.submit(move || {
                        let res = load_scene_anim(&root, &bch_buf);
                        let _ = tx.send((bch_buf, res));
                    });
                }
                return None;
            }
        };
        if !anim.is_animated() {
            return None;
        }
        let mats = anim.sample_materials(time_secs);
        let mut vis = anim.sample_vis(time_secs);
        let mut posed = None;

        if anim.has_skeletal {
            let rig = match self.rigs.get(bch) {
                Some(RigState::Ready(r)) => Some(r.clone()),
                Some(RigState::Loading | RigState::Failed) => None,
                None => {
                    let busy = self.rigs.values().filter(|s| matches!(s, RigState::Loading)).count();
                    if busy < MAX_LOADING {
                        let bch_buf = bch.to_path_buf();
                        self.rigs.insert(bch_buf.clone(), RigState::Loading);
                        let root = root.to_path_buf();
                        let tx = self.rig_tx.clone();
                        let stem = bch_buf
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("scene")
                            .to_string();
                        pool.submit(move || {
                            let res = model_anim::load_rig(&root, &stem, &stem, &bch_buf, &bch_buf);
                            let _ = tx.send((bch_buf, res));
                        });
                    }
                    None
                }
            };
            if let Some(rig) = rig
                && let Some(anim_idx) = rig
                    .animations
                    .iter()
                    .position(|a| a.looping)
                    .or_else(|| (!looping_skel_only && !rig.animations.is_empty()).then_some(0))
            {
                let a = &rig.animations[anim_idx];
                let frame_f = if a.frames > 0.0 {
                    ((time_secs * FPS) % a.frames as f64) as f32
                } else {
                    0.0
                };
                let frame_i = frame_f.floor() as i64;
                let reuse = self.posed.get(mesh_key).is_some_and(|p| p.frame == frame_i);
                if !reuse {
                    let skin = self.skins.entry(mesh_key.to_string()).or_insert_with(|| rig.bind_to(&mesh.vertices));
                    let mats = rig.skin_matrices(Some(anim_idx), frame_f);
                    let verts = skin.pose(&rig, &mats);
                    let rig_vis = rig.vis_overrides(Some(anim_idx), frame_f);
                    self.serial += 1;
                    self.posed.insert(
                        mesh_key.to_string(),
                        Posed { frame: frame_i, serial: self.serial, vertices: Arc::new(verts), vis: rig_vis },
                    );
                }
                if let Some(p) = self.posed.get(mesh_key) {
                    posed = Some((p.serial, p.vertices.clone()));
                    if !p.vis.is_empty() {
                        let map = vis.get_or_insert_with(HashMap::new);
                        for (k, &v) in &p.vis {
                            map.insert(k.clone(), v);
                        }
                    }
                }
            }
        }

        if mats.is_none() && vis.is_none() && posed.is_none() {
            None
        } else {
            Some(SceneAnimSample { mats, vis, posed })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uv_delta_is_identity_at_rest_and_translates_cleanly() {
        let rest = uv_matrix(TcKind::Maya, [2.0, 3.0], 0.3, [0.25, -0.5]);
        let inv = invert_2x3(rest);
        let id = mul_2x3(rest, inv);
        for (got, want) in id.iter().zip(IDENTITY_2X3.iter()) {
            assert!((got - want).abs() < 1e-5, "got {id:?}");
        }
        // Pure Maya translation: m41 = -tx, m42 = -ty
        let shifted = uv_matrix(TcKind::Maya, [1.0, 1.0], 0.0, [0.4, 0.25]);
        assert!((shifted[4] + 0.4).abs() < 1e-5);
        assert!((shifted[5] + 0.25).abs() < 1e-5);
    }

    #[test]
    fn curve_evaluates_step_linear_and_hermite() {
        let lin = Curve { interp: Interp::Linear, keys: vec![[0.0, 0.0, 0.0, 0.0], [10.0, 1.0, 0.0, 0.0]] };
        assert!((lin.sample(5.0) - 0.5).abs() < 1e-5);
        let stp = Curve { interp: Interp::Step, keys: vec![[0.0, 0.2, 0.0, 0.0], [10.0, 0.8, 0.0, 0.0]] };
        assert!((stp.sample(9.9) - 0.2).abs() < 1e-5);
        let herm = Curve { interp: Interp::Hermite, keys: vec![[0.0, 0.0, 0.1, 0.1], [10.0, 1.0, 0.1, 0.1]] };
        assert!((herm.sample(5.0) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn parses_altar_of_eden_style_sceneanim() {
        let json = r#"{
            "has_skeletal": false,
            "has_visibility": false,
            "nodes": [["ston_red_glow_01", "cr_p107_grow", "cr_p107_grow_mat"]],
            "materials": {
                "cr_p107_grow_mat": {
                    "tex0": "cr_p107_grow",
                    "tc0": {"type": "DccMaya", "scale": [1, 1], "rot": 0, "trans": [0, 0]},
                    "tc1": {"type": "DccMaya", "scale": [1, 1], "rot": 0, "trans": [0, 0]},
                    "diffuse": [1, 1, 1, 1],
                    "const0": [1, 1, 1, 1]
                }
            },
            "material_anims": [{
                "name": "p007_002a_01",
                "frames": 100,
                "looping": true,
                "elements": [{
                    "target_name": "cr_p107_grow_mat",
                    "target": "MaterialTexCoord0Trans",
                    "kind": "vector2",
                    "xy": [
                        {"interp": "Linear", "keys": [[0, 0, 0, 0], [100, 1, 0, 0]]},
                        null
                    ]
                }]
            }],
            "visibility_anims": []
        }"#;
        let sa = SceneAnim::parse_json(json).unwrap();
        assert!(sa.is_animated());
        // At t = 1.0s (frame 30 of 100), tx = 0.3 -> Maya m41 = -0.3
        let ov = sa.sample_materials(1.0).unwrap();
        let m = ov.get(&("ston_red_glow_01".into(), "cr_p107_grow".into())).unwrap();
        assert!((m.uv0[4] + 0.3).abs() < 1e-4, "uv0={:?}", m.uv0);
    }
}
