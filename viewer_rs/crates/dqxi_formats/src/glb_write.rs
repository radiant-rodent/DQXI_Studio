//! A rigged binary glTF for Blender from a model BCH (the port of tools/spica_ref/Gltf.cs):
//!
//!  - one node per bone (rest translation / rotation / scale, same hierarchy) and a skin over all of them, so Blender
//!    builds an armature with the game's joints;
//!  - every mesh as a skinned primitive: bind-pose positions, normals, UV0, JOINTS_0 / WEIGHTS_0 (Blender turns these
//!    into vertex groups = weight paint), and its material's first texture embedded as PNG;
//!  - the chosen clips as glTF animations (Blender: one action per clip), posed with the DQXI rules of [`crate::rig`]
//!    and stored as per-bone local translation / rotation / scale for every frame at 30 fps.
//!
//! Alternate meshes of a part (L_Hand02_MS..) carry extras.dqxi_hidden like the model export's glTF; *_Outline shells
//! (expanded in the game's shader, so they would cover the model) are left out unless asked for.

use crate::paths::Shown;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde_json::{json, Map, Value};

use crate::h3d::dotnet_f32;
use crate::pica_tex::{decode_tiled, tiled_size, Fmt};
use crate::rig::{self, items, list, s, u, V3};
use crate::spica::graph::{Ext, Graph, Id, ParamsExt, Seq, V};

type R<T> = Result<T, String>;

/// Clips to embed: from one animation BCH, all of them (`only` None) or one by name; `label` prefixes the action names.
pub struct ClipRequest {
    pub bch: PathBuf,
    pub only: Option<String>,
    pub label: String,
}

const ARRAY: u32 = 34962;
const ELEMENTS: u32 = 34963;

#[derive(Default)]
struct Bin {
    data: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Bin {
    fn align(&mut self) {
        while self.data.len() % 4 != 0 {
            self.data.push(0);
        }
    }
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        self.align();
        let mut v = json!({"buffer": 0, "byteOffset": self.data.len(), "byteLength": bytes.len()});
        if let Some(t) = target {
            v["target"] = t.into();
        }
        self.data.extend_from_slice(bytes);
        self.views.push(v);
        self.views.len() - 1
    }
    fn accessor(&mut self, view: usize, ctype: u32, count: usize, kind: &str) -> usize {
        self.accessors.push(json!({"bufferView": view, "componentType": ctype, "count": count, "type": kind}));
        self.accessors.len() - 1
    }
    fn floats(&mut self, data: &[f32], comps: usize, kind: &str, minmax: bool, target: Option<u32>) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|x| x.to_le_bytes()).collect();
        let view = self.view(&bytes, target);
        let a = self.accessor(view, 5126, data.len() / comps, kind);
        if minmax {
            let (mut mn, mut mx) = (vec![f32::MAX; comps], vec![f32::MIN; comps]);
            for (i, &x) in data.iter().enumerate() {
                mn[i % comps] = mn[i % comps].min(x);
                mx[i % comps] = mx[i % comps].max(x);
            }
            self.accessors[a]["min"] = floats(&mn);
            self.accessors[a]["max"] = floats(&mx);
        }
        a
    }
}

fn floats(v: &[f32]) -> Value { v.iter().map(|&x| Value::from(dotnet_f32(x))).collect() }

struct Material {
    name: String,
    textures: [String; 3],
    coords: Vec<Id>,
    wraps: Vec<(u32, u32)>,
    layer_config: u32,
    ext: ParamsExt,
}

fn material(g: &Graph, m: Id) -> R<Material> {
    let p = g.get(m, "MaterialParams").id().ok_or("material without parameters")?;
    let Ext::Params(e) = g.ext(p) else { return Err("material without parameters".into()) };
    Ok(Material {
        name: s(g, m, "_Name"),
        textures: [s(g, m, "Texture0Name"), s(g, m, "Texture1Name"), s(g, m, "Texture2Name")],
        coords: list(g, p, "TextureCoords"),
        wraps: list(g, m, "TextureMappers").into_iter().map(|t| (u(g, t, "_WrapU"), u(g, t, "_WrapV"))).collect(),
        layer_config: u(g, p, "LayerConfig"),
        ext: (**e).clone(),
    })
}

/// The texture unit the colour path samples through real UVs: the first texture a colour combiner stage actually
/// reads, skipping environment / projection maps; a UV-mapped "env" texture only when nothing else is sampled. Unit 0 is
/// often a sphere map (ani00001x: Texture0 = env01, the body colour is Texture1).
fn colour_unit(g: &Graph, m: &Material) -> usize {
    let uv_mapped = |i: usize| !m.textures[i].is_empty() && m.coords.get(i).is_some_and(|&c| u(g, c, "MappingType") == 0);
    let mut sampled: Vec<usize> = vec![];
    for st in &m.ext.stages {
        let args = match st.combiner & 0xf { 0 => 1, 4 | 8 | 9 => 3, _ => 2 };
        for k in 0..args {
            let src = (st.source >> (k * 4)) & 0xf;
            if (3..=5).contains(&src) {
                let i = src as usize - 3;
                if uv_mapped(i) && !sampled.contains(&i) {
                    sampled.push(i);
                }
            }
        }
    }
    let env = |i: usize| { let n = m.textures[i].to_lowercase(); n.contains("env") || n.contains("cubemap") };
    sampled.iter().copied().find(|&i| !env(i)).or(sampled.first().copied()).unwrap_or(0)
}

/// UV set a unit reads (H3DTexCoordConfig: Config0120 -> unit i uses digit i)
fn uv_set(m: &Material, unit: usize) -> usize {
    const CONFIG: [[usize; 3]; 6] = [[0, 1, 2], [0, 1, 1], [0, 1, 1], [0, 1, 1], [0, 1, 2], [0, 1, 2]];
    CONFIG.get(((m.layer_config >> 4) & 0xf) as usize).map_or(unit, |c| c[unit])
}

/// H3DTextureCoord.GetTransform as a 2x3 matrix: m11 m12 m21 m22 m41 m42
fn uv_transform(g: &Graph, c: Id) -> [f32; 6] {
    let v2 = |f: &str| if let V::Vec2(a) = g.get(c, f) { *a } else { [0.0; 2] };
    let ([sx, sy], [tx, ty]) = (v2("Scale"), v2("Translation"));
    let (sa, ca) = g.get(c, "Rotation").f32().sin_cos();
    let (x, y) = match u(g, c, "TransformType") {
        0 => (sx * ((0.5 * sa - 0.5 * ca) + 0.5 - tx), sy * ((0.5 * -sa - 0.5 * ca) + 0.5 - ty)),
        1 => (sx * (-ca * tx - sa * ty), sy * (sa * tx - ca * ty)),
        2 => (
            sx * ca * (-tx - 0.5) - sx * sa * (ty - 0.5) + 0.5,
            sy * sa * (-tx - 0.5) + sy * ca * (ty - 0.5) + 0.5,
        ),
        _ => (0.0, 0.0),
    };
    [sx * ca, sy * sa, sx * -sa, sy * ca, x, y]
}

fn png(w: u32, h: u32, rgba: &[u8]) -> R<Vec<u8>> {
    let mut out = vec![];
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().map_err(|e| e.to_string())?;
    wr.write_image_data(rgba).map_err(|e| e.to_string())?;
    wr.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

fn texture_png(g: &Graph, t: Id) -> R<Vec<u8>> {
    let Ext::Texture(e) = g.ext(t) else { return Err("texture without data".into()) };
    let (w, h) = (e.width.max(0) as usize, e.height.max(0) as usize);
    let raw = match e.faces[0].map(|f| g.seq(f)) { Some(Seq::U8(v)) => &v[..], _ => &[] };
    let fmt = Fmt::from_pica(u(g, t, "_Format")).ok_or("unknown texture format")?;
    let rgba = decode_tiled(&raw[..raw.len().min(tiled_size(w, h, fmt))], w, h, fmt)?;
    png(w as u32, h as u32, &rgba)
}

/// `^(.*?)(\d{2})(_MS.*)$`: a part's alternate meshes, L_Hand01_MS .. L_Hand05_MS
fn variant(name: &str) -> Option<(String, &str)> {
    let b = name.as_bytes();
    (0..b.len().saturating_sub(4)).find_map(|i| {
        (b[i].is_ascii_digit() && b[i + 1].is_ascii_digit() && b[i + 2..].starts_with(b"_MS"))
            .then(|| (format!("{}##{}", &name[..i], &name[i + 2..]), &name[i..i + 2]))
    })
}

/// The .glb bytes and a one-line summary.
pub fn build(model_bch: &[u8], stem: &str, clips: &[ClipRequest], outlines: bool) -> R<(Vec<u8>, String)> {
    let (g, root) = crate::spica::open(model_bch)?;
    let model = *items(&g, root, "Models").first().ok_or("no model")?;
    let bones = rig::bones(&g, model);
    let nb = bones.len();
    let bind = rig::bind_world(&bones);
    let mut bin = Bin::default();

    // --- joints
    let mut nodes: Vec<Value> = vec![];
    for (i, b) in bones.iter().enumerate() {
        let (t, r, sc) = rig::trs(&b.local());
        let mut n = json!({"name": b.name, "translation": floats(&t), "rotation": floats(&r), "scale": floats(&sc)});
        let kids: Vec<usize> = (0..nb).filter(|&j| bones[j].parent == i as i32).collect();
        if !kids.is_empty() {
            n["children"] = kids.into();
        }
        nodes.push(n);
    }
    let mut scene: Vec<usize> = (0..nb).filter(|&i| bones[i].parent < 0).collect();
    let first_root = *scene.first().ok_or("the model has no skeleton")?;
    // a row-vector matrix stored row by row is a column-vector matrix stored column by column (glTF)
    let ibm: Vec<f32> = bind
        .iter()
        .flat_map(|m| {
            let i = rig::invert(m);
            [i[0], i[1], i[2], 0., i[3], i[4], i[5], 0., i[6], i[7], i[8], 0., i[9], i[10], i[11], 1.]
        })
        .collect();
    let ibm = bin.floats(&ibm, 16, "MAT4", false, None);
    let skins = json!([{"joints": (0..nb).collect::<Vec<_>>(), "inverseBindMatrices": ibm, "skeleton": first_root, "name": stem}]);

    // --- textures / materials
    let mut images = vec![];
    let mut image_index: HashMap<String, usize> = HashMap::new();
    for t in items(&g, root, "Textures") {
        let name = s(&g, t, "_Name");
        let view = bin.view(&texture_png(&g, t).map_err(|e| format!("texture {name}: {e}"))?, None);
        images.push(json!({"name": name, "mimeType": "image/png", "bufferView": view}));
        image_index.insert(name, images.len() - 1);
    }
    // the material's sampler wrap matters: mirrored halves of faces / bodies use UVs outside 0..1 and read the texture
    // flipped with Mirror (Repeat would land on the wrong cell, e.g. a dark forehead)
    let gl_wrap = |w: u32| match w { 3 => 33648, 0 | 1 => 33071, _ => 10497 };
    let (mut samplers, mut textures, mut materials) = (vec![], vec![], vec![]);
    let (mut sampler_index, mut tex_index) = (HashMap::new(), HashMap::new());
    let mats: Vec<Material> = items(&g, model, "Materials").into_iter().map(|m| material(&g, m)).collect::<R<_>>()?;
    for m in &mats {
        let mut pbr = json!({"metallicFactor": 0.0, "roughnessFactor": 1.0});
        let unit = colour_unit(&g, m);
        if let Some(&img) = image_index.get(&m.textures[unit]) {
            let w = m.wraps.get(unit).copied().unwrap_or((2, 2));
            let wrap = (gl_wrap(w.0), gl_wrap(w.1));
            let si = *sampler_index.entry(wrap).or_insert_with(|| {
                samplers.push(json!({"magFilter": 9729, "minFilter": 9729, "wrapS": wrap.0, "wrapT": wrap.1}));
                samplers.len() - 1
            });
            let ti = *tex_index.entry((img, si)).or_insert_with(|| {
                textures.push(json!({"source": img, "sampler": si}));
                textures.len() - 1
            });
            pbr["baseColorTexture"] = json!({"index": ti});
        }
        // alpha as the game draws it: alpha test -> MASK at its reference, a real blend function -> BLEND, else OPAQUE.
        // Many textures keep other data in alpha (m043's body is 99 % "transparent"), so forcing MASK made whole models
        // vanish in Blender's material preview.
        let mut mat = json!({"name": m.name, "pbrMetallicRoughness": pbr, "doubleSided": true});
        let (test, blend) = (m.ext.alpha_test, m.ext.blend_func);
        if test & 1 != 0 && (test >> 4) & 7 >= 6 {
            mat["alphaMode"] = "MASK".into();
            mat["alphaCutoff"] = ((((test >> 8) & 0xff) as f64 / 255.0 * 1000.0).round_ties_even() / 1000.0).into();
        } else if ((blend >> 16) & 0xf, (blend >> 20) & 0xf) != (1, 0) {
            mat["alphaMode"] = "BLEND".into();
        }
        materials.push(mat);
    }

    // --- meshes (one glTF mesh per game mesh, each on its own node with the skin)
    let all = rig::meshes(&g, model, &bind);
    let name_of = |i: usize| rig::node_name(&g, model, all[i].node).unwrap_or_else(|| format!("mesh{i}"));
    // alternate meshes of one part: the game switches them with visibility animations; the lowest number is the default
    let mut groups: HashMap<String, HashSet<String>> = HashMap::new();
    for i in 0..all.len() {
        if let Some((k, n)) = variant(&name_of(i)) {
            groups.entry(k).or_default().insert(n.to_string());
        }
    }
    let (mut meshes, mut skipped) = (vec![], 0);
    for (mi, mesh) in all.iter().enumerate() {
        let name = name_of(mi);
        if !outlines && name.ends_with("_Outline") {
            skipped += 1;
            continue;
        }
        let mm = mats.get(mesh.material).ok_or("mesh without a material")?;
        let unit = colour_unit(&g, mm);
        let tm = mm.coords.get(unit).map_or([1., 0., 0., 1., 0., 0.], |&c| uv_transform(&g, c));
        let mut set = uv_set(mm, unit);
        if !mesh.uv_sets[set] {
            set = 0; // only one UV attribute stored
        }
        let n = mesh.verts.len();
        let (mut pos, mut nrm, mut uv) = (Vec::with_capacity(n * 3), Vec::with_capacity(n * 3), Vec::with_capacity(n * 2));
        let mut has_normal = false;
        for v in &mesh.verts {
            pos.extend(v.pos);
            let ok = rig::dot(v.normal, v.normal) > 1e-8;
            has_normal |= ok;
            nrm.extend(if ok { rig::norm(v.normal) } else { [0.0, 1.0, 0.0] });
            let [a, b] = v.uv[set];
            uv.extend([a * tm[0] + b * tm[2] + tm[4], 1.0 - (a * tm[1] + b * tm[3] + tm[5])]);
        }
        let mut joints = vec![[0u16; 4]; n];
        let mut weights = vec![[1f32, 0.0, 0.0, 0.0]; n];
        let mut done = vec![false; n];
        let mut idx: Vec<u32> = vec![];
        for sm in &mesh.subs {
            for &v in &sm.indices {
                idx.push(v as u32);
                let v = v as usize;
                if v >= n || std::mem::replace(&mut done[v], true) {
                    continue;
                }
                let (b, w, sum) = sm.skin(&mesh.verts[v]);
                joints[v] = b;
                weights[v] = if sum > 0.0 { w.map(|x| x / sum) } else { [1.0, 0.0, 0.0, 0.0] };
            }
        }
        let mut attrs = Map::new();
        attrs.insert("POSITION".into(), bin.floats(&pos, 3, "VEC3", true, Some(ARRAY)).into());
        attrs.insert("TEXCOORD_0".into(), bin.floats(&uv, 2, "VEC2", false, Some(ARRAY)).into());
        let jb: Vec<u8> = joints.iter().flatten().flat_map(|x| x.to_le_bytes()).collect();
        let jv = bin.view(&jb, Some(ARRAY));
        attrs.insert("JOINTS_0".into(), bin.accessor(jv, 5123, n, "VEC4").into());
        attrs.insert("WEIGHTS_0".into(), bin.floats(weights.as_flattened(), 4, "VEC4", false, Some(ARRAY)).into());
        if has_normal {
            attrs.insert("NORMAL".into(), bin.floats(&nrm, 3, "VEC3", false, Some(ARRAY)).into());
        }
        let ib: Vec<u8> = idx.iter().flat_map(|x| x.to_le_bytes()).collect();
        let iv = bin.view(&ib, Some(ELEMENTS));
        let indices = bin.accessor(iv, 5125, idx.len(), "SCALAR");
        meshes.push(json!({"name": name, "primitives": [{"attributes": attrs, "indices": indices, "material": mesh.material, "mode": 4}]}));
        let mut node = json!({"name": format!("{name}_{mi}"), "mesh": meshes.len() - 1, "skin": 0});
        // same marker as the model export: Open in Blender imports these hidden
        if let Some((k, num)) = variant(&name)
            && groups.get(&k).and_then(|v| v.iter().min()).is_some_and(|first| first != num) {
                node["extras"] = json!({"dqxi_hidden": true});
            }
        nodes.push(node);
        scene.push(nodes.len() - 1);
    }

    // --- animations
    let by_name = rig::names(&bones);
    let mut cache: HashMap<&PathBuf, Vec<rig::Clip>> = HashMap::new();
    let mut animations = vec![];
    for rq in clips {
        if !cache.contains_key(&rq.bch) {
            let data = std::fs::read(&rq.bch).map_err(|e| format!("{}: {e}", rq.bch.shown()))?;
            let (ag, aroot) = crate::spica::open(&data).map_err(|e| format!("{}: {e}", rq.bch.shown()))?;
            cache.insert(&rq.bch, rig::clips(&ag, aroot));
        }
        for clip in cache[&rq.bch].iter().filter(|c| rq.only.as_ref().is_none_or(|n| *n == c.name)) {
            let tracks = rig::bind_tracks(clip, &by_name);
            if tracks.is_empty() {
                continue;
            }
            let baked = rig::bake(&bones, &bind, clip, &tracks);
            let times: Vec<f32> = (0..clip.count()).map(|f| f as f32 / 30.0).collect();
            let input = bin.floats(&times, 1, "SCALAR", true, None);
            let (mut smp, mut chn) = (vec![], vec![]);
            for (bone, ms) in &baked {
                let (mut t, mut r, mut sc): (Vec<V3>, Vec<rig::Quat>, Vec<V3>) = (vec![], vec![], vec![]);
                for m in ms {
                    let (a, mut q, b) = rig::trs(m);
                    // keep quaternions on one hemisphere so Blender interpolates the short way
                    if r.last().is_some_and(|p| (0..4).map(|k| p[k] * q[k]).sum::<f32>() < 0.0) {
                        q = q.map(|x| -x);
                    }
                    t.push(a);
                    r.push(q);
                    sc.push(b);
                }
                for (path, data, comps, kind) in
                    [("translation", t.as_flattened(), 3, "VEC3"), ("rotation", r.as_flattened(), 4, "VEC4"), ("scale", sc.as_flattened(), 3, "VEC3")]
                {
                    let output = bin.floats(data, comps, kind, false, None);
                    smp.push(json!({"input": input, "output": output, "interpolation": "LINEAR"}));
                    chn.push(json!({"sampler": smp.len() - 1, "target": {"node": bone, "path": path}}));
                }
            }
            let name = if rq.label.is_empty() { clip.name.clone() } else { format!("{}/{}", rq.label, clip.name) };
            animations.push(json!({"name": name, "samplers": smp, "channels": chn}));
        }
    }

    bin.align();
    let summary = format!("{nb} joints, {} meshes ({skipped} outline shells skipped), {} textures, {} animations", meshes.len(), images.len(), animations.len());
    let mut doc = json!({
        "asset": {"version": "2.0", "generator": "DQXI Studio"},
        "scene": 0, "scenes": [{"nodes": scene}], "nodes": nodes, "skins": skins, "meshes": meshes, "materials": materials,
        "buffers": [{"byteLength": bin.data.len()}], "bufferViews": bin.views, "accessors": bin.accessors,
    });
    if !images.is_empty() {
        doc["images"] = images.into();
        if !textures.is_empty() {
            doc["textures"] = textures.into();
            doc["samplers"] = samplers.into();
        }
    }
    if !animations.is_empty() {
        doc["animations"] = animations.into();
    }
    let mut js = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
    while js.len() % 4 != 0 {
        js.push(b' ');
    }
    let mut out = Vec::with_capacity(28 + js.len() + bin.data.len());
    for x in [0x4654_6C67u32, 2, (28 + js.len() + bin.data.len()) as u32, js.len() as u32, 0x4E4F_534A] {
        out.extend(x.to_le_bytes());
    }
    out.extend(js);
    out.extend((bin.data.len() as u32).to_le_bytes());
    out.extend(0x004E_4942u32.to_le_bytes());
    out.extend(bin.data);
    Ok((out, summary))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternate_mesh_names() {
        assert_eq!(variant("L_Hand02_MS_x"), Some(("L_Hand##_MS_x".into(), "02")));
        assert_eq!(variant("Body_MS"), None);
        assert_eq!(variant("a01_MS"), Some(("a##_MS".into(), "01")));
    }
}
