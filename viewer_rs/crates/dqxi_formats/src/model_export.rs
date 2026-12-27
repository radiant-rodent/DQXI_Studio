//! OBJ/MTL and glTF 2.0 export of BCH models: port of `export_obj`, `export_gltf`, `export_to_obj`,
//! `export_to_gltf` in `tools/model_tool.py`.

use crate::bch::{Mesh, Model, V2};
use crate::json::Py;
use crate::pyrepr::{fixed, float_repr, general};
use std::path::Path;

fn file_name(p: &str) -> &str {
    p.rsplit(['/', '\\']).next().unwrap_or(p)
}

const UNPACK_NONE: &str = "cannot unpack non-iterable NoneType object";

fn corner_or_uvs(m: &Mesh) -> Result<Vec<V2>, String> {
    match &m.corner_uvs {
        Some(c) if !c.is_empty() => c.iter().map(|x| x.ok_or_else(|| UNPACK_NONE.to_string())).collect(),
        _ => Ok(m.uvs.clone()),
    }
}

/// (obj text, mtl text) joined with "\n" like Python.
pub fn export_obj(model: &Model) -> Result<(String, String), String> {
    use std::fmt::Write;
    let est_verts: usize = model.meshes.iter().map(|m| m.positions.len()).sum();
    let est_tris: usize = model.meshes.iter().map(|m| m.indices.len() / 3).sum();
    let mut obj = String::with_capacity(est_verts * 96 + est_tris * 32 + 256);
    let mut mtl = String::with_capacity(model.meshes.len() * 256 + 128);
    let _ = writeln!(obj, "# Dragon Quest XI 3DS - Wavefront OBJ Export");
    let _ = writeln!(obj, "# Model: {}", model.name);
    let _ = writeln!(obj, "mtllib {}.mtl", model.name);
    obj.push('\n');
    let _ = writeln!(mtl, "# Material library for {}", model.name);
    mtl.push('\n');
    let (mut v_base, mut vt_base) = (1usize, 1usize);
    for m in &model.meshes {
        let _ = writeln!(obj, "o {}", m.name);
        let _ = writeln!(obj, "usemtl {}", m.material_name);
        for p in &m.positions {
            let _ = writeln!(obj, "v {} {} {}", float_repr(p[0]), float_repr(p[1]), float_repr(p[2]));
        }
        for n in &m.normals {
            let _ = writeln!(obj, "vn {} {} {}", fixed(n[0], 4), fixed(n[1], 4), fixed(n[2], 4));
        }
        let corner = m.corner_uvs.as_ref().is_some_and(|c| !c.is_empty());
        let texcoords = corner_or_uvs(m)?;
        for [u, v] in &texcoords {
            let _ = writeln!(obj, "vt {} {}", fixed(*u, 5), fixed(*v, 5));
        }
        for [u, v] in &m.mask_uvs {
            let _ = writeln!(obj, "dqxi_vt_mask {} {}", fixed(*u, 5), fixed(*v, 5));
        }
        for a in &m.vertex_alpha {
            let _ = writeln!(obj, "dqxi_va {}", fixed(*a, 4));
        }
        for c in if m.tev.is_empty() { &m.vertex_rgb } else { &m.tev_rgb } {
            let _ = writeln!(obj, "dqxi_vc {} {} {}", fixed(c[0], 4), fixed(c[1], 4), fixed(c[2], 4));
        }
        let n = m.indices.len();
        let mut i = 0;
        while i + 2 < n {
            let v0 = m.indices[i] as usize + v_base;
            let v1 = m.indices[i + 1] as usize + v_base;
            let v2 = m.indices[i + 2] as usize + v_base;
            let (t0, t1, t2) = if corner {
                (i + vt_base, i + 1 + vt_base, i + 2 + vt_base)
            } else {
                (m.indices[i] as usize + vt_base, m.indices[i + 1] as usize + vt_base, m.indices[i + 2] as usize + vt_base)
            };
            let _ = writeln!(obj, "f {v0}/{t0}/{v0} {v1}/{t1}/{v1} {v2}/{t2}/{v2}");
            i += 3;
        }
        v_base += m.positions.len();
        vt_base += texcoords.len();
        obj.push('\n');

        let tex = &m.texture_name;
        let _ = writeln!(mtl, "newmtl {}", m.material_name);
        mtl.push_str("  Ka 0.200 0.200 0.200\n  Kd 0.800 0.800 0.800\n  Ks 0.100 0.100 0.100\n  d 1.0\n  illum 2\n");
        if !tex.is_empty() {
            let _ = writeln!(mtl, "  map_Kd {tex}");
            if (m.blend == "alpha" || m.alpha_cutoff != 0.0) && m.mask_texture.is_empty() {
                let _ = writeln!(mtl, "  map_d -imfchan m {tex}");
            }
        }
        if !m.node_name.is_empty() {
            let _ = writeln!(mtl, "  dqxi_node {}", m.node_name);
        }
        if m.hidden {
            mtl.push_str("  dqxi_hidden 1\n");
        }
        if !m.vertex_rgb.is_empty() && m.color_scale != 1.0 {
            let _ = writeln!(mtl, "  dqxi_color_scale {}", general(m.color_scale));
        }
        if let (false, Some(fl)) = (m.vertex_rgb.is_empty(), &m.frag_light) {
            let ad: Vec<String> = fl.amb.iter().chain(&fl.dif).map(|&x| fixed(x, 4)).collect();
            let vec: Vec<String> = fl.vec.iter().map(|&x| fixed(x, 4)).collect();
            let _ = writeln!(mtl, "  dqxi_frag_light {} {} {} {}", ad.join(" "), fl.kind, vec.join(" "), general(fl.s0));
        }
        if !m.mask_texture.is_empty() {
            let _ = writeln!(mtl, "  dqxi_mask_map {}", m.mask_texture);
            let _ = writeln!(mtl, "  dqxi_mask_channel {}", m.mask_channel);
            let _ = writeln!(mtl, "  dqxi_mask_wrap {} {}", m.mask_wrap.0, m.mask_wrap.1);
        }
        if m.blend != "opaque" {
            let _ = writeln!(mtl, "  dqxi_blend {}", m.blend);
            if m.priority != 0 {
                let _ = writeln!(mtl, "  dqxi_priority {}", m.priority);
            }
        }
        if m.alpha_cutoff != 0.0 {
            let _ = writeln!(mtl, "  dqxi_alpha_cutoff {}", fixed(m.alpha_cutoff, 3));
        }
        if !tex.is_empty() && (m.wrap.0 != "repeat" || m.wrap.1 != "repeat") {
            let _ = writeln!(mtl, "  dqxi_wrap {} {}", m.wrap.0, m.wrap.1);
        }
        for line in &m.tev {
            let _ = writeln!(mtl, "  {line}");
        }
        if !m.tev.is_empty() && (m.outline != 0.0 || m.outline_pass != 0.0) {
            let (kind, width, rgb) = if m.outline != 0.0 {
                ("only", m.outline, m.tev_rgb.first().copied().unwrap_or([0.2, 0.2, 0.2]))
            } else {
                ("pass", m.outline_pass, m.outline_rgb)
            };
            let _ = writeln!(mtl, "  dqxi_outline {kind} {} {} {} {}", general(width), fixed(rgb[0], 4), fixed(rgb[1], 4), fixed(rgb[2], 4));
        }
        mtl.push('\n');
    }
    // Original ended with an empty string element joined by "\n", which produces a single trailing "\n".
    // Our writeln! + push('\n') produces "\n\n" at the end (one for the last line, one for the empty line).
    // Remove the extra trailing '\n' so it matches Vec::join("\n") byte-for-byte.
    obj.pop();
    mtl.pop();
    Ok((obj, mtl))
}

/// glTF has one index per vertex: one vertex per triangle corner (`_unwelded`).
fn unwelded(m: &Mesh) -> Result<Mesh, String> {
    let n = m.positions.len();
    let order: Vec<usize> = m.indices.iter().map(|&i| i as usize).collect();
    let pick = |len: usize| -> bool { len == n };
    let mut out = m.clone();
    out.positions = order.iter().map(|&i| m.positions.get(i).copied().ok_or("list index out of range")).collect::<Result<_, _>>()?;
    out.normals = if pick(m.normals.len()) { order.iter().map(|&i| m.normals[i]).collect() } else { vec![] };
    out.uvs = corner_or_uvs(m)?;
    out.mask_uvs = if pick(m.mask_uvs.len()) { order.iter().map(|&i| m.mask_uvs[i]).collect() } else { vec![] };
    out.vertex_alpha = if pick(m.vertex_alpha.len()) { order.iter().map(|&i| m.vertex_alpha[i]).collect() } else { vec![] };
    out.vertex_rgb = if pick(m.vertex_rgb.len()) { order.iter().map(|&i| m.vertex_rgb[i]).collect() } else { vec![] };
    out.indices = (0..order.len() as u32).collect();
    out.corner_uvs = None;
    Ok(out)
}

/// `_baked_light`: the frag-light branch needs an 11-value tuple that the exporter never builds,
/// so lit draws take the plain path too (kept as Python behaves).
fn baked_light(m: &Mesh) -> Vec<[f64; 3]> {
    if m.vertex_rgb.len() != m.positions.len() || !m.tev.is_empty() {
        return vec![];
    }
    let s = m.color_scale;
    m.vertex_rgb.iter().map(|v| [v[0] * s, v[1] * s, v[2] * s]).collect()
}

fn pack_f32(out: &mut Vec<u8>, vals: impl IntoIterator<Item = f64>) -> Result<usize, String> {
    let start = out.len();
    for x in vals {
        let y = x as f32;
        if x.is_finite() && y.is_infinite() {
            return Err("float too large to pack with f format".into());
        }
        out.extend_from_slice(&y.to_le_bytes());
    }
    Ok(out.len() - start)
}

fn pad4(b: &mut Vec<u8>) {
    while b.len() % 4 != 0 {
        b.push(0);
    }
}

fn py_round(x: f64, nd: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{x:.nd$}").parse().unwrap_or(x)
}

fn view(offset: usize, len: usize) -> Py {
    let mut v = Py::dict();
    v.set("buffer", 0i64).set("byteOffset", offset).set("byteLength", len).set("target", 34962i64);
    v
}
fn accessor(bv: usize, ctype: i64, count: usize, kind: &str) -> Py {
    let mut a = Py::dict();
    a.set("bufferView", bv).set("byteOffset", 0i64).set("componentType", ctype).set("count", count).set("type", kind);
    a
}

#[derive(PartialEq)]
struct MatState {
    image: usize,
    blend: String,
    cutoff: f64,
    mask: Option<(usize, String)>,
    wrap: (String, String),
}

pub fn export_gltf(model: &Model) -> Result<(Py, Vec<u8>), String> {
    let valid: Vec<Mesh> = model
        .meshes
        .iter()
        .filter(|m| !m.positions.is_empty() && !m.indices.is_empty())
        .map(|m| if m.corner_uvs.as_ref().is_some_and(|c| !c.is_empty()) { unwelded(m) } else { Ok(m.clone()) })
        .collect::<Result<_, _>>()?;
    let mut bin: Vec<u8> = Vec::new();
    let mut accessors: Vec<Py> = Vec::new();
    let mut views: Vec<Py> = Vec::new();
    let mut meshes_json: Vec<Py> = Vec::new();
    let tex = model.meshes.first().map(|m| m.texture_name.clone()).unwrap_or_default();
    let mut texture_files: Vec<String> = model.textures.iter().map(|(n, _)| format!("{n}.png")).collect();
    if texture_files.is_empty() && !tex.is_empty() {
        texture_files = vec![tex];
    }
    let image_index = |name: &str| texture_files.iter().rposition(|t| t == name);
    let mut materials_state: Vec<MatState> = Vec::new();
    let has_mat = !texture_files.is_empty();

    for m in &valid {
        let idx_offset = bin.len();
        for &i in &m.indices {
            if i > 65535 {
                return Err("'H' format requires 0 <= number <= 65535".into());
            }
            bin.extend_from_slice(&(i as u16).to_le_bytes());
        }
        let idx_len = bin.len() - idx_offset;
        pad4(&mut bin);
        let mut bv = Py::dict();
        bv.set("buffer", 0i64).set("byteOffset", idx_offset).set("byteLength", idx_len).set("target", 34963i64);
        views.push(bv);
        let mut acc = accessor(views.len() - 1, 5123, m.indices.len(), "SCALAR");
        acc.set("max", vec![*m.indices.iter().max().unwrap() as i64]).set("min", vec![*m.indices.iter().min().unwrap() as i64]);
        let idx_acc = accessors.len();
        accessors.push(acc);

        let pos_offset = bin.len();
        let pos_len = pack_f32(&mut bin, m.positions.iter().flatten().copied())?;
        pad4(&mut bin);
        views.push(view(pos_offset, pos_len));
        let col = |c: usize, mx: bool| {
            m.positions.iter().map(|p| p[c]).reduce(|a, b| if mx { if b > a { b } else { a } } else if b < a { b } else { a }).unwrap()
        };
        let mut acc = accessor(views.len() - 1, 5126, m.positions.len(), "VEC3");
        acc.set("max", vec![col(0, true), col(1, true), col(2, true)]).set("min", vec![col(0, false), col(1, false), col(2, false)]);
        let pos_acc = accessors.len();
        accessors.push(acc);

        let norm_offset = bin.len();
        let norm_len = pack_f32(&mut bin, m.normals.iter().flatten().copied())?;
        pad4(&mut bin);
        views.push(view(norm_offset, norm_len));
        let norm_acc = accessors.len();
        accessors.push(accessor(views.len() - 1, 5126, m.normals.len(), "VEC3"));

        let uv_offset = bin.len();
        let uv_len = pack_f32(&mut bin, m.uvs.iter().flat_map(|&[u, v]| [u, 1.0 - v]))?;
        pad4(&mut bin);
        views.push(view(uv_offset, uv_len));
        let uv_acc = accessors.len();
        accessors.push(accessor(views.len() - 1, 5126, m.uvs.len(), "VEC2"));

        let mut attrs = Py::dict();
        attrs.set("POSITION", pos_acc).set("NORMAL", norm_acc).set("TEXCOORD_0", uv_acc);
        let n = m.positions.len();
        let mask_image = if !m.mask_texture.is_empty() && m.mask_uvs.len() == n { image_index(file_name(&m.mask_texture)) } else { None };
        if mask_image.is_some() {
            let off = bin.len();
            let len = pack_f32(&mut bin, m.mask_uvs.iter().flat_map(|&[u, v]| [u, 1.0 - v]))?;
            views.push(view(off, len));
            accessors.push(accessor(views.len() - 1, 5126, m.mask_uvs.len(), "VEC2"));
            attrs.set("TEXCOORD_1", accessors.len() - 1);
        }
        if m.vertex_alpha.len() == n || m.vertex_rgb.len() == n {
            let pre = m.frag_light.as_ref().map(|f| f.s0).unwrap_or(1.0);
            let cap = |x: f64| if 1.0 < x { 1.0 } else { x };
            let mut rgb: Vec<[f64; 3]> = m.vertex_rgb.iter().map(|v| v.map(|c| cap(cap(c * pre) * m.color_scale))).collect();
            if rgb.is_empty() {
                rgb = vec![[1.0; 3]; n];
            }
            let alpha = if m.vertex_alpha.is_empty() { vec![1.0; n] } else { m.vertex_alpha.clone() };
            let off = bin.len();
            let len = pack_f32(&mut bin, rgb.iter().zip(&alpha).flat_map(|(c, &a)| [c[0], c[1], c[2], a]))?;
            views.push(view(off, len));
            accessors.push(accessor(views.len() - 1, 5126, n, "VEC4"));
            attrs.set("COLOR_0", accessors.len() - 1);
        }
        let light = baked_light(m);
        if !light.is_empty() {
            let off = bin.len();
            let len = pack_f32(&mut bin, light.iter().flatten().copied())?;
            views.push(view(off, len));
            accessors.push(accessor(views.len() - 1, 5126, light.len(), "VEC3"));
            attrs.set("_DQXI_LIGHT", accessors.len() - 1);
        }
        let mut prim = Py::dict();
        prim.set("attributes", attrs).set("indices", idx_acc).set("mode", 4i64);
        if has_mat && !m.texture_name.is_empty()
            && let Some(image) = image_index(file_name(&m.texture_name)) {
                let state = MatState {
                    image,
                    blend: m.blend.clone(),
                    cutoff: m.alpha_cutoff,
                    mask: mask_image.map(|i| (i, m.mask_channel.clone())),
                    wrap: m.wrap.clone(),
                };
                let k = match materials_state.iter().position(|s| *s == state) {
                    Some(k) => k,
                    None => {
                        materials_state.push(state);
                        materials_state.len() - 1
                    }
                };
                prim.set("material", k);
            }
        let mut mj = Py::dict();
        mj.set("name", m.name.as_str()).set("primitives", Py::List(vec![prim]));
        meshes_json.push(mj);
    }

    let mut g = Py::dict();
    let mut asset = Py::dict();
    asset.set("version", "2.0").set("generator", "Dragon Quest XI 3DS NW4C Model Tool");
    g.set("asset", asset).set("scene", 0i64);
    let mut scene = Py::dict();
    scene.set("nodes", (0..meshes_json.len()).collect::<Vec<usize>>());
    g.set("scenes", Py::List(vec![scene]));
    let nodes: Vec<Py> = valid
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let mut n = Py::dict();
            n.set("mesh", i).set("name", m.name.as_str());
            if m.hidden {
                let mut e = Py::dict();
                e.set("dqxi_hidden", true);
                n.set("extras", e);
            }
            n
        })
        .collect();
    g.set("nodes", Py::List(nodes)).set("meshes", Py::List(meshes_json)).set("accessors", Py::List(accessors)).set("bufferViews", Py::List(views));
    let mut buf = Py::dict();
    buf.set("uri", format!("{}.bin", model.name)).set("byteLength", bin.len());
    g.set("buffers", Py::List(vec![buf]));
    if has_mat {
        g.set("images", Py::List(texture_files.iter().map(|t| { let mut d = Py::dict(); d.set("uri", t.as_str()); d }).collect()));
        let mut textures: Vec<(usize, usize)> = (0..texture_files.len()).map(|i| (0, i)).collect();
        let mut samplers: Vec<(String, String)> = vec![("repeat".into(), "repeat".into())];
        let mut wrapped: Vec<((usize, (String, String)), usize)> = Vec::new();
        let mut materials = Vec::new();
        for st in &materials_state {
            let tex_index = if st.wrap.0 == "repeat" && st.wrap.1 == "repeat" {
                st.image
            } else {
                if !samplers.contains(&st.wrap) {
                    samplers.push(st.wrap.clone());
                }
                let key = (st.image, st.wrap.clone());
                match wrapped.iter().find(|(k, _)| *k == key) {
                    Some((_, t)) => *t,
                    None => {
                        let t = textures.len();
                        wrapped.push((key, t));
                        textures.push((samplers.iter().position(|w| *w == st.wrap).unwrap(), st.image));
                        t
                    }
                }
            };
            let mut mat = Py::dict();
            mat.set("name", format!("Material_{}", materials.len())).set("doubleSided", true);
            let mut base = Py::dict();
            base.set("index", tex_index);
            let mut pbr = Py::dict();
            pbr.set("baseColorTexture", base).set("metallicFactor", 0.0f64).set("roughnessFactor", 0.6f64);
            mat.set("pbrMetallicRoughness", pbr);
            if st.cutoff != 0.0 {
                mat.set("alphaMode", "MASK").set("alphaCutoff", py_round(st.cutoff, 3));
            } else if st.blend != "opaque" {
                mat.set("alphaMode", "BLEND");
            }
            let mut extras = Py::dict();
            if st.blend != "opaque" {
                extras.set("dqxi_blend", st.blend.as_str());
            }
            if let Some((img, ch)) = &st.mask {
                let mut mk = Py::dict();
                mk.set("index", *img).set("texCoord", 1i64).set("channel", ch.as_str());
                extras.set("dqxi_mask", mk);
                if mat.get("alphaMode").is_none() {
                    mat.set("alphaMode", "BLEND");
                }
            }
            if matches!(&extras, Py::Dict(d) if !d.is_empty()) {
                mat.set("extras", extras);
            }
            materials.push(mat);
        }
        g.set("materials", Py::List(materials));
        g.set("textures", Py::List(textures.iter().map(|&(s, i)| { let mut d = Py::dict(); d.set("sampler", s).set("source", i); d }).collect()));
        let gl = |w: &str| match w {
            "mirror" => 33648i64,
            "clamp" => 33071,
            _ => 10497,
        };
        g.set("samplers", Py::List(samplers.iter().map(|(u, v)| {
            let mut d = Py::dict();
            d.set("magFilter", 9729i64).set("minFilter", 9987i64).set("wrapS", gl(u)).set("wrapT", gl(v));
            d
        }).collect()));
    }
    Ok((g, bin))
}

/// Writes `<dir>/<stem>.obj/.mtl/.bin/.gltf` and the texture PNGs, as `_convert_model` does.
pub fn write_model(model: &Model, dir: &Path, stem: &str) -> Result<(), String> {
    use crate::extract::{mkdirs, write_text};
    let valid = model.meshes.iter().any(|m| !m.positions.is_empty() && !m.indices.is_empty());
    if !valid {
        return Ok(());
    }
    mkdirs(dir).map_err(|e| e.to_string())?;
    // Keep the last entry per texture name (matches sequential overwrite when two groups share a name)
    let mut last_idx: std::collections::HashMap<&str, usize> = std::collections::HashMap::with_capacity(model.textures.len());
    for (i, (name, _)) in model.textures.iter().enumerate() {
        last_idx.insert(name.as_str(), i);
    }
    let unique_textures: Vec<&(String, crate::bch::Image)> = model
        .textures
        .iter()
        .enumerate()
        .filter(|(i, (name, _))| last_idx.get(name.as_str()) == Some(i))
        .map(|(_, t)| t)
        .collect();
    use rayon::prelude::*;
    unique_textures.par_iter().try_for_each(|(name, img)| -> Result<(), String> {
        let p = dir.join(format!("{name}.png"));
        if let Some(parent) = p.parent()
            && parent != dir
        {
            mkdirs(parent).map_err(|e| e.to_string())?;
        }
        crate::png_out::write_rgba(&p, img.w as u32, img.h as u32, &img.rgba, &[])
    })?;
    let (obj, mtl) = export_obj(model)?;
    write_text(&dir.join(format!("{stem}.obj")), &obj).map_err(|e| e.to_string())?;
    write_text(&dir.join(format!("{stem}.mtl")), &mtl).map_err(|e| e.to_string())?;
    let (mut g, bin) = export_gltf(model)?;
    if let Some(Py::List(b)) = match &mut g { Py::Dict(items) => items.iter_mut().find(|(k, _)| k == "buffers").map(|(_, v)| v), _ => None } {
        b[0].set("uri", format!("{stem}.bin"));
    }
    std::fs::write(dir.join(format!("{stem}.bin")), &bin).map_err(|e| e.to_string())?;
    write_text(&dir.join(format!("{stem}.gltf")), &crate::json::dumps_indent2(&g)).map_err(|e| e.to_string())?;
    Ok(())
}
