//! tools/bch_build (BchBuild) on the Rust SPICA port: `build` (replace a donor BCH's textures / materials / skeleton /
//! meshes from a JSON spec), `anims` (replace skeletal clip curves), `retex` (every texture of a texture-only BCH
//! from one PNG). Same specs, same output bytes as the C# tool.

use std::rc::Rc;

use super::edit::*;
use super::graph::*;
use super::num::{self, M4};
use super::schema::{Cls, El};

type R<T> = Result<T, String>;

// ------------------------------------------------------------------ JSON (System.Text.Json: document order, exact doubles)

#[derive(Clone, Debug)]
pub enum J { Null, Bool(bool), Num(String), Str(String), Arr(Vec<J>), Obj(Vec<(String, J)>) }

impl J {
    pub fn parse(s: &str) -> R<J> {
        let b = s.trim_start_matches('\u{feff}').as_bytes();
        let mut p = 0;
        let v = parse_v(b, &mut p)?;
        skip_ws(b, &mut p);
        if p != b.len() { return Err(format!("JSON: trailing data at {p}")); }
        Ok(v)
    }
    pub fn get(&self, k: &str) -> Option<&J> { if let J::Obj(m) = self { m.iter().find(|(n, _)| n == k).map(|(_, v)| v) } else { None } }
    pub fn req(&self, k: &str) -> R<&J> { self.get(k).ok_or_else(|| format!("The given key '{k}' was not present")) }
    pub fn f(&self) -> R<f32> { Ok(self.f64()? as f32) }
    pub fn f64(&self) -> R<f64> { if let J::Num(n) = self { n.parse::<f64>().map_err(|e| e.to_string()) } else { Err("expected a number".into()) } }
    pub fn i(&self) -> R<i32> { if let J::Num(n) = self { n.parse::<i32>().map_err(|_| format!("not an Int32: {n}")) } else { Err("expected a number".into()) } }
    pub fn s(&self) -> R<&str> { if let J::Str(s) = self { Ok(s) } else { Err("expected a string".into()) } }
    pub fn b(&self) -> R<bool> { if let J::Bool(b) = self { Ok(*b) } else { Err("expected true / false".into()) } }
    pub fn arr(&self) -> R<&Vec<J>> { if let J::Arr(a) = self { Ok(a) } else { Err("expected an array".into()) } }
    pub fn obj(&self) -> R<&Vec<(String, J)>> { if let J::Obj(o) = self { Ok(o) } else { Err("expected an object".into()) } }
    pub fn is_num(&self) -> bool { matches!(self, J::Num(_)) }
    /// TryGetProperty(..) && GetBoolean()
    pub fn flag(&self, k: &str) -> R<bool> { match self.get(k) { Some(v) => v.b(), None => Ok(false) } }
}

fn skip_ws(b: &[u8], p: &mut usize) { while *p < b.len() && matches!(b[*p], b' ' | b'\t' | b'\r' | b'\n') { *p += 1; } }

fn parse_v(b: &[u8], p: &mut usize) -> R<J> {
    skip_ws(b, p);
    let c = *b.get(*p).ok_or("JSON: unexpected end")?;
    match c {
        b'{' => {
            *p += 1;
            let mut m = vec![];
            skip_ws(b, p);
            if b.get(*p) == Some(&b'}') { *p += 1; return Ok(J::Obj(m)); }
            loop {
                skip_ws(b, p);
                let J::Str(k) = parse_v(b, p)? else { return Err("JSON: object key".into()) };
                skip_ws(b, p);
                if b.get(*p) != Some(&b':') { return Err("JSON: expected ':'".into()); }
                *p += 1;
                let v = parse_v(b, p)?;
                m.push((k, v));
                skip_ws(b, p);
                match b.get(*p) { Some(b',') => *p += 1, Some(b'}') => { *p += 1; return Ok(J::Obj(m)); } _ => return Err("JSON: expected ',' or '}'".into()) }
            }
        }
        b'[' => {
            *p += 1;
            let mut a = vec![];
            skip_ws(b, p);
            if b.get(*p) == Some(&b']') { *p += 1; return Ok(J::Arr(a)); }
            loop {
                a.push(parse_v(b, p)?);
                skip_ws(b, p);
                match b.get(*p) { Some(b',') => *p += 1, Some(b']') => { *p += 1; return Ok(J::Arr(a)); } _ => return Err("JSON: expected ',' or ']'".into()) }
            }
        }
        b'"' => {
            *p += 1;
            let mut out: Vec<u16> = vec![];
            loop {
                let c = *b.get(*p).ok_or("JSON: unterminated string")?;
                *p += 1;
                match c {
                    b'"' => break,
                    b'\\' => {
                        let e = *b.get(*p).ok_or("JSON: bad escape")?;
                        *p += 1;
                        match e {
                            b'"' => out.push(b'"' as u16), b'\\' => out.push(b'\\' as u16), b'/' => out.push(b'/' as u16),
                            b'b' => out.push(8), b'f' => out.push(12), b'n' => out.push(10), b'r' => out.push(13), b't' => out.push(9),
                            b'u' => {
                                let h = std::str::from_utf8(b.get(*p..*p + 4).ok_or("JSON: bad \\u")?).map_err(|e| e.to_string())?;
                                out.push(u16::from_str_radix(h, 16).map_err(|e| e.to_string())?);
                                *p += 4;
                            }
                            _ => return Err("JSON: bad escape".into()),
                        }
                    }
                    _ => {
                        // copy one UTF-8 sequence
                        let start = *p - 1;
                        let len = if c < 0x80 { 1 } else if c >= 0xF0 { 4 } else if c >= 0xE0 { 3 } else { 2 };
                        let s = std::str::from_utf8(b.get(start..start + len).ok_or("JSON: bad UTF-8")?).map_err(|e| e.to_string())?;
                        out.extend(s.encode_utf16());
                        *p = start + len;
                    }
                }
            }
            Ok(J::Str(String::from_utf16_lossy(&out)))
        }
        b't' if b[*p..].starts_with(b"true") => { *p += 4; Ok(J::Bool(true)) }
        b'f' if b[*p..].starts_with(b"false") => { *p += 5; Ok(J::Bool(false)) }
        b'n' if b[*p..].starts_with(b"null") => { *p += 4; Ok(J::Null) }
        _ => {
            let start = *p;
            while *p < b.len() && matches!(b[*p], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') { *p += 1; }
            if start == *p { return Err(format!("JSON: unexpected '{}'", c as char)); }
            Ok(J::Num(String::from_utf8_lossy(&b[start..*p]).into_owned()))
        }
    }
}

// ------------------------------------------------------------------ PNG (ImageSharp Image.Load<Rgba32>)

/// RGBA8 rows top to bottom
pub fn load_png(path: &str) -> R<(u32, u32, Vec<u8>)> {
    let f = std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
    let mut d = png::Decoder::new(std::io::BufReader::new(f));
    d.set_transformations(png::Transformations::EXPAND);
    let mut r = d.read_info().map_err(|e| format!("{path}: {e}"))?;
    let mut buf = vec![0; r.output_buffer_size().ok_or("png: image too big")?];
    let info = r.next_frame(&mut buf).map_err(|e| format!("{path}: {e}"))?;
    let (w, h) = (info.width, info.height);
    let n = (w * h) as usize;
    let sixteen = info.bit_depth == png::BitDepth::Sixteen;
    let ch = info.color_type.samples();
    let sample = |i: usize| -> u8 {
        if sixteen {
            let v = u16::from_be_bytes([buf[i * 2], buf[i * 2 + 1]]) as u32;
            ((v * 255 + 32895) >> 16) as u8
        } else {
            buf[i]
        }
    };
    let mut out = Vec::with_capacity(n * 4);
    for px in 0..n {
        let b = px * ch;
        let (r_, g, bl, a) = match ch {
            1 => { let l = sample(b); (l, l, l, 255) }
            2 => { let l = sample(b); (l, l, l, sample(b + 1)) }
            3 => (sample(b), sample(b + 1), sample(b + 2), 255),
            _ => (sample(b), sample(b + 1), sample(b + 2), sample(b + 3)),
        };
        out.extend_from_slice(&[r_, g, bl, a]);
    }
    Ok((w, h, out))
}

const SWIZZLE: [usize; 64] = [
    0, 1, 8, 9, 2, 3, 10, 11, 16, 17, 24, 25, 18, 19, 26, 27, 4, 5, 12, 13, 6, 7, 14, 15, 20, 21, 28, 29, 22, 23, 30, 31,
    32, 33, 40, 41, 34, 35, 42, 43, 48, 49, 56, 57, 50, 51, 58, 59, 36, 37, 44, 45, 38, 39, 46, 47, 52, 53, 60, 61, 54, 55, 62, 63,
];

fn texture_format(name: &str) -> R<u32> {
    let all = ["RGBA8", "RGB8", "RGBA5551", "RGB565", "RGBA4", "LA8", "HiLo8", "L8", "A8", "LA4", "L4", "A4", "ETC1", "ETC1A4"];
    all.iter().position(|&n| n == name).map(|i| i as u32).ok_or_else(|| format!("Requested value '{name}' was not found."))
}

/// new H3DTexture(Name, Img, Format)
fn new_texture(g: &mut Graph, name: &str, img: &(u32, u32, Vec<u8>), fmt: u32) -> R<Id> {
    // H3DTextureImpl: sides rounded down to powers of two, the picture resized with ImageSharp's Lanczos3
    let (w0, h0, px0) = img;
    let p2 = |v: u32| if v.is_power_of_two() { v } else { v.next_power_of_two() >> 1 };
    let (w, h) = (&p2(*w0), &p2(*h0));
    let resized;
    let px = if (w, h) != (w0, h0) {
        resized = super::imagesharp::resize_lanczos3(*w0 as usize, *h0 as usize, px0, *w as usize, *h as usize);
        &resized
    } else {
        px0
    };
    if fmt != 0 { return Err("only RGBA8 textures are ported".into()); }
    if w % 8 != 0 || h % 8 != 0 { return Err("Index was outside the bounds of the array.".into()); }
    let (w, h) = (*w as usize, *h as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    for ty in (0..h).step_by(8) {
        for tx in (0..w).step_by(8) {
            for &s in &SWIZZLE {
                let (x, y) = (s & 7, s >> 3);
                let o = (tx + x + (ty + y) * w) * 4;
                out.extend_from_slice(&[px[o + 3], px[o + 2], px[o + 1], px[o]]);
            }
        }
    }
    let raw = g.new_bytes(out);
    let t = g.new_obj(Cls::Texture);
    for f in ["Texture0Commands", "Texture1Commands", "Texture2Commands"] { g.set(t, f, V::Null); }
    g.set(t, "_Format", V::U8(fmt as u8));
    g.set(t, "MipmapSize", V::U8(1));
    g.set(t, "_Name", V::Str(Rc::from(name)));
    *g.ext_mut(t) = Ext::Texture(Box::new(TextureExt { faces: [Some(raw), None, None, None, None, None], width: w as i32, height: h as i32 }));
    Ok(t)
}

// ------------------------------------------------------------------ helpers

fn root_dict(g: &Graph, root: Id, f: &str) -> Id { g.get(root, f).id().unwrap() }
fn models(g: &Graph, root: Id) -> Vec<Id> { dict_items(g, root_dict(g, root, "Models")) }
fn model_at(g: &Graph, root: Id, mi: usize) -> R<Id> {
    models(g, root).get(mi).copied().ok_or_else(|| "Index was out of range. Must be non-negative and less than the size of the collection.".into())
}
fn vec3(v: &V) -> [f32; 3] { if let V::Vec3(a) = v { *a } else { [0.0; 3] } }
fn v3(j: &J) -> R<[f32; 3]> { let a = j.arr()?; Ok([a[0].f()?, a[1].f()?, a[2].f()?]) }
fn bone_local(g: &Graph, b: Id) -> M4 { num::bone_local(vec3(g.get(b, "Scale")), vec3(g.get(b, "Rotation")), vec3(g.get(b, "Translation"))) }
/// InverseTransform.ToMatrix4x4: the full matrix kept by Matrix3x4(Matrix4x4), else 12 floats + (0, 0, 0, 1)
fn inv_full(g: &Graph, b: Id) -> M4 {
    if let Ext::FullMatrix(m) = g.ext(b) { return **m; }
    if let V::M34(a) = g.get(b, "InverseTransform") { num::from34(a) } else { num::IDENTITY }
}
fn set_inverse(g: &mut Graph, b: Id, m: M4) {
    g.set(b, "InverseTransform", V::M34(Box::new(num::to34(&m))));
    *g.ext_mut(b) = Ext::FullMatrix(Box::new(m));
}
/// new H3DBone()
fn new_bone(g: &mut Graph) -> Id {
    let b = g.new_obj(Cls::Bone);
    set_inverse(g, b, num::IDENTITY);
    b
}
/// H3DBone.Flags setter (bits 16..18 are the billboard mode and stay)
fn set_bone_flags(g: &mut Graph, b: Id, v: u32) {
    let old = g.get(b, "_Flags").as_u32();
    g.set(b, "_Flags", V::U32((v & !(7 << 16)) | (old & (7 << 16))));
}

#[derive(Clone, Copy, Default)]
struct Vtx { pos: [f32; 4], nrm: [f32; 4], col: [f32; 4], uv: [f32; 4], idx: [i32; 4], w: [f32; 4] }

/// (name, format, elements, scale)
type A = (u32, u32, i32, f32);

fn stride(attrs: &[A]) -> i32 {
    let mut s = 0;
    for a in attrs {
        if a.1 != 1 && a.1 != 0 { s += s & 1; }
        let mut size = a.2;
        if a.1 == 2 { size <<= 1; }
        if a.1 == 3 { size <<= 2; }
        s += size;
    }
    s + (s & 1)
}

/// VerticesConverter.GetBuffer
fn vertex_buffer(verts: &[Vtx], attrs: &[A], stride: i32) -> Vec<u8> {
    let mut w = super::ser::Stream::default();
    for v in verts {
        let pos = w.pos;
        let (mut bi, mut wi) = (0, 0);
        for a in attrs {
            if a.1 != 0 && a.1 != 1 { w.pos += w.pos & 1; }
            for i in 0..a.2 as usize {
                let x = match a.0 {
                    0 => v.pos[i], 1 => v.nrm[i], 3 => v.col[i], 4 => v.uv[i],
                    7 => { bi += 1; v.idx[bi - 1] as f32 }
                    8 => { wi += 1; v.w[wi - 1] }
                    _ => 0.0,
                };
                let mut x = x / a.3;
                if a.1 != 3 && a.0 != 7 { x = num::round_even(x); }
                match a.1 {
                    0 => w.u8((x as i32) as i8 as u8),
                    1 => w.u8((x as i32) as u8),
                    2 => w.u16((x as i32) as i16 as u16),
                    _ => w.f32(x),
                }
            }
        }
        while w.pos < pos + stride as usize { w.u8(0); }
    }
    w.buf
}

fn set_attrs(g: &mut Graph, mesh: Id, attrs: &[A], stride_: i32, raw: Vec<u8>) {
    let rid = g.new_bytes(raw);
    let Ext::Mesh(m) = g.ext_mut(mesh) else { unreachable!() };
    m.attributes = attrs.iter().map(|a| Attr { name: a.0, format: a.1, elements: a.2, scale: a.3 }).collect();
    m.fixed.retain(|f| !attrs.iter().any(|a| a.0 == f.name));
    m.vertex_stride = stride_;
    m.raw_buffer = Some(rid);
}

/// H3DSubMesh.BoneIndices setter
fn set_bone_indices(g: &mut Graph, sub: Id, v: &[u16]) -> R<()> {
    if v.len() > 20 { return Err("BoneIndices: more than 20".into()); }
    let bi = g.get(sub, "_BoneIndices").id().unwrap();
    if v.len() < 20 {
        if let Seq::U16(a) = g.seq_mut(bi) { a[..v.len()].copy_from_slice(v); }
    } else {
        let n = g.new_u16s(v.to_vec());
        g.set(sub, "_BoneIndices", V::N(n));
    }
    g.set(sub, "BoneIndicesCount", V::U16(v.len() as u16));
    Ok(())
}
fn set_indices(g: &mut Graph, sub: Id, idx: &[u16]) {
    let n = g.new_u16s(idx.to_vec());
    if let Ext::SubMesh(s) = g.ext_mut(sub) { s.indices = Some(n); }
}

/// BchBuild build <spec.json> <out.bch>: the stdout line and the BCH bytes
pub fn build(spec_text: &str) -> R<(Vec<u8>, String)> {
    let spec = J::parse(spec_text)?;
    let donor = spec.req("donor")?.s()?.to_string();
    let donor_bytes = std::fs::read(&donor).map_err(|e| format!("{donor}: {e}"))?;
    let mut g = Graph::default();
    let root = super::de::open(&donor_bytes, &mut g)?;
    let mi = match spec.get("model") { Some(m) => m.i()? as usize, None => 0 };
    let model = model_at(&g, root, mi)?;
    let fresh = |g: &mut Graph| -> R<Id> { let r = super::de::open(&donor_bytes, g)?; model_at(g, r, mi) };

    let textures = root_dict(&g, root, "Textures");
    if !spec.flag("keep_textures")? { dict_clear(&mut g, textures); }
    for t in spec.req("textures")?.arr()? {
        let img = load_png(t.req("png")?.s()?)?;
        let fmt = texture_format(match t.get("format") { Some(f) => f.s()?, None => "RGBA8" })?;
        let name = t.req("name")?.s()?;
        if let Some(old) = dict_get(&g, textures, name) { dict_remove(&mut g, textures, old); }
        let tex = new_texture(&mut g, name, &img, fmt)?;
        dict_add(&mut g, textures, tex);
    }

    let mut new_mats = vec![];
    for m in spec.req("materials")?.arr()? {
        let fm = fresh(&mut g)?;
        let mats = g.get(fm, "Materials").id().unwrap();
        let tpl = m.req("template")?.s()?;
        let mat = dict_get(&g, mats, tpl).ok_or_else(|| format!("no material {tpl} in the donor"))?;
        g.set(mat, "_Name", V::Str(Rc::from(m.req("name")?.s()?)));
        g.set(mat, "Texture0Name", V::Str(Rc::from(m.req("tex0")?.s()?)));
        if let Some(t1) = m.get("tex1") { g.set(mat, "Texture1Name", V::Str(Rc::from(t1.s()?))); }
        let mappers = g.list_ids(g.get(mat, "TextureMappers").id().unwrap());
        if m.flag("nearest")? {
            for &tm in &mappers {
                g.set(tm, "MagFilter", V::U8(0));
                g.set(tm, "MinFilter", V::U8(0));
            }
        }
        if m.get("wrap").map(|w| w.s().ok() == Some("repeat")).unwrap_or(false) {
            g.set(mappers[0], "_WrapU", V::U8(2));
            g.set(mappers[0], "_WrapV", V::U8(2));
        }
        let params = g.get(mat, "MaterialParams").id().unwrap();
        if let Some(at) = m.get("alpha_test").filter(|a| a.is_num()) {
            let r = at.i()? as u8;
            let Ext::Params(p) = g.ext_mut(params) else { unreachable!() };
            p.alpha_test = 1 | (6 << 4) | ((r as u32) << 8);
        }
        if m.flag("unlit")? {
            let f = g.get(params, "Flags").as_u32() as u16;
            g.set(params, "Flags", V::U16(f & !((1 << 4) | 1)));
            let Ext::Params(p) = g.ext_mut(params) else { unreachable!() };
            let s0 = &mut p.stages[0];
            s0.source &= !0xff;
            s0.combiner &= !0xf;
        }
        if let Some(cu) = m.get("cull") {
            let Ext::Params(p) = g.ext_mut(params) else { unreachable!() };
            p.face_culling = if cu.s()? == "none" { 0 } else { 2 };
        }
        new_mats.push(mat);
    }
    let mats = g.get(model, "Materials").id().unwrap();
    if !spec.flag("keep_materials")? { dict_clear(&mut g, mats); }
    for mat in new_mats {
        let name = name_of(&g, mat).unwrap_or_else(|| Rc::from(""));
        if let Some(old) = dict_get(&g, mats, &name) { dict_remove(&mut g, mats, old); }
        dict_add(&mut g, mats, mat);
    }

    let skel = g.get(model, "Skeleton").id().unwrap();
    if let Some(sk) = spec.get("skeleton") {
        dict_clear(&mut g, skel);
        for b in sk.arr()? {
            let bone = new_bone(&mut g);
            g.set(bone, "_Name", V::Str(Rc::from(b.req("name")?.s()?)));
            g.set(bone, "ParentIndex", V::I16(b.req("parent")?.i()? as i16));
            g.set(bone, "Translation", V::Vec3(v3(b.req("t")?)?));
            g.set(bone, "Rotation", V::Vec3(match b.get("r") { Some(r) => v3(r)?, None => [0.0; 3] }));
            g.set(bone, "Scale", V::Vec3(match b.get("s") { Some(s) => v3(s)?, None => [1.0; 3] }));
            dict_add(&mut g, skel, bone);
        }
        let bones = dict_items(&g, skel);
        let mut world = vec![[0f32; 16]; bones.len()];
        for (i, &b) in bones.iter().enumerate() {
            let p = g.get(b, "ParentIndex").as_u32() as i16;
            let l = bone_local(&g, b);
            world[i] = if p >= 0 { num::mul(&l, world.get(p as usize).ok_or("parent index out of range")?) } else { l };
            set_inverse(&mut g, b, num::invert(&world[i]));
        }
    }

    if let Some(ab) = spec.get("append_bones") {
        for b in ab.arr()? {
            let name = b.req("name")?.s()?;
            let old = dict_find(&g, skel, name);
            if old >= 0 {
                let ob = dict_items(&g, skel)[old as usize];
                g.set(ob, "_Name", V::Str(Rc::from(format!("{name}_old"))));
                dict_readd(&mut g, skel);
            }
            let bone = new_bone(&mut g);
            g.set(bone, "_Name", V::Str(Rc::from(name)));
            let pname = b.req("parent")?.s()?;
            let pi = dict_find(&g, skel, pname) as i16;
            g.set(bone, "ParentIndex", V::I16(pi));
            if pi < 0 { return Err(format!("no parent bone {pname}")); }
            g.set(bone, "Translation", V::Vec3(v3(b.req("t")?)?));
            g.set(bone, "Rotation", V::Vec3(match b.get("r") { Some(r) => v3(r)?, None => [0.0; 3] }));
            let s = match b.get("s") { Some(s) => v3(s)?, None => [1.0; 3] };
            g.set(bone, "Scale", V::Vec3(s));
            let flags = if s == [1.0; 3] { (1 << 23) | (1 << 25) } else if s[0] == s[1] && s[1] == s[2] { 1 << 23 } else { 0 };
            set_bone_flags(&mut g, bone, flags);
            dict_add(&mut g, skel, bone);
            let parent = dict_items(&g, skel)[pi as usize];
            let world_parent = num::invert(&inv_full(&g, parent));
            let w = num::mul(&bone_local(&g, bone), &world_parent);
            set_inverse(&mut g, bone, num::invert(&w));
        }
    }

    if let Some(bs) = spec.get("bone_scale") {
        for (n, v) in bs.obj()? {
            if let Some(b) = dict_get(&g, skel, n) {
                let x = v.f()?;
                g.set(b, "Scale", V::Vec3([x, x, x]));
            }
        }
    }

    let keep_meshes = spec.flag("keep_meshes")?;
    let append = spec.flag("append_meshes")?;
    if !keep_meshes || append {
        let templates = g.list_ids(g.get(model, "Meshes").id().unwrap());
        if !append { clear_meshes(&mut g, model); }
        // of a cleared model, the meshes that stay as they are
        for k in spec.get("keep").map(|k| k.arr()).transpose()?.into_iter().flatten() {
            let mesh = *templates.get(k.i()? as usize).ok_or("keep out of range")?;
            add_mesh(&mut g, model, mesh)?;
        }
        for m in spec.req("meshes")?.arr()? {
            let smooth = m.get("skin").map(|s| s.s().ok() == Some("smooth")).unwrap_or(false);
            let mut verts = vec![];
            let mut palette: Vec<u16> = vec![];
            let mut pal = |b: u16| -> i32 {
                match palette.iter().position(|&x| x == b) { Some(i) => i as i32, None => { palette.push(b); palette.len() as i32 - 1 } }
            };
            for v in m.req("verts")?.arr()? {
                let a = v.arr()?;
                let f = |i: usize| -> R<f32> { a.get(i).ok_or("vertex too short")?.f() };
                let mut pv = Vtx { pos: [f(0)?, f(1)?, f(2)?, 1.0], uv: [f(3)?, f(4)?, 0.0, 0.0], nrm: [f(5)?, f(6)?, f(7)?, 0.0], col: [f(8)?, f(9)?, f(10)?, f(11)?], ..Default::default() };
                if smooth {
                    if a.len() >= 16 {
                        let (b0, w0, b1, w1) = (a[12].i()? as u16, f(13)?, a[14].i()? as u16, f(15)?);
                        let p0 = pal(b0);
                        let p1 = if w1 == 0.0 { p0 } else { pal(b1) };
                        pv.idx[0] = p0;
                        pv.w[0] = w0;
                        pv.idx[1] = p1;
                        pv.w[1] = w1;
                    } else {
                        let p = pal(a.get(12).ok_or("vertex too short")?.i()? as u16);
                        pv.idx[0] = p;
                        pv.w[0] = 1.0;
                        pv.idx[1] = p;
                        pv.w[1] = 0.0;
                    }
                }
                verts.push(pv);
            }
            let idx: Vec<u16> = m.req("tris")?.arr()?.iter().map(|x| x.i().map(|i| i as u16)).collect::<R<_>>()?;
            if palette.len() > 20 { return Err("more than 20 bones in one mesh".into()); }
            let mesh;
            if !smooth {
                let tpl = match m.get("template_mesh") { Some(t) => t.i()? as usize, None => 1 };
                let fm = fresh(&mut g)?;
                mesh = *g.list_ids(g.get(fm, "Meshes").id().unwrap()).get(tpl).ok_or("template_mesh out of range")?;
                let attrs: Vec<A> = vec![(0, 3, 3, 1.0), (4, 2, 2, 1.0 / 1024.0), (1, 0, 3, 1.0 / 127.0), (3, 1, 4, 1.0 / 255.0)];
                let raw = vertex_buffer(&verts, &attrs, 24);
                set_attrs(&mut g, mesh, &attrs, 24, raw);
                let sub0 = *g.list_ids(g.get(mesh, "SubMeshes").id().unwrap()).first().ok_or("template mesh without submeshes")?;
                set_indices(&mut g, sub0, &idx);
                if let Some(fb) = m.get("bone") { set_bone_indices(&mut g, sub0, &[fb.i()? as u16])?; }
            } else {
                let tpl = match m.get("template_mesh") { Some(t) => t.i()? as usize, None => 0 };
                let fm = fresh(&mut g)?;
                mesh = *g.list_ids(g.get(fm, "Meshes").id().unwrap()).get(tpl).ok_or("template_mesh out of range")?;
                let mut attrs: Vec<A> = vec![(0, 3, 3, 1.0), (1, 2, 3, 1.0 / 32767.0), (4, 2, 2, 1.0 / 1024.0), (7, 1, 2, 1.0), (8, 1, 2, 0.01)];
                // a template with colours per vertex has no fixed colour, the mesh would be black without them
                if m.flag("vertex_color")? && matches!(g.ext(mesh), Ext::Mesh(e) if e.attributes.iter().any(|a| a.name == 3)) {
                    attrs.insert(2, (3, 1, 4, 1.0 / 255.0));
                }
                for pv in verts.iter_mut() {
                    if pv.w[1] == 0.0 && pv.w[0] == 1.0 { pv.idx[1] = pv.idx[0]; }
                }
                let st = stride(&attrs);
                let raw = vertex_buffer(&verts, &attrs, st);
                set_attrs(&mut g, mesh, &attrs, st, raw);
                let subs = g.get(mesh, "SubMeshes").id().unwrap();
                let s0 = *g.list_ids(subs).first().ok_or("template mesh without submeshes")?;
                set_indices(&mut g, s0, &idx);
                set_bone_indices(&mut g, s0, &palette)?;
                let l = g.new_seq(Ty::List(El::Obj(Cls::SubMesh)), Seq::Vals(vec![V::N(s0)]));
                g.set(mesh, "SubMeshes", V::N(l));
            }
            let tpl = *templates.get(match m.get("template_mesh") { Some(t) => t.i()? as usize, None => 0 }).ok_or("template_mesh out of range")?;
            let mi_ = dict_find(&g, mats, m.req("material")?.s()?);
            g.set(mesh, "MaterialIndex", V::U16(mi_ as u16));
            let node = match m.get("node") { Some(n) => n.i()? as u16, None => g.get(tpl, "NodeIndex").as_u32() as u16 };
            g.set(mesh, "NodeIndex", V::U16(node));
            let tkey = g.get(tpl, "Key").as_u32() as i32;
            let layer = match m.get("layer") { Some(l) => l.i()?, None => (tkey >> 8) & 3 };
            let mut key = g.get(mesh, "Key").as_u32() as i32;
            key = (key & !(3 << 8)) | (layer << 8);
            let prio = match m.get("priority") { Some(p) => p.i()?, None => tkey & 0xff };
            key = (key & !0xff) | prio;
            g.set(mesh, "Key", V::U16(key as u16));
            let mut c = [0f32; 3];
            for v in &verts {
                c[0] += v.pos[0];
                c[1] += v.pos[1];
                c[2] += v.pos[2];
            }
            let center = if verts.is_empty() { [0.0; 3] } else { let n = verts.len() as f32; [c[0] / n, c[1] / n, c[2] / n] };
            g.set(mesh, "MeshCenter", V::Vec3(center));
            add_mesh(&mut g, model, mesh)?;
        }
    }
    if spec.flag("clear_other_models")? {
        for (k, m) in models(&g, root).into_iter().enumerate() {
            if k != mi { clear_meshes(&mut g, m); }
        }
    }
    let out = super::ser::save(&mut g, root)?;
    let count = |l: Id| g.seq(l).len();
    let line = format!(
        "{} meshes, {} materials, {} textures, {} bones",
        count(g.get(model, "Meshes").id().unwrap()),
        dict_items(&g, mats).len(),
        dict_items(&g, textures).len(),
        dict_items(&g, skel).len()
    );
    Ok((out, line))
}

fn quantization(name: &str) -> R<u8> {
    let all = ["Hermite128", "Hermite64", "Hermite48", "UnifiedHermite96", "UnifiedHermite48", "UnifiedHermite32", "StepLinear64", "StepLinear32", "Constant"];
    all.iter().position(|&n| n == name).map(|i| i as u8).ok_or_else(|| format!("Requested value '{name}' was not found."))
}

fn kfs_mut(g: &mut Graph, id: Id) -> &mut Vec<KeyFrame> { if let Ext::Kfg(k) = g.ext_mut(id) { k } else { unreachable!() } }
fn groups_of(g: &Graph, id: Id) -> Vec<Id> { if let Ext::Groups(v) = g.ext(id) { v.clone() } else { vec![] } }

/// BchBuild anims <motion.bch> <spec.json> <out.bch>
pub fn anims(motion: &[u8], spec_text: &str) -> R<(Vec<u8>, String)> {
    let spec = J::parse(spec_text)?;
    let mut g = Graph::default();
    let root = super::de::open(motion, &mut g)?;
    let keep: Vec<String> = match spec.get("keep") { Some(k) => k.arr()?.iter().map(|x| x.s().map(str::to_string)).collect::<R<_>>()?, None => vec![] };
    let clips = spec.req("clips")?;
    let inplace = spec.flag("inplace")?;
    let quant = match spec.get("quant") { Some(q) => quantization(q.s()?)?, None => 0 };
    let anims = dict_items(&g, root_dict(&g, root, "SkeletalAnimations"));
    let mut done = 0;
    for &a in &anims {
        let aname = name_of(&g, a).map(|s| s.to_string()).unwrap_or_default();
        let Some(cs) = clips.get(&aname) else { continue };
        let els = g.get(a, "Elements").id().unwrap();
        let old = g.list_ids(els);
        let content = |g: &Graph, e: Id| g.get(e, "_Content").id().filter(|&c| g.cls(c) == Some(Cls::AnimTransform));
        if !inplace {
            let kept: Vec<V> = old.iter().filter(|&&e| name_of(&g, e).map(|n| keep.iter().any(|k| **k == *n)).unwrap_or(false)).map(|&e| V::N(e)).collect();
            *g.seq_mut(els) = Seq::Vals(kept);
        }
        let frames = g.get(a, "FramesCount").f32();
        for (bone, chans) in cs.obj()? {
            let hit = if inplace { old.iter().copied().find(|&e| name_of(&g, e).as_deref() == Some(bone.as_str()) && content(&g, e).is_some()) } else { None };
            let t = match hit { Some(e) => content(&g, e).unwrap(), None => g.new_obj(Cls::AnimTransform) };
            let gs = groups_of(&g, t);
            let names = ["sx", "sy", "sz", "rx", "ry", "rz", "tx", "ty", "tz"];
            if hit.is_some() { for &k in &gs { kfs_mut(&mut g, k).clear(); } }
            for (ch, vals) in chans.obj()? {
                let gi = names.iter().position(|n| n == ch).ok_or_else(|| format!("The given key '{ch}' was not present in the dictionary."))?;
                let k = gs[gi];
                kfs_mut(&mut g, k).clear();
                let ks: Vec<(f32, f32)> = vals.arr()?.iter().map(|p| -> R<(f32, f32)> { let p = p.arr()?; Ok((p[0].f()?, p[1].f()?)) }).collect::<R<_>>()?;
                if ks.iter().all(|x| x.1 == ks[0].1) {
                    kfs_mut(&mut g, k).push(KeyFrame { frame: 0.0, value: ks[0].1, in_slope: 0.0, out_slope: 0.0 });
                    g.set(k, "InterpolationType", V::U8(0));
                    g.set(k, "Quantization", V::U8(0));
                    continue;
                }
                g.set(k, "InterpolationType", V::U8(2));
                g.set(k, "Quantization", V::U8(quant));
                g.set(k, "StartFrame", V::F32(0.0));
                g.set(k, "EndFrame", V::F32(frames));
                g.set(k, "PreRepeat", V::U8(0));
                g.set(k, "PostRepeat", V::U8(0));
                let mut out = vec![];
                for i in 0..ks.len() {
                    let (i0, i1) = (i.saturating_sub(1), (i + 1).min(ks.len() - 1));
                    let slope = if i1 == i0 { 0.0 } else { (ks[i1].1 - ks[i0].1) / (ks[i1].0 - ks[i0].0) };
                    out.push(KeyFrame { frame: ks[i].0, value: ks[i].1, in_slope: slope, out_slope: slope });
                }
                *kfs_mut(&mut g, k) = out;
            }
            if hit.is_none() {
                let e = g.new_obj(Cls::Elem);
                g.set(e, "_Name", V::Str(Rc::from(bone.as_str())));
                g.set(e, "TargetType", V::U16(0));
                g.set(e, "PrimitiveType", V::U16(4));
                g.set(e, "_Content", V::N(t));
                if let Seq::Vals(v) = g.seq_mut(els) { v.push(V::N(e)); }
            }
        }
        let mut ci: u16 = 0;
        for e in g.list_ids(els) {
            let Some(t) = content(&g, e) else { continue };
            for k in groups_of(&g, t) {
                let n = if let Ext::Kfg(x) = g.ext(k) { x.len() } else { 0 };
                if n > 0 {
                    let v = if n > 1 { ci += 1; ci - 1 } else { 0 };
                    g.set(k, "CurveIndex", V::U16(v));
                }
            }
        }
        g.set(a, "CurvesCount", V::U16(ci));
        done += 1;
    }
    let out = super::ser::save(&mut g, root)?;
    Ok((out, format!("{done} of {} clips replaced", anims.len())))
}

/// BchBuild retex <in.bch> <png> <out.bch> [format]
pub fn retex(bch: &[u8], png_path: &str, format: &str) -> R<(Vec<u8>, String)> {
    let mut g = Graph::default();
    let root = super::de::open(bch, &mut g)?;
    let fmt = texture_format(format)?;
    let textures = root_dict(&g, root, "Textures");
    let names: Vec<Rc<str>> = dict_items(&g, textures).iter().map(|&t| name_of(&g, t).unwrap_or_else(|| Rc::from(""))).collect();
    for n in &names {
        let img = load_png(png_path)?;
        let old = dict_get(&g, textures, n).ok_or_else(|| format!("no texture {n}"))?;
        dict_remove(&mut g, textures, old);
        let t = new_texture(&mut g, n, &img, fmt)?;
        dict_add(&mut g, textures, t);
    }
    let out = super::ser::save(&mut g, root)?;
    Ok((out, format!("{} textures", names.len())))
}
