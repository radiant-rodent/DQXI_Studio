//! Skeletons, skin weights and skeletal animations of BCH models: what the .NET helper `tools/spica_ref` did
//! (Compat.cs `Pose` / `Compat.MakePlan` / `Compat.Evaluate`, Program.cs `rig` and `sceneanim`), so the program needs
//! no .NET runtime. Reads through the `spica` object model.
//!
//! DQXI motions are authored on a reduced skeleton: an animated bone's transform is relative to its nearest
//! *animated* ancestor, and bones without a track in between (shoulders, clavicles, thighs, extra spine segments) are
//! posed by the engine like aim constraints: they keep their rest offset from their parent and rotate so their
//! animated children land where the motion puts them (the bone lengths match exactly).

use std::collections::{HashMap, HashSet};

use serde_json::{json, Map, Value};

use crate::h3d::dotnet_f32;
use crate::spica::edit::dict_items;
use crate::spica::graph::{Ext, Graph, Id, KeyFrame, Seq, V};
use crate::spica::pica::F24;
use crate::spica::schema::Cls;
use crate::spica::text;

type R<T> = Result<T, String>;
pub type V3 = [f32; 3];
pub type Quat = [f32; 4];
/// Row-vector 4x3 matrix: three rows of rotation / scale, then the translation.
pub type M43 = [f32; 12];

pub const IDENTITY: M43 = [1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.];

// ------------------------------------------------------------------------------------------------ maths

pub fn add(a: V3, b: V3) -> V3 { [a[0] + b[0], a[1] + b[1], a[2] + b[2]] }
pub fn sub(a: V3, b: V3) -> V3 { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
pub fn mulf(a: V3, k: f32) -> V3 { [a[0] * k, a[1] * k, a[2] * k] }
pub fn dot(a: V3, b: V3) -> f32 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
pub fn cross(a: V3, b: V3) -> V3 { [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]] }
pub fn len(a: V3) -> f32 { dot(a, a).sqrt() }
pub fn norm(a: V3) -> V3 { mulf(a, 1.0 / len(a)) }
pub fn dist(a: V3, b: V3) -> f32 { len(sub(a, b)) }

/// `a` then `b` (row vectors: p * a * b)
pub fn mul(a: &M43, b: &M43) -> M43 {
    let mut o = [0.0; 12];
    for r in 0..4 {
        for c in 0..3 {
            o[r * 3 + c] = a[r * 3] * b[c] + a[r * 3 + 1] * b[3 + c] + a[r * 3 + 2] * b[6 + c];
        }
    }
    for c in 0..3 {
        o[9 + c] += b[9 + c];
    }
    o
}

/// Turns and moves without squashing: every length stays between about half and double.
pub fn nearly_rigid(m: &M43) -> bool {
    let (x, y, z) = (row(m, 0), row(m, 1), row(m, 2));
    [x, y, z].iter().all(|r| (0.36..=3.0).contains(&dot(*r, *r))) && [(x, y), (y, z), (x, z)].iter().all(|(a, b)| dot(*a, *b).abs() < 0.05)
}

/// NaN everywhere when the matrix has no inverse (like Matrix4x4.Invert)
pub fn invert(m: &M43) -> M43 {
    let d: [f64; 12] = m.map(f64::from);
    let c = |a: usize, b: usize, e: usize, f: usize| d[a] * d[b] - d[e] * d[f];
    let (c0, c1, c2) = (c(4, 8, 5, 7), c(5, 6, 3, 8), c(3, 7, 4, 6));
    let det = d[0] * c0 + d[1] * c1 + d[2] * c2;
    if det == 0.0 || !det.is_finite() {
        return [f32::NAN; 12];
    }
    let k = 1.0 / det;
    let r = [
        c0 * k, c(2, 7, 1, 8) * k, c(1, 5, 2, 4) * k,
        c1 * k, c(0, 8, 2, 6) * k, c(2, 3, 0, 5) * k,
        c2 * k, c(1, 6, 0, 7) * k, c(0, 4, 1, 3) * k,
    ];
    let mut o = [0f32; 12];
    for i in 0..9 {
        o[i] = r[i] as f32;
    }
    for i in 0..3 {
        o[9 + i] = -(d[9] * r[i] + d[10] * r[3 + i] + d[11] * r[6 + i]) as f32;
    }
    o
}

pub fn origin(m: &M43) -> V3 { [m[9], m[10], m[11]] }
fn row(m: &M43, i: usize) -> V3 { [m[i * 3], m[i * 3 + 1], m[i * 3 + 2]] }
/// a direction through the matrix (no translation)
pub fn turn(v: V3, m: &M43) -> V3 {
    [
        v[0] * m[0] + v[1] * m[3] + v[2] * m[6],
        v[0] * m[1] + v[1] * m[4] + v[2] * m[7],
        v[0] * m[2] + v[1] * m[5] + v[2] * m[8],
    ]
}
pub fn point(v: V3, m: &M43) -> V3 { add(turn(v, m), origin(m)) }

/// scale, then the XYZ rotation (M = Rx * Ry * Rz), then the translation
pub fn euler(s: V3, r: V3, t: V3) -> M43 {
    let ((sx, cx), (sy, cy), (sz, cz)) = (r[0].sin_cos(), r[1].sin_cos(), r[2].sin_cos());
    [
        s[0] * (cy * cz), s[0] * (cy * sz), s[0] * -sy,
        s[1] * (sx * sy * cz - cx * sz), s[1] * (sx * sy * sz + cx * cz), s[1] * (sx * cy),
        s[2] * (cx * sy * cz + sx * sz), s[2] * (cx * sy * sz - sx * cz), s[2] * (cx * cy),
        t[0], t[1], t[2],
    ]
}

/// the inverse of [`euler`]
fn decompose(m: &M43) -> (V3, V3, V3) {
    let sc = [len(row(m, 0)), len(row(m, 1)), len(row(m, 2))];
    let r0 = mulf(row(m, 0), 1.0 / sc[0]);
    let r1 = mulf(row(m, 1), 1.0 / sc[1]);
    let r2 = mulf(row(m, 2), 1.0 / sc[2]);
    let y = (-r0[2]).clamp(-1.0, 1.0).asin();
    let (x, z) = if r0[2].abs() < 0.9999 { (r1[2].atan2(r2[2]), r0[1].atan2(r0[0])) } else { ((-r2[1]).atan2(r1[1]), 0.0) };
    (sc, [x, y, z], origin(m))
}

fn quat_norm(q: Quat) -> Quat {
    let l = 1.0 / (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    q.map(|x| x * l)
}
/// `a` first, then `b`
fn quat_then(a: Quat, b: Quat) -> Quat {
    let (av, bv) = ([a[0], a[1], a[2]], [b[0], b[1], b[2]]);
    let c = cross(bv, av);
    [
        b[0] * a[3] + a[0] * b[3] + c[0],
        b[1] * a[3] + a[1] * b[3] + c[1],
        b[2] * a[3] + a[2] * b[3] + c[2],
        b[3] * a[3] - dot(av, bv),
    ]
}
fn quat_axis(axis: V3, angle: f32) -> Quat {
    let (s, c) = (angle * 0.5).sin_cos();
    [axis[0] * s, axis[1] * s, axis[2] * s, c]
}
fn quat_m(q: Quat) -> M43 {
    let [x, y, z, w] = q;
    [
        1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + z * w), 2.0 * (x * z - y * w),
        2.0 * (x * y - z * w), 1.0 - 2.0 * (z * z + x * x), 2.0 * (y * z + x * w),
        2.0 * (x * z + y * w), 2.0 * (y * z - x * w), 1.0 - 2.0 * (y * y + x * x),
        0.0, 0.0, 0.0,
    ]
}

/// Translation, rotation, scale of a matrix (Matrix4x4.Decompose: a mirrored matrix gets a negative scale, a sheared one
/// no rotation).
pub fn trs(m: &M43) -> (V3, Quat, V3) {
    const EPS: f32 = 0.0001;
    let mut b = [row(m, 0), row(m, 1), row(m, 2)];
    let mut s = [len(b[0]), len(b[1]), len(b[2])];
    let [x, y, z] = s;
    let (i, j, k) = if x < y {
        if y < z { (2, 1, 0) } else if x < z { (1, 2, 0) } else { (1, 0, 2) }
    } else if x < z {
        (2, 0, 1)
    } else if y < z {
        (0, 2, 1)
    } else {
        (0, 1, 2)
    };
    let unit = |n: usize| { let mut v = [0.0; 3]; v[n] = 1.0; v };
    if s[i] < EPS {
        b[i] = unit(i);
    }
    b[i] = norm(b[i]);
    if s[j] < EPS {
        let a = b[i].map(f32::abs);
        let least = if a[0] < a[1] { if a[0] < a[2] { 0 } else { 2 } } else if a[1] < a[2] { 1 } else { 2 };
        b[j] = cross(b[i], unit(least));
    }
    b[j] = norm(b[j]);
    if s[k] < EPS {
        b[k] = cross(b[i], b[j]);
    }
    b[k] = norm(b[k]);
    let mut det = dot(b[0], cross(b[1], b[2]));
    if det < 0.0 {
        s[i] = -s[i];
        b[i] = b[i].map(|v| -v);
        det = -det;
    }
    let q = if (det - 1.0) * (det - 1.0) > EPS || det.is_nan() { [0.0, 0.0, 0.0, 1.0] } else { quat_of(&b) };
    (origin(m), quat_norm(q), s)
}

fn quat_of(m: &[V3; 3]) -> Quat {
    let t = m[0][0] + m[1][1] + m[2][2];
    if t > 0.0 {
        let mut s = (t + 1.0).sqrt();
        let w = s * 0.5;
        s = 0.5 / s;
        [(m[1][2] - m[2][1]) * s, (m[2][0] - m[0][2]) * s, (m[0][1] - m[1][0]) * s, w]
    } else if m[0][0] >= m[1][1] && m[0][0] >= m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt();
        let i = 0.5 / s;
        [0.5 * s, (m[0][1] + m[1][0]) * i, (m[0][2] + m[2][0]) * i, (m[1][2] - m[2][1]) * i]
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt();
        let i = 0.5 / s;
        [(m[1][0] + m[0][1]) * i, 0.5 * s, (m[2][1] + m[1][2]) * i, (m[2][0] - m[0][2]) * i]
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt();
        let i = 0.5 / s;
        [(m[2][0] + m[0][2]) * i, (m[2][1] + m[1][2]) * i, 0.5 * s, (m[0][1] - m[1][0]) * i]
    }
}

// ------------------------------------------------------------------------------------------------ BCH reading

pub(crate) fn s(g: &Graph, id: Id, f: &str) -> String { g.get(id, f).str().map(|s| s.to_string()).unwrap_or_default() }
pub(crate) fn u(g: &Graph, id: Id, f: &str) -> u32 { g.get(id, f).as_u32() }
pub(crate) fn items(g: &Graph, root: Id, f: &str) -> Vec<Id> { g.get(root, f).id().map(|d| dict_items(g, d)).unwrap_or_default() }
pub(crate) fn list(g: &Graph, id: Id, f: &str) -> Vec<Id> { g.get(id, f).id().map(|l| g.list_ids(l)).unwrap_or_default() }
fn vec3(v: &V) -> V3 { if let V::Vec3(a) = v { *a } else { [0.0; 3] } }

#[derive(Clone, Debug)]
pub struct Bone {
    pub name: String,
    pub parent: i32,
    pub s: V3,
    pub r: V3,
    pub t: V3,
    /// IsSegmentScaleCompensate: the parent's scale does not reach this bone
    pub compensate: bool,
}

impl Bone {
    pub fn local(&self) -> M43 { euler(self.s, self.r, self.t) }
}

pub fn bones(g: &Graph, model: Id) -> Vec<Bone> {
    let ids = items(g, model, "Skeleton");
    let n = ids.len() as i32;
    ids.into_iter()
        .map(|b| Bone {
            name: s(g, b, "_Name"),
            parent: if let V::I16(p) = *g.get(b, "ParentIndex") { if (p as i32) < n { (p as i32).max(-1) } else { -1 } } else { -1 },
            s: vec3(g.get(b, "Scale")),
            r: vec3(g.get(b, "Rotation")),
            t: vec3(g.get(b, "Translation")),
            compensate: u(g, b, "_Flags") & (1 << 22) != 0,
        })
        .collect()
}

pub fn bind_world(bones: &[Bone]) -> Vec<M43> {
    (0..bones.len())
        .map(|i| {
            let mut m = bones[i].local();
            let (mut p, mut left) = (bones[i].parent, bones.len());
            while p >= 0 && left > 0 {
                m = mul(&m, &bones[p as usize].local());
                p = bones[p as usize].parent;
                left -= 1;
            }
            m
        })
        .collect()
}

#[derive(Clone, Debug, Default)]
pub struct Curve {
    pub interp: u32,
    pub keys: Vec<KeyFrame>,
}

impl Curve {
    /// H3DFloatKeyFrameGroup.GetFrameValue; an axis without keys keeps `rest`
    pub fn at(&self, f: f32, rest: f32) -> f32 {
        let (Some(first), Some(last)) = (self.keys.first(), self.keys.last()) else { return rest };
        if self.keys.len() == 1 {
            return first.value;
        }
        let (mut l, mut r) = (first, last);
        for k in &self.keys {
            if k.frame <= f {
                l = k;
            }
            if k.frame >= f && k.frame < r.frame {
                r = k;
            }
        }
        if l.frame == r.frame {
            return l.value;
        }
        let d = f - l.frame;
        let w = d / (r.frame - l.frame);
        match self.interp {
            0 => l.value,
            1 => l.value * (1.0 - w) + r.value * w,
            _ => l.value + (l.value - r.value) * (2.0 * w - 3.0) * w * w + (d * (w - 1.0)) * (l.out_slope * (w - 1.0) + r.in_slope * w),
        }
    }
}

/// One bone's track: scale, rotation, translation, each x y z
#[derive(Clone, Debug)]
pub struct Track {
    pub bone: String,
    pub curves: [Curve; 9],
}

impl Track {
    fn local(&self, rest: &(V3, V3, V3), f: f32) -> M43 {
        let v = |k: usize, r: V3| -> V3 { [self.curves[k].at(f, r[0]), self.curves[k + 1].at(f, r[1]), self.curves[k + 2].at(f, r[2])] };
        euler(v(0, rest.0), v(3, rest.1), v(6, rest.2))
    }
}

#[derive(Clone, Debug)]
pub struct Clip {
    pub name: String,
    pub frames: f32,
    pub looping: bool,
    pub tracks: Vec<Track>,
}

impl Clip {
    /// frames to store: every whole frame, the last one included
    pub fn count(&self) -> usize { (self.frames.ceil() as i64 + 1).max(1) as usize }
}

fn curve(g: &Graph, id: Id) -> Curve {
    let Ext::Kfg(k) = g.ext(id) else { return Curve::default() };
    Curve { interp: u(g, id, "InterpolationType"), keys: k.clone() }
}

/// the skeletal animations, in file order
pub fn clips(g: &Graph, root: Id) -> Vec<Clip> {
    items(g, root, "SkeletalAnimations")
        .into_iter()
        .map(|a| Clip {
            name: s(g, a, "_Name"),
            frames: g.get(a, "FramesCount").f32(),
            looping: u(g, a, "AnimationFlags") & 1 != 0,
            tracks: list(g, a, "Elements")
                .into_iter()
                .filter_map(|e| {
                    let c = g.get(e, "_Content").id()?;
                    if g.cls(c) != Some(Cls::AnimTransform) {
                        return None;
                    }
                    let Ext::Groups(gs) = g.ext(c) else { return None };
                    let curves: Vec<Curve> = gs.iter().map(|&k| curve(g, k)).collect();
                    Some(Track { bone: s(g, e, "_Name"), curves: curves.try_into().ok()? })
                })
                .collect(),
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Vertex {
    pub pos: V3,
    pub normal: V3,
    pub uv: [[f32; 2]; 3],
    /// indices into the submesh's bone list
    pub index: [i32; 4],
    pub weight: [f32; 4],
}

pub struct SubMesh {
    pub smooth: bool,
    pub bones: Vec<u16>,
    pub indices: Vec<u16>,
}

impl SubMesh {
    /// Bone and weight of a vertex: (bones, weights, sum of the weights)
    pub fn skin(&self, v: &Vertex) -> ([u16; 4], [f32; 4], f32) {
        let (mut b, mut w, mut sum) = ([0u16; 4], [0f32; 4], 0f32);
        if self.smooth {
            for k in 0..4 {
                if v.weight[k] > 0.0
                    && let Some(&bone) = self.bones.get(v.index[k].max(0) as usize) {
                        b[k] = bone;
                        w[k] = v.weight[k];
                        sum += w[k];
                    }
            }
        } else if let Some(last) = self.bones.len().checked_sub(1) {
            b[0] = self.bones[(v.index[0].max(0) as usize).min(last)];
            w[0] = 1.0;
            sum = 1.0;
        }
        (b, w, sum)
    }
}

pub struct Mesh {
    pub material: usize,
    pub node: usize,
    /// has a second / third UV set
    pub uv_sets: [bool; 3],
    /// bind-pose vertices in model space
    pub verts: Vec<Vertex>,
    pub subs: Vec<SubMesh>,
}

fn raw_vertices(g: &Graph, mesh: Id) -> Vec<Vertex> {
    let Ext::Mesh(e) = g.ext(mesh) else { return vec![] };
    let Some(Seq::U8(raw)) = e.raw_buffer.map(|r| g.seq(r)) else { return vec![] };
    let stride = e.vertex_stride.max(0) as usize;
    if stride == 0 {
        return vec![];
    }
    let mut out = Vec::with_capacity(raw.len() / stride);
    for i in 0..raw.len() / stride {
        let mut at = i * stride;
        let mut v = Vertex::default();
        for a in &e.attributes {
            if a.format >= 2 {
                at += at & 1;
            }
            let mut x = [0f32; 4];
            for slot in x.iter_mut().take(a.elements.clamp(0, 4) as usize) {
                let b = |k: usize| raw.get(at + k).copied().unwrap_or(0);
                *slot = match a.format {
                    0 => b(0) as i8 as f32,
                    1 => b(0) as f32,
                    2 => i16::from_le_bytes([b(0), b(1)]) as f32,
                    _ => f32::from_le_bytes([b(0), b(1), b(2), b(3)]),
                };
                at += [1, 1, 2, 4][a.format as usize & 3];
            }
            let x = x.map(|c| c * a.scale);
            match a.name {
                0 => v.pos = [x[0] + e.position_offset[0], x[1] + e.position_offset[1], x[2] + e.position_offset[2]],
                1 => v.normal = [x[0], x[1], x[2]],
                n @ 4..=6 => v.uv[n as usize - 4] = [x[0], x[1]],
                7 => v.index[..a.elements.clamp(0, 4) as usize].copy_from_slice(&x.map(|c| c as i32)[..a.elements.clamp(0, 4) as usize]),
                8 => v.weight[..a.elements.clamp(0, 4) as usize].copy_from_slice(&x[..a.elements.clamp(0, 4) as usize]),
                _ => {}
            }
        }
        for f in &e.fixed {
            let x = F24 { w0: f.words[0], w1: f.words[1], w2: f.words[2] }.vec4();
            match f.name {
                1 => v.normal = [x[0], x[1], x[2]],
                n @ 4..=6 => v.uv[n as usize - 4] = [x[0], x[1]],
                7 => v.index[..3].copy_from_slice(&[x[0] as i32, x[1] as i32, x[2] as i32]),
                8 => v.weight[..3].copy_from_slice(&x[..3]),
                _ => {}
            }
        }
        out.push(v);
    }
    out
}

/// Every mesh of a model with its vertices moved to model space (rigid submeshes are stored relative to their bone).
pub fn meshes(g: &Graph, model: Id, bind: &[M43]) -> Vec<Mesh> {
    list(g, model, "Meshes")
        .into_iter()
        .map(|m| {
            let mut verts = raw_vertices(g, m);
            let subs: Vec<SubMesh> = list(g, m, "SubMeshes")
                .into_iter()
                .map(|sm| SubMesh {
                    smooth: u(g, sm, "Skinning") == 1,
                    bones: match g.get(sm, "_BoneIndices").id().map(|l| g.seq(l)) { Some(Seq::U16(v)) => v.clone(), _ => vec![] },
                    indices: match g.ext(sm) {
                        Ext::SubMesh(e) => match e.indices.map(|i| g.seq(i)) { Some(Seq::U16(v)) => v.clone(), _ => vec![] },
                        _ => vec![],
                    },
                })
                .collect();
            // H3DMeshSkinning 2 = Smooth: already in model space
            if (u(g, m, "Flags") >> 2) & 3 != 2 && !bind.is_empty() {
                let mut done = vec![false; verts.len()];
                for sm in &subs {
                    for &i in &sm.indices {
                        let i = i as usize;
                        if i >= verts.len() || std::mem::replace(&mut done[i], true) || sm.smooth {
                            continue;
                        }
                        let v = &mut verts[i];
                        if let Some(w) = sm.bones.get(v.index[0].max(0) as usize).and_then(|&b| bind.get(b as usize)) {
                            v.pos = point(v.pos, w);
                            v.normal = norm(turn(v.normal, w));
                        }
                    }
                }
            }
            let has = |n: u32| matches!(g.ext(m), Ext::Mesh(e) if e.attributes.iter().any(|a| a.name == n));
            Mesh { material: u(g, m, "MaterialIndex") as usize, node: u(g, m, "NodeIndex") as usize, uv_sets: [has(4), has(5), has(6)], verts, subs }
        })
        .collect()
}

/// H3DModel.MeshNodesTree.Find
pub fn node_name(g: &Graph, model: Id, node: usize) -> Option<String> {
    let t = g.get(model, "MeshNodesTree").id()?;
    let Ext::Tree(t) = g.ext(t) else { return None };
    t.names.get(node)?.as_deref().map(str::to_string)
}

// ------------------------------------------------------------------------------------------------ pose

pub struct Plan {
    /// effective parent (animated bones may skip untracked ones)
    par: Vec<i32>,
    /// animated with an animated (or no) effective parent
    fin: Vec<bool>,
    /// untracked bone -> its first animated descendants and their positions in the bone's bind space
    targets: Vec<Vec<(usize, V3)>>,
    /// rest scale / rotation / translation relative to `par`
    rest: Vec<(V3, V3, V3)>,
}

impl Plan {
    pub fn new(bones: &[Bone], bind: &[M43], animated: &HashSet<usize>) -> Plan {
        let nb = bones.len();
        let mut moving = vec![false; nb];
        animated.iter().filter(|i| **i < nb).for_each(|i| moving[*i] = true);
        let is = |i: i32| i >= 0 && moving[i as usize];
        let mut par = vec![-1; nb];
        let mut tg: Vec<Vec<usize>> = vec![vec![]; nb];
        for i in 0..nb {
            let p = bones[i].parent;
            par[i] = p;
            if !is(i as i32) {
                continue;
            }
            let mut q = p;
            while q >= 0 && !is(q) {
                q = bones[q as usize].parent;
            }
            if q < 0 {
                continue; // no animated ancestor: plain hierarchy
            }
            par[i] = q;
            let mut x = p;
            while x != q {
                tg[x as usize].push(i);
                x = bones[x as usize].parent;
            }
        }
        let fin = (0..nb).map(|i| is(i as i32) && (par[i] < 0 || is(par[i]))).collect();
        let targets = tg
            .into_iter()
            .enumerate()
            .map(|(i, t)| {
                if t.is_empty() {
                    return vec![];
                }
                let inv = invert(&bind[i]);
                t.into_iter().map(|j| (j, point(origin(&bind[j]), &inv))).collect()
            })
            .collect();
        let rest = (0..nb)
            .map(|i| if par[i] == bones[i].parent { (bones[i].s, bones[i].r, bones[i].t) } else { decompose(&mul(&bind[i], &invert(&bind[par[i] as usize]))) })
            .collect();
        Plan { par, fin, targets, rest }
    }

    pub fn rest_locals(&self) -> Vec<M43> { self.rest.iter().map(|r| euler(r.0, r.1, r.2)).collect() }

    /// bones whose local transform an animation changes: the tracked ones and those aimed at them
    pub fn moved(&self, animated: &HashSet<usize>) -> Vec<bool> {
        self.targets.iter().enumerate().map(|(i, t)| !t.is_empty() || animated.contains(&i)).collect()
    }

    pub fn local(&self, bone: usize, t: &Track, f: f32) -> M43 { t.local(&self.rest[bone], f) }

    /// World matrices of one frame; `local`: rest transforms with the animated bones' sampled ones filled in.
    pub fn evaluate(&self, bones: &[Bone], local: &[M43], world: &mut [M43]) {
        let placed = |i: usize, world: &[M43]| -> M43 {
            let p = self.par[i];
            if p < 0 || p as usize >= i {
                return local[i];
            }
            let p = p as usize;
            if !bones[i].compensate {
                return mul(&local[i], &world[p]);
            }
            let mut m = local[i];
            for c in 0..3 {
                let k = len(row(&local[p], c));
                if k > 1e-6 {
                    m[c] /= k;
                    m[3 + c] /= k;
                    m[6 + c] /= k;
                }
            }
            mul(&m, &world[p])
        };
        for i in 0..bones.len() {
            world[i] = placed(i, world);
        }
        for i in 0..bones.len() {
            if self.fin[i] {
                continue;
            }
            let mut w0 = placed(i, world);
            let tg = &self.targets[i];
            if !tg.is_empty() {
                w0 = aim(tg, world, w0);
            }
            world[i] = w0;
        }
    }
}

/// Turns the bone so that its targets lie where the motion put them.
fn aim(tg: &[(usize, V3)], world: &[M43], w0: M43) -> M43 {
    let o = origin(&w0);
    let at = |k: usize| sub(origin(&world[tg[k].0]), o);
    // the two targets that constrain the rotation best: the farthest, then the least collinear. Left and right arms are
    // equally far, so the first one wins until another is clearly farther (rounding would flip it between frames).
    let mut a = 0;
    for k in 1..tg.len() {
        if dot(at(k), at(k)) > dot(at(a), at(a)) * 1.001 {
            a = k;
        }
    }
    let (va, ua) = (turn(tg[a].1, &w0), at(a));
    if !(dot(va, va) > 1e-8 && dot(ua, ua) > 1e-8) {
        return w0;
    }
    let mut q = arc(va, ua);
    let axis = norm(ua);
    let flat = |v: V3| sub(v, mulf(axis, dot(v, axis)));
    let qm = quat_m(q);
    let (mut b, mut best) = (None, 1e-4f32);
    for k in (0..tg.len()).filter(|&k| k != a) {
        let (pv, pu) = (flat(turn(turn(tg[k].1, &w0), &qm)), flat(at(k)));
        let m = dot(pv, pv).min(dot(pu, pu));
        if m > best {
            best = m;
            b = Some((norm(pv), norm(pu)));
        }
    }
    if let Some((pv, pu)) = b {
        q = quat_then(q, quat_axis(axis, dot(cross(pv, pu), axis).atan2(dot(pv, pu))));
    }
    let mut w = w0;
    w[9..].fill(0.0);
    let mut w = mul(&w, &quat_m(q));
    w[9..].copy_from_slice(&o);
    w
}

/// the shortest rotation from direction `a` to `b`
fn arc(a: V3, b: V3) -> Quat {
    let (a, b) = (norm(a), norm(b));
    let d = dot(a, b);
    if !d.is_finite() {
        return [0.0, 0.0, 0.0, 1.0];
    }
    if d < -0.99999 {
        let mut ax = cross(a, [1.0, 0.0, 0.0]);
        if dot(ax, ax) < 1e-6 {
            ax = cross(a, [0.0, 1.0, 0.0]);
        }
        return quat_axis(norm(ax), std::f32::consts::PI);
    }
    let c = cross(a, b);
    quat_norm([c[0], c[1], c[2], 1.0 + d])
}

/// Tracks of a clip that drive a bone of the skeleton
pub fn bind_tracks<'a>(clip: &'a Clip, by_name: &HashMap<String, usize>) -> Vec<(usize, &'a Track)> {
    clip.tracks.iter().filter_map(|t| Some((*by_name.get(&t.bone)?, t))).collect()
}

pub fn names(bones: &[Bone]) -> HashMap<String, usize> { bones.iter().enumerate().map(|(i, b)| (b.name.clone(), i)).collect() }

/// Every moved bone's local matrix relative to its plain parent, for every whole frame of the clip (a simple
/// hierarchy walk then reproduces the pose).
pub fn bake(bones: &[Bone], bind: &[M43], clip: &Clip, tracks: &[(usize, &Track)]) -> Vec<(usize, Vec<M43>)> {
    let animated: HashSet<usize> = tracks.iter().map(|t| t.0).collect();
    let plan = Plan::new(bones, bind, &animated);
    let rest = plan.rest_locals();
    let n = clip.count();
    let mut out: Vec<(usize, Vec<M43>)> =
        plan.moved(&animated).iter().enumerate().filter(|(_, m)| **m).map(|(i, _)| (i, Vec::with_capacity(n))).collect();
    let mut world = vec![IDENTITY; bones.len()];
    for f in 0..n {
        let mut local = rest.clone();
        for &(b, t) in tracks {
            local[b] = plan.local(b, t, f as f32);
        }
        plan.evaluate(bones, &local, &mut world);
        for (i, ms) in &mut out {
            let p = bones[*i].parent;
            ms.push(if p >= 0 { mul(&world[*i], &invert(&world[p as usize])) } else { world[*i] });
        }
    }
    out
}

// ------------------------------------------------------------------------------------------------ rig file

fn put_str(w: &mut Vec<u8>, text: &str) {
    w.extend((text.len() as u16).to_le_bytes());
    w.extend(text.as_bytes());
}
fn put_m(w: &mut Vec<u8>, m: &M43) { m.iter().for_each(|x| w.extend(x.to_le_bytes())) }
fn put_u32(w: &mut Vec<u8>, n: usize) { w.extend((n as u32).to_le_bytes()) }

/// The skeleton, skin weights and every animation of `motion` bound to `model` (both BCH files). Little-endian:
///   "DQRG" u32 bones { u16 len, name, i16 parent, f32[12] bindLocal, f32[12] bindWorldInverse }
///   u32 vertices { f32[3] bindPos, u8[4] bone, f32[4] weight }
///   u32 anims { u16 len, name, f32 frames, u8 loop, u32 tracks { u16 bone, u32 frames, f32[12] local x frames },
///               u32 nodes { u16 len, name, u32 frames, u8 visible x frames } }
pub fn rig_file(model: &[u8], motion: Option<&[u8]>) -> R<Vec<u8>> {
    let (g, root) = crate::spica::open(model)?;
    let models = items(&g, root, "Models");
    let first = *models.first().ok_or("no model")?;
    let sk = bones(&g, first);
    let bind = bind_world(&sk);
    let mut w = b"DQRG".to_vec();
    put_u32(&mut w, sk.len());
    for (b, m) in sk.iter().zip(&bind) {
        put_str(&mut w, &b.name);
        w.extend((b.parent as i16).to_le_bytes());
        put_m(&mut w, &b.local());
        put_m(&mut w, &invert(m));
    }
    let mut verts: Vec<(V3, [u16; 4], [f32; 4])> = vec![];
    for &m in &models {
        let own = if m == first { bind.clone() } else { bind_world(&bones(&g, m)) };
        for mesh in meshes(&g, m, &own) {
            let mut info = vec![None; mesh.verts.len()];
            for sm in &mesh.subs {
                for &i in &sm.indices {
                    if let Some(slot @ None) = info.get_mut(i as usize) {
                        let (b, wt, _) = sm.skin(&mesh.verts[i as usize]);
                        *slot = Some((b, wt));
                    }
                }
            }
            for (v, i) in mesh.verts.iter().zip(info) {
                let (b, wt) = i.unwrap_or(([0; 4], [1.0, 0.0, 0.0, 0.0]));
                verts.push((v.pos, b, wt));
            }
        }
    }
    put_u32(&mut w, verts.len());
    for (p, b, wt) in &verts {
        p.iter().for_each(|x| w.extend(x.to_le_bytes()));
        w.extend(b.map(|x| x as u8));
        wt.iter().for_each(|x| w.extend(x.to_le_bytes()));
    }
    let Some(motion) = motion else {
        put_u32(&mut w, 0);
        return Ok(w);
    };
    let (mg, mroot) = crate::spica::open(motion)?;
    let vis = visibility(&mg, mroot);
    let base = vis.iter().find(|(n, _)| n.to_lowercase().ends_with("_base") || n.eq_ignore_ascii_case("base"));
    let clips = clips(&mg, mroot);
    let by_name = names(&sk);
    put_u32(&mut w, clips.len());
    for clip in &clips {
        put_str(&mut w, &clip.name);
        w.extend(clip.frames.to_le_bytes());
        w.push(clip.looping as u8);
        let tracks = bake(&sk, &bind, clip, &bind_tracks(clip, &by_name));
        put_u32(&mut w, tracks.len());
        for (b, ms) in &tracks {
            w.extend((*b as u16).to_le_bytes());
            put_u32(&mut w, ms.len());
            ms.iter().for_each(|m| put_m(&mut w, m));
        }
        // the pack's base visibility (its last value), then the clip's own
        let mut merged: Vec<(&str, &[bool])> = vec![];
        for (els, last) in [(base, true), (vis.iter().find(|(n, _)| *n == clip.name), false)] {
            for (node, vals) in els.into_iter().flat_map(|(_, e)| e) {
                let vals = if last { &vals[vals.len() - 1..] } else { &vals[..] };
                match merged.iter_mut().find(|(n, _)| n == node) {
                    Some(m) => m.1 = vals,
                    None => merged.push((node, vals)),
                }
            }
        }
        put_u32(&mut w, merged.len());
        for (node, vals) in merged {
            put_str(&mut w, node);
            put_u32(&mut w, vals.len());
            w.extend(vals.iter().map(|&v| v as u8));
        }
    }
    Ok(w)
}

/// name -> (node, visible per frame) of every visibility animation
fn visibility(g: &Graph, root: Id) -> Vec<(String, Vec<(String, Vec<bool>)>)> {
    items(g, root, "VisibilityAnimations")
        .into_iter()
        .map(|a| {
            let els = list(g, a, "Elements")
                .into_iter()
                .filter_map(|e| Some((s(g, e, "_Name"), bools(g, g.get(e, "_Content").id()?)?)))
                .filter(|(_, v)| !v.is_empty())
                .collect();
            (s(g, a, "_Name"), els)
        })
        .collect()
}

fn bools(g: &Graph, c: Id) -> Option<Vec<bool>> {
    if g.cls(c) != Some(Cls::AnimBool) {
        return None;
    }
    match g.get(c, "Values").id().map(|l| g.seq(l)) { Some(Seq::Bool(v)) => Some(v.clone()), _ => Some(vec![]) }
}

// ------------------------------------------------------------------------------------------------ scene animations

fn jf(x: f32) -> Value { Value::from(dotnet_f32(x)) }

fn curve_json(g: &Graph, id: Id) -> Value {
    let Ext::Kfg(k) = g.ext(id) else { return Value::Null };
    if k.is_empty() {
        return Value::Null;
    }
    json!({
        "interp": text::name(&text::INTERP, u(g, id, "InterpolationType")),
        "start": jf(g.get(id, "StartFrame").f32()),
        "end": jf(g.get(id, "EndFrame").f32()),
        "pre": text::name(&text::LOOP, u(g, id, "PreRepeat")),
        "post": text::name(&text::LOOP, u(g, id, "PostRepeat")),
        "keys": k.iter().map(|k| json!([jf(k.frame), jf(k.value), jf(k.in_slope), jf(k.out_slope)])).collect::<Vec<_>>(),
    })
}

fn content_json(g: &Graph, c: Option<Id>) -> Map<String, Value> {
    let mut d = Map::new();
    let Some(c) = c else {
        d.insert("kind".into(), "none".into());
        return d;
    };
    let cv: Vec<Value> = if let Ext::Groups(gs) = g.ext(c) { gs.iter().map(|&k| curve_json(g, k)).collect() } else { vec![] };
    let mut put = |kind: &str, rest: Vec<(&str, Value)>| {
        d.insert("kind".into(), kind.into());
        rest.into_iter().for_each(|(k, v)| { d.insert(k.into(), v); });
    };
    match g.cls(c) {
        Some(Cls::AnimTransform) => put("transform", vec![
            ("scale", cv[..3].to_vec().into()), ("rotation", cv[3..6].to_vec().into()), ("translation", cv[6..].to_vec().into()),
        ]),
        Some(Cls::AnimFloat) => put("float", vec![("value", cv[0].clone())]),
        Some(Cls::AnimRgba) => put("rgba", vec![("rgba", cv.into())]),
        Some(Cls::AnimVec3) => put("vector3", vec![("xyz", cv.into())]),
        Some(Cls::AnimVec2) => put("vector2", vec![("xy", cv.into())]),
        Some(Cls::AnimBool) => put("bool_frames", vec![("values", bools(g, c).unwrap_or_default().into())]),
        _ => put("none", vec![]),
    }
    d
}

fn anims_json(g: &Graph, anims: &[Id]) -> Value {
    anims
        .iter()
        .map(|&a| {
            let els: Vec<Value> = list(g, a, "Elements")
                .into_iter()
                .map(|e| {
                    let mut d = content_json(g, g.get(e, "_Content").id());
                    d.insert("target_name".into(), s(g, e, "_Name").into());
                    d.insert("target".into(), text::name(&text::TARGET_TYPE, u(g, e, "TargetType")).into());
                    d.insert("primitive".into(), text::name(&text::PRIM_TYPE, u(g, e, "PrimitiveType")).into());
                    Value::Object(d)
                })
                .collect();
            json!({
                "name": s(g, a, "_Name"),
                "frames": jf(g.get(a, "FramesCount").f32()),
                "looping": u(g, a, "AnimationFlags") & 1 != 0,
                "elements": els,
            })
        })
        .collect()
}

/// What the 3D views need to play a map's or prop's own animations: rest texture transforms and colours of the animated
/// materials, which mesh node uses them, the material and visibility tracks, and whether there are skeletal ones.
pub fn scene_anim(data: &[u8]) -> R<Value> {
    let (g, root) = crate::spica::open(data)?;
    let mats = items(&g, root, "MaterialAnimations");
    let vis = items(&g, root, "VisibilityAnimations");
    let animated: HashSet<String> = mats.iter().flat_map(|&a| list(&g, a, "Elements")).map(|e| s(&g, e, "_Name")).collect();
    let mut nodes = vec![];
    let mut materials = Map::new();
    for model in items(&g, root, "Models") {
        let ms = items(&g, model, "Materials");
        for mesh in list(&g, model, "Meshes") {
            let Some(&mat) = ms.get(u(&g, mesh, "MaterialIndex") as usize) else { continue };
            let name = s(&g, mat, "_Name");
            if animated.contains(&name) {
                let node = node_name(&g, model, u(&g, mesh, "NodeIndex") as usize).unwrap_or_default();
                nodes.push(json!([node, s(&g, mat, "Texture0Name"), name]));
            }
        }
        for mat in ms {
            let name = s(&g, mat, "_Name");
            if !animated.contains(&name) || materials.contains_key(&name) {
                continue;
            }
            let p = g.get(mat, "MaterialParams").id().ok_or("material without parameters")?;
            let coords = list(&g, p, "TextureCoords");
            let tc = |i: usize| -> Value {
                let Some(&c) = coords.get(i) else { return Value::Null };
                let v2 = |f: &str| if let V::Vec2(a) = g.get(c, f) { json!([jf(a[0]), jf(a[1])]) } else { json!([0.0, 0.0]) };
                json!({
                    "type": text::name(&["DccMaya", "DccSoftImage", "Dcc3dsMax"], u(&g, c, "TransformType")),
                    "scale": v2("Scale"), "rot": jf(g.get(c, "Rotation").f32()), "trans": v2("Translation"),
                })
            };
            let col = |f: &str| -> Value {
                let V::Rgba(c) = g.get(p, f) else { return Value::Null };
                c.iter().map(|&x| jf(x as f32 / 255.0)).collect()
            };
            materials.insert(name, json!({
                "tex0": s(&g, mat, "Texture0Name"), "tc0": tc(0), "tc1": tc(1),
                "diffuse": col("DiffuseColor"), "const0": col("Constant0Color"),
                "ambient": col("AmbientColor"), "emission": col("EmissionColor"),
            }));
        }
    }
    Ok(json!({
        "has_skeletal": !items(&g, root, "SkeletalAnimations").is_empty(),
        "has_visibility": !vis.is_empty(),
        "nodes": nodes,
        "materials": materials,
        "material_anims": anims_json(&g, &mats),
        "visibility_anims": anims_json(&g, &vis),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: &M43, b: &M43) -> bool { a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4) }

    #[test]
    fn matrices_round_trip() {
        let m = euler([1.0, 2.0, 0.5], [0.3, -0.7, 1.9], [4.0, -5.0, 6.0]);
        assert!(near(&mul(&m, &invert(&m)), &IDENTITY));
        let (s, r, t) = decompose(&m);
        assert!(near(&euler(s, r, t), &m));
        let (t, q, s) = trs(&m);
        let mut back = mul(&[s[0], 0., 0., 0., s[1], 0., 0., 0., s[2], 0., 0., 0.], &quat_m(q));
        back[9..].copy_from_slice(&t);
        assert!(near(&back, &m));
    }

    /// a middle bone without a track turns towards its animated child
    #[test]
    fn untracked_bone_aims_at_its_child() {
        let bone = |name: &str, parent: i32, t: V3| Bone { name: name.into(), parent, s: [1.0; 3], r: [0.0; 3], t, compensate: false };
        let sk = [bone("a", -1, [0.0; 3]), bone("mid", 0, [1.0, 0.0, 0.0]), bone("c", 1, [2.0, 0.0, 0.0])];
        let bind = bind_world(&sk);
        let plan = Plan::new(&sk, &bind, &HashSet::from([0, 2]));
        let mut local = plan.rest_locals();
        local[2] = euler([1.0; 3], [0.0; 3], [1.0, 2.0, 0.0]); // relative to "a", straight above "mid"
        let mut world = vec![IDENTITY; 3];
        plan.evaluate(&sk, &local, &mut world);
        assert!(dist(origin(&world[1]), [1.0, 0.0, 0.0]) < 1e-5);
        assert!(dist(turn([1.0, 0.0, 0.0], &world[1]), [0.0, 1.0, 0.0]) < 1e-5);
    }

    /// the first difference of two JSON values (1 and 1.0 are the same)
    fn differ(a: &Value, b: &Value) -> Option<String> {
        match (a, b) {
            (Value::Number(x), Value::Number(y)) if x.as_f64() == y.as_f64() => None,
            (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
                x.iter().zip(y).enumerate().find_map(|(i, (x, y))| differ(x, y).map(|d| format!("[{i}]{d}")))
            }
            (Value::Object(x), Value::Object(y)) if x.len() == y.len() => {
                x.iter().find_map(|(k, x)| differ(x, y.get(k).unwrap_or(&Value::Null)).map(|d| format!(".{k}{d}")))
            }
            _ if a == b => None,
            _ => Some(format!(": {:.80} / {:.80}", a.to_string(), b.to_string())),
        }
    }

    /// Against the old .NET tool: DQXI_SPICA_REF = a list of lines `rig|scene|glb, model, motion or -,
    /// SpicaRef's output file` (tab-separated). A glb is only written beside the old one, as `.new`.
    #[test]
    fn matches_the_dotnet_tool() {
        let Ok(list) = std::env::var("DQXI_SPICA_REF") else { return };
        let (mut n, mut bad) = (0, vec![]);
        for line in std::fs::read_to_string(list).unwrap().lines() {
            let c: Vec<&str> = line.split('\t').collect();
            let model = std::fs::read(c[1]).unwrap();
            let Ok(want) = std::fs::read(c[3]) else { continue };
            n += 1;
            if c[0] == "glb" {
                let clips = [crate::glb_write::ClipRequest { bch: c[2].into(), only: None, label: "set".into() }];
                std::fs::write(format!("{}.new", c[3]), crate::glb_write::build(&model, "x", &clips, false).unwrap().0).unwrap();
                continue;
            }
            if c[0] == "scene" {
                let got = scene_anim(&model).unwrap();
                if let Some(d) = differ(&got, &serde_json::from_slice(&want).unwrap()) {
                    bad.push(format!("{}: {d}", c[1]));
                }
                continue;
            }
            let motion = (c[2] != "-").then(|| std::fs::read(c[2]).unwrap());
            let got = rig_file(&model, motion.as_deref()).unwrap();
            if got.len() != want.len() {
                bad.push(format!("{} {}: {} bytes, not {}", c[1], c[2], got.len(), want.len()));
                continue;
            }
            // names and counts line up, so compare every matrix through the lengths in the file
            let (mut worst, mut at) = (0f32, 0);
            let mut o = 4;
            let rd = |o: usize| u32::from_le_bytes(got[o..o + 4].try_into().unwrap()) as usize;
            let mut floats = |o: &mut usize, k: usize| {
                for _ in 0..k {
                    let f = |b: &[u8]| f32::from_le_bytes(b[*o..*o + 4].try_into().unwrap());
                    let (a, b) = (f(&got), f(&want));
                    let d = if a.is_nan() && b.is_nan() { 0.0 } else { (a - b).abs() / b.abs().max(1.0) };
                    if !(d <= worst) {
                        (worst, at) = (d, *o);
                    }
                    *o += 4;
                }
            };
            let same = |o: &mut usize, k: usize| {
                assert_eq!(got[*o..*o + k], want[*o..*o + k], "{} at {o}", c[1]);
                *o += k;
            };
            let string = |o: usize| 2 + u16::from_le_bytes(got[o..o + 2].try_into().unwrap()) as usize;
            let nb = rd(o);
            same(&mut o, 4);
            for _ in 0..nb {
                let k = string(o) + 2;
                same(&mut o, k);
                floats(&mut o, 24);
            }
            let nv = rd(o);
            same(&mut o, 4);
            for _ in 0..nv {
                floats(&mut o, 3);
                same(&mut o, 4);
                floats(&mut o, 4);
            }
            let na = rd(o);
            same(&mut o, 4);
            for _ in 0..na {
                let k = string(o) + 5;
                same(&mut o, k);
                let nt = rd(o);
                same(&mut o, 4);
                for _ in 0..nt {
                    let k = rd(o + 2);
                    same(&mut o, 6);
                    floats(&mut o, 12 * k);
                }
                let nn = rd(o);
                same(&mut o, 4);
                for _ in 0..nn {
                    let k = string(o);
                    same(&mut o, k);
                    let k = 4 + rd(o);
                    same(&mut o, k);
                }
            }
            if worst > 1e-2 {
                bad.push(format!("{} {}: off by {worst} at {at}", c[1], c[2]));
            }
        }
        println!("{n} compared");
        assert!(bad.is_empty(), "{} of {n}:\n{}", bad.len(), bad.join("\n"));
    }
}
