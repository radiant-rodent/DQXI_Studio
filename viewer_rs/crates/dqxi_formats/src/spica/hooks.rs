//! SPICA's ICustomSerialization / ICustomSerializeCmd implementations of the H3D classes the game uses.

use std::rc::Rc;

use super::de::{De, R};
use super::graph::*;
use super::pica::{reg, Reader, Writer, F24};
use super::schema::{Cls, T};
use super::ser::{Ser, CONTENTS, RAW_DATA, STRINGS};

const SEC_RAW_TEXTURE: u32 = 5;
const SEC_RAW_VERTEX: u32 = 6;
const SEC_RAW_INDEX16: u32 = 7;
const SEC_RAW_INDEX8: u32 = 8;
const SEC_BASE_ADDRESS: u32 = 14;

fn node_of(v: &V, what: &str) -> R<Id> { v.id().ok_or_else(|| format!("{what} is null")) }

fn u32s_of(g: &Graph, v: &V, what: &str) -> R<Vec<u32>> { Ok(g.u32s(node_of(v, what)?).to_vec()) }

fn mesh_ext(g: &mut Graph, id: Id) -> &mut MeshExt { if let Ext::Mesh(m) = g.ext_mut(id) { m } else { unreachable!() } }
fn sub_ext(g: &Graph, id: Id) -> &SubMeshExt { if let Ext::SubMesh(m) = g.ext(id) { m } else { unreachable!() } }
fn params_ext(g: &Graph, id: Id) -> &ParamsExt { if let Ext::Params(p) = g.ext(id) { p } else { unreachable!() } }
fn params_ext_mut(g: &mut Graph, id: Id) -> &mut ParamsExt { if let Ext::Params(p) = g.ext_mut(id) { p } else { unreachable!() } }
fn kfs(g: &Graph, id: Id) -> &Vec<KeyFrame> { if let Ext::Kfg(k) = g.ext(id) { k } else { unreachable!() } }
fn groups(g: &Graph, id: Id) -> Vec<Id> { if let Ext::Groups(v) = g.ext(id) { v.clone() } else { unreachable!() } }

fn max_index(g: &Graph, indices: Option<Id>) -> i32 {
    match indices { Some(i) => match g.seq(i) { Seq::U16(v) => v.iter().map(|&x| x as i32).max().unwrap_or(0), _ => 0 }, None => 0 }
}

fn i32_of(v: &V) -> i32 { if let V::I32(x) = v { *x } else { 0 } }
fn rgba_u32(v: &V) -> u32 { if let V::Rgba(b) = v { u32::from_le_bytes(*b) } else { 0 } }

// ====================================================================================== deserialize

pub fn deserialize(de: &mut De, id: Id, c: Cls) -> R<()> {
    match c {
        Cls::Tree => de_tree(de, id),
        Cls::Model => de_model(de, id),
        Cls::Mesh => de_mesh(de, id),
        Cls::SubMesh => de_submesh(de, id),
        Cls::CullFace => {
            let addr = de.g.get(id, "BufferAddress").as_u32();
            let count = de.g.get(id, "BufferCount").as_u32();
            let back = de.pos;
            de.pos = (addr & 0x7fff_ffff) as usize;
            let mut v = Vec::with_capacity(count as usize);
            for _ in 0..count { v.push(if addr >> 31 != 0 { de.u16()? } else { de.u8()? as u16 }); }
            de.pos = back;
            *de.g.ext_mut(id) = Ext::CullFace(v);
            Ok(())
        }
        Cls::Material => de_material(de, id),
        Cls::MatParams => de_params(de, id),
        Cls::Texture => de_texture(de, id),
        Cls::LutSampler => {
            let cmds = u32s_of(de.g, de.g.get(id, "Commands"), "H3DLUTSampler.Commands")?;
            let r = Reader::new(&cmds)?;
            let mut table = Box::new([0f32; 256]);
            let mut index = 0usize;
            for c in &r.cmds {
                if c.reg == reg::LIGHTING_LUT_INDEX {
                    index = (c.params[0] & 0xff) as usize;
                } else if (reg::LIGHTING_LUT_DATA0..=reg::LIGHTING_LUT_DATA7).contains(&c.reg) {
                    for &p in &c.params {
                        if index >= 256 { return Err("LUT table index out of range".into()); }
                        table[index] = (p & 0xfff) as f32 / 0xfff as f32;
                        index += 1;
                    }
                }
            }
            *de.g.ext_mut(id) = Ext::Lut(table);
            Ok(())
        }
        Cls::Utf16 => {
            let mut units = vec![];
            loop {
                let u = de.u16()?;
                if u == 0 { break; }
                units.push(u);
            }
            *de.g.ext_mut(id) = Ext::Utf16(Some(String::from_utf16_lossy(&units)));
            Ok(())
        }
        Cls::Kfg => de_kfg(de, id),
        Cls::AnimFloat | Cls::AnimVec2 | Cls::AnimVec3 | Cls::AnimRgba => {
            let mut gs = groups(de.g, id);
            let flags = de.u32()?;
            let mut position = de.pos;
            let (mut cm, mut nm) = (1u32, 1u32 << 8);
            for g in gs.iter_mut() {
                de.pos = position;
                position += 4;
                if flags & nm == 0 { *g = read_group(de, flags & cm != 0)?; }
                cm <<= 1;
                nm <<= 1;
            }
            *de.g.ext_mut(id) = Ext::Groups(gs);
            Ok(())
        }
        Cls::AnimTransform => {
            let mut gs = groups(de.g, id);
            let flags = de.g.get(id, "Flags").as_u32();
            let mut position = de.pos;
            let (mut cm, mut nm) = (1u32 << 6, 1u32 << 16);
            for g in gs.iter_mut() {
                de.pos = position;
                position += 4;
                if flags & nm == 0 { *g = read_group(de, flags & cm != 0)?; }
                cm <<= 1;
                nm <<= 1;
                if cm == 1 << 12 { cm <<= 1; }
            }
            *de.g.ext_mut(id) = Ext::Groups(gs);
            Ok(())
        }
        Cls::Elem => {
            if de.rev <= 0x21 {
                let mut t = de.g.get(id, "TargetType").as_u32() as u16;
                if t >= 33 { t += 1; }
                if t >= 34 { t += 1; }
                if t >= 38 { t += 1; }
                de.g.set(id, "TargetType", V::U16(t));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn de_tree(de: &mut De, id: Id) -> R<()> {
    let name_field = &Cls::TreeNode.info().fields[3];
    let mut nodes = vec![];
    let mut names = vec![];
    let (mut max, mut index) = (0usize, 0usize);
    loop {
        let i = index;
        index += 1;
        if i > max { break; }
        let ref_bit = de.u32()?;
        let left = de.u16()?;
        let right = de.u16()?;
        let name = de.read_reference(T::Str, Some(name_field))?.str().cloned();
        max = max.max(left as usize).max(right as usize);
        if !nodes.is_empty() { names.push(name.clone()); }
        nodes.push(TreeNode { ref_bit, left, right, name });
    }
    *de.g.ext_mut(id) = Ext::Tree(Box::new(Tree { nodes, names, rebuild: false }));
    Ok(())
}

fn de_model(de: &mut De, id: Id) -> R<()> {
    let pos = de.pos;
    let meshes = de.g.list_ids(node_of(de.g.get(id, "Meshes"), "H3DModel.Meshes")?);
    for (i, &m) in meshes.iter().enumerate() {
        let subs = de.g.seq(node_of(de.g.get(m, "SubMeshes"), "H3DMesh.SubMeshes")?).len();
        if subs == 0 {
            let cullings = de.g.list_ids(node_of(de.g.get(id, "SubMeshCullings"), "SubMeshCullings")?);
            let culling = *cullings.get(i).ok_or("SubMeshCullings index out of range")?;
            let faces = de.g.list_ids(node_of(de.g.get(culling, "SubMeshes"), "SubMeshCulling.SubMeshes")?);
            let mut mx = 0u16;
            for f in faces {
                let Ext::CullFace(ix) = de.g.ext(f) else { unreachable!() };
                mx = mx.max(*ix.iter().max().ok_or("Sequence contains no elements")?);
            }
            let (addr, stride) = { let e = mesh_ext(de.g, m); (e.buffer_address, e.vertex_stride) };
            let back = de.pos;
            de.pos = addr as usize;
            let raw = de.read_bytes_upto(((mx as i32 + 1) * stride).max(0) as usize);
            de.pos = back;
            let rid = de.g.new_bytes(raw);
            mesh_ext(de.g, m).raw_buffer = Some(rid);
        }
    }
    de.pos = pos;
    Ok(())
}

fn de_mesh(de: &mut De, id: Id) -> R<()> {
    let cmds = u32s_of(de.g, de.g.get(id, "EnableCommands"), "H3DMesh.EnableCommands")?;
    let r = Reader::new(&cmds)?;
    let (mut buffer_address, mut formats, mut attrs, mut perm) = (0u32, 0u64, 0u64, 0u64);
    let (mut stride, mut total, mut fixed_index) = (0i32, 0i32, 0usize);
    let mut fixed = [F24::default(); 12];
    for c in &r.cmds {
        let p = c.params[0];
        match c.reg {
            reg::ATTRIBBUFFERS_FORMAT_LOW => formats |= p as u64,
            reg::ATTRIBBUFFERS_FORMAT_HIGH => formats |= (p as u64) << 32,
            reg::ATTRIBBUFFER0_OFFSET => buffer_address = p,
            reg::ATTRIBBUFFER0_CONFIG1 => attrs |= p as u64,
            reg::ATTRIBBUFFER0_CONFIG2 => {
                attrs |= ((p & 0xffff) as u64) << 32;
                stride = (p >> 16) as u8 as i32;
            }
            reg::FIXEDATTRIB_INDEX => fixed_index = p as usize,
            reg::FIXEDATTRIB_DATA0 | reg::FIXEDATTRIB_DATA1 | reg::FIXEDATTRIB_DATA2 => {
                let f = fixed.get_mut(fixed_index).ok_or("fixed attribute index out of range")?;
                match c.reg { reg::FIXEDATTRIB_DATA0 => f.w0 = p, reg::FIXEDATTRIB_DATA1 => f.w1 = p, _ => f.w2 = p }
            }
            reg::VSH_NUM_ATTR => total = p as i32 + 1,
            reg::VSH_ATTRIBUTES_PERMUTATION_LOW => perm |= p as u64,
            reg::VSH_ATTRIBUTES_PERMUTATION_HIGH => perm |= (p as u64) << 32,
            _ => {}
        }
    }
    let mut attributes = vec![];
    let mut fixed_attrs = vec![];
    for index in 0..total.max(0) as u32 {
        if formats.wrapping_shr(48 + index) & 1 != 0 {
            let f = fixed.get(index as usize).ok_or("fixed attribute index out of range")?;
            fixed_attrs.push(FixedAttr { name: (perm.wrapping_shr(index * 4) & 0xf) as u32, words: [f.w0, f.w1, f.w2] });
        } else {
            let pi = (attrs.wrapping_shr(index * 4) & 0xf) as u32;
            let name = (perm.wrapping_shr(pi * 4) & 0xf) as u32;
            let fmt = (formats.wrapping_shr(pi * 4) & 0xf) as u32;
            let u7 = r.vtx_uniform(7);
            let u8_ = r.vtx_uniform(8);
            let scale = match name {
                0 => u7[0], 1 => u7[1], 2 => u7[2], 3 => u7[3], 4 => u8_[0], 5 => u8_[1], 6 => u8_[2], 8 => u8_[3],
                _ => 1.0,
            };
            attributes.push(Attr { name, format: fmt & 3, elements: (fmt >> 2) as i32 + 1, scale });
        }
    }
    let subs = de.g.list_ids(node_of(de.g.get(id, "SubMeshes"), "H3DMesh.SubMeshes")?);
    let mut count = 0;
    for s in subs { count = count.max(max_index(de.g, sub_ext(de.g, s).indices)); }
    count += 1;
    let back = de.pos;
    de.pos = buffer_address as usize;
    let raw = de.read_bytes_upto((count * stride).max(0) as usize);
    de.pos = back;
    let rid = de.g.new_bytes(raw);
    *mesh_ext(de.g, id) = MeshExt {
        raw_buffer: Some(rid), vertex_stride: stride, buffer_address, attributes, fixed: fixed_attrs, position_offset: r.vtx_uniform(6),
    };
    Ok(())
}

fn de_submesh(de: &mut De, id: Id) -> R<()> {
    let cmds = u32s_of(de.g, de.g.get(id, "Commands"), "H3DSubMesh.Commands")?;
    let r = Reader::new(&cmds)?;
    let (mut addr, mut count, mut bools, mut prim) = (0u32, 0u32, 0u16, 0u32);
    for c in &r.cmds {
        let p = c.params[0];
        match c.reg {
            reg::VSH_BOOLUNIFORM => bools = p as u16,
            reg::INDEXBUFFER_CONFIG => addr = p,
            reg::NUMVERTICES => count = p,
            reg::PRIMITIVE_CONFIG => prim = p >> 8,
            _ => {}
        }
    }
    let back = de.pos;
    de.pos = (addr & 0x7fff_ffff) as usize;
    let mut v = Vec::with_capacity(count as usize);
    for _ in 0..count { v.push(if addr >> 31 != 0 { de.u16()? } else { de.u8()? as u16 }); }
    de.pos = back;
    let ix = de.g.new_u16s(v);
    *de.g.ext_mut(id) = Ext::SubMesh(SubMeshExt { bool_uniforms: bools, indices: Some(ix), primitive_mode: prim, index_buffer_address: addr & 0x7fff_ffff });
    Ok(())
}

fn de_material(de: &mut De, id: Id) -> R<()> {
    let cmds = u32s_of(de.g, de.g.get(id, "TextureCommands"), "H3DMaterial.TextureCommands")?;
    let r = Reader::new(&cmds)?;
    let mut en = [false; 4];
    for c in &r.cmds {
        if c.reg == reg::TEXUNIT_CONFIG {
            let p = c.params[0];
            en = [p & 1 != 0, p & 2 != 0, p & 4 != 0, p & 0x400 != 0];
        }
    }
    *de.g.ext_mut(id) = Ext::Material { enabled: en };
    let params = node_of(de.g.get(id, "MaterialParams"), "H3DMaterial.MaterialParams")?;
    let cc = i32_of(de.g.get(params, "ConstantColors"));
    let pe = params_ext_mut(de.g, params);
    for (i, st) in pe.stages.iter_mut().enumerate() { st.constant = (cc >> (i * 4)) & 0xf; }
    Ok(())
}

fn stage_of(r: u32) -> Option<(usize, u32)> {
    if !(0xC0..=0xFC).contains(&r) { return None; }
    let (base, off) = (r & !7, r & 7);
    if off > 4 || !matches!(base, 0xC0 | 0xC8 | 0xD0 | 0xD8 | 0xF0 | 0xF8) { return None; }
    let mut stage = ((r >> 3) & 7) as usize;
    if stage >= 6 { stage -= 2; }
    Some((stage, off))
}

fn de_params(de: &mut De, id: Id) -> R<()> {
    let mut pe = params_ext(de.g, id).clone();
    let lut = u32s_of(de.g, de.g.get(id, "LUTConfigCommands"), "LUTConfigCommands")?;
    for c in &Reader::new(&lut)?.cmds {
        let p = c.params[0];
        match c.reg {
            reg::LIGHTING_LUTINPUT_ABS => pe.lut_abs = p & 0x0222_2222,
            reg::LIGHTING_LUTINPUT_SELECT => pe.lut_sel = p & 0x0777_7777,
            reg::LIGHTING_LUTINPUT_SCALE => pe.lut_scale = p & 0x0777_7777,
            _ => {}
        }
    }
    let frag = u32s_of(de.g, de.g.get(id, "FragmentShaderCommands"), "FragmentShaderCommands")?;
    let r = Reader::new(&frag)?;
    let mut blend_color = None;
    for c in &r.cmds {
        let p = c.params[0];
        if let Some((s, off)) = stage_of(c.reg) {
            let st = &mut pe.stages[s];
            match off {
                0 => st.source = p & 0x0FFF_0FFF,
                1 => st.operand = p & 0x0077_7FFF,
                2 => st.combiner = p & 0x000F_000F,
                3 => st.color = p,
                _ => st.scale = p & 0x0003_0003,
            }
            continue;
        }
        match c.reg {
            reg::TEXENV_UPDATE_BUFFER => {
                for k in 0..4 {
                    pe.stages[k + 1].update_color = p & (0x100 << k) != 0;
                    pe.stages[k + 1].update_alpha = p & (0x1000 << k) != 0;
                }
            }
            reg::TEXENV_BUFFER_COLOR => pe.buffer_color = p,
            reg::BLEND_COLOR => blend_color = Some(p),
            reg::COLOR_OPERATION => pe.color_op = p & 0x103,
            reg::BLEND_FUNC => pe.blend_func = p & 0xFFFF_0707,
            reg::LOGIC_OP => pe.logic_op = p & 0xf,
            reg::FRAGOP_ALPHA_TEST => pe.alpha_test = p & 0xFF71,
            reg::STENCIL_TEST => pe.stencil_test = p & 0xFFFF_FF71,
            reg::STENCIL_OP => pe.stencil_op = p & 0x777,
            reg::DEPTH_COLOR_MASK => pe.depth_color_mask = p & 0x1F71,
            reg::FACECULLING_CONFIG => pe.face_culling = p & 3,
            reg::COLORBUFFER_READ => pe.color_read = p & 0xf == 0xf,
            reg::COLORBUFFER_WRITE => pe.color_write = p & 0xf == 0xf,
            reg::DEPTHBUFFER_READ => {
                pe.stencil_read = p & 1 != 0;
                pe.depth_read = p & 2 != 0;
            }
            reg::DEPTHBUFFER_WRITE => {
                pe.stencil_write = p & 1 != 0;
                pe.depth_write = p & 2 != 0;
            }
            _ => {}
        }
    }
    pe.texture_sources = r.vtx_uniform(10);
    pe.vtx_uniforms = r.vtx_used();
    if let Some(b) = blend_color { de.g.set(id, "BlendColor", V::Rgba(b.to_le_bytes())); }
    *params_ext_mut(de.g, id) = pe;
    Ok(())
}

const FMT_BPP: [i32; 14] = [32, 24, 16, 16, 16, 16, 16, 8, 8, 8, 4, 4, 4, 8];

fn texture_size(w: i32, h: i32, mips: i32, fmt: u32) -> R<i32> {
    let bpp = *FMT_BPP.get(fmt as usize).ok_or("texture format out of range")?;
    let mut size = 0;
    for level in 0..mips {
        let mut l = ((w >> level).max(1) * (h >> level).max(1) * bpp) / 8;
        if l & 0x7f != 0 { l = (l & !0x7f) + 0x80; }
        size += l;
    }
    Ok(size)
}

fn de_texture(de: &mut De, id: Id) -> R<()> {
    let cmds = u32s_of(de.g, de.g.get(id, "Texture0Commands"), "H3DTexture.Texture0Commands")?;
    let r = Reader::new(&cmds)?;
    let Ext::Texture(t) = de.g.ext(id) else { unreachable!() };
    let mut t = (**t).clone();
    let mut addr = [0u32; 6];
    for c in &r.cmds {
        let p = c.params[0];
        match c.reg {
            reg::TEXUNIT0_DIM => {
                t.height = (p as i32) & 0x7ff;
                t.width = ((p >> 16) as i32) & 0x7ff;
            }
            x if (reg::TEXUNIT0_ADDR1..=reg::TEXUNIT0_ADDR6).contains(&x) => addr[(x - reg::TEXUNIT0_ADDR1) as usize] = p,
            _ => {}
        }
    }
    let mips = de.g.get(id, "MipmapSize").as_u32() as i32;
    let fmt = de.g.get(id, "_Format").as_u32();
    let len = texture_size(t.width, t.height, mips, fmt)?;
    let back = de.pos;
    for face in 0..6 {
        if addr[face] == 0 { break; }
        de.pos = addr[face] as usize;
        let b = de.read_bytes_upto(len.max(0) as usize);
        t.faces[face] = Some(de.g.new_bytes(b));
    }
    de.pos = back;
    *de.g.ext_mut(id) = Ext::Texture(Box::new(t));
    Ok(())
}

fn read_group(de: &mut De, constant: bool) -> R<Id> {
    if constant {
        let v = de.f32()?;
        let g = de.g.new_obj(Cls::Kfg);
        *de.g.ext_mut(g) = Ext::Kfg(vec![KeyFrame { frame: 0.0, value: v, in_slope: 0.0, out_slope: 0.0 }]);
        Ok(g)
    } else {
        let addr = de.u32()?;
        de.pos = addr as usize;
        de.read_object(Cls::Kfg, false)
    }
}

fn de_kfg(de: &mut De, id: Id) -> R<()> {
    if de.rev <= 0x20 { return Err("BCH 0x20 key frame groups are not ported".into()); }
    let q = de.g.get(id, "Quantization").as_u32();
    let count = de.g.get(id, "Count").as_u32();
    let fs = de.g.get(id, "FrameScale").f32();
    let vs = de.g.get(id, "ValueScale").f32();
    let vo = de.g.get(id, "ValueOffset").f32();
    let mut out = vec![];
    if q != 8 {
        let addr = de.u32()?;
        de.pos = addr as usize;
        const S78: f32 = 1.0 / 256.0;
        const S65: f32 = 1.0 / 32.0;
        for _ in 0..count {
            let mut kf = match q {
                0 => KeyFrame { frame: de.f32()?, value: de.f32()?, in_slope: de.f32()?, out_slope: de.f32()? },
                1 => {
                    let fv = de.u32()?;
                    let i = de.u16()? as i16;
                    let o = de.u16()? as i16;
                    KeyFrame { frame: (fv & 0xfff) as f32, value: ((fv >> 12) & 0xfffff) as f32, in_slope: i as f32 * S78, out_slope: o as f32 * S78 }
                }
                2 => {
                    let frame = de.u8()?;
                    let value = de.u16()?;
                    let s = de.u24()?;
                    let i = ((s << 20) as i32) >> 20;
                    let o = ((s << 8) as i32) >> 20;
                    KeyFrame { frame: frame as f32, value: value as f32, in_slope: i as f32 * S65, out_slope: o as f32 * S65 }
                }
                3 => {
                    let (f, v, s) = (de.f32()?, de.f32()?, de.f32()?);
                    KeyFrame { frame: f, value: v, in_slope: s, out_slope: s }
                }
                4 => {
                    let f = de.u16()? as f32 * S65;
                    let v = de.u16()? as f32;
                    let s = de.u16()? as i16 as f32 * S78;
                    KeyFrame { frame: f, value: v, in_slope: s, out_slope: s }
                }
                5 => {
                    let frame = de.u8()?;
                    let vs_ = de.u24()?;
                    let v = (vs_ & 0xfff) as i32;
                    let s = ((vs_ << 8) as i32) >> 20;
                    KeyFrame { frame: frame as f32, value: v as f32, in_slope: s as f32 * S65, out_slope: s as f32 * S65 }
                }
                6 => KeyFrame { frame: de.f32()?, value: de.f32()?, in_slope: 0.0, out_slope: 0.0 },
                7 => {
                    let fv = de.u32()?;
                    KeyFrame { frame: (fv & 0xfff) as f32, value: ((fv >> 12) & 0xfffff) as f32, in_slope: 0.0, out_slope: 0.0 }
                }
                _ => return Err(format!("Invalid Segment quantization {q}!")),
            };
            kf.frame *= fs;
            kf.value = kf.value * vs + vo;
            out.push(kf);
        }
    } else {
        out.push(KeyFrame { frame: 0.0, value: de.f32()?, in_slope: 0.0, out_slope: 0.0 });
    }
    *de.g.ext_mut(id) = Ext::Kfg(out);
    Ok(())
}

// ====================================================================================== serialize

/// returns true when the hook wrote the whole object (SPICA's `return true`)
pub fn serialize(s: &mut Ser, id: Id, c: Cls) -> R<bool> {
    match c {
        Cls::H3D => {
            let r = s.new_ref(V::Str(Rc::from("")));
            s.push_section(STRINGS, r);
            Ok(false)
        }
        Cls::Tree => ser_tree(s, id),
        Cls::Mesh => ser_mesh(s, id),
        Cls::SubMesh => {
            let e = sub_ext(s.g, id).clone();
            let n = match e.indices { Some(i) => s.g.seq(i).len() as u32, None => return Err("H3DSubMesh.Indices is null".into()) };
            let mut w = Writer::new();
            w.cmd(reg::VSH_BOOLUNIFORM, e.bool_uniforms as u32 | 0x7fff_0000, 0xf);
            w.cmd(reg::RESTART_PRIMITIVE, 1, 0xf);
            w.cmd(reg::INDEXBUFFER_CONFIG, 0, 0xf);
            w.cmd(reg::NUMVERTICES, n, 0xf);
            w.cmd(reg::START_DRAW_FUNC0, 0, 1);
            w.cmd(reg::DRAWELEMENTS, 1, 0xf);
            w.cmd(reg::START_DRAW_FUNC0, 1, 1);
            w.cmd(reg::VTX_FUNC, 1, 0xf);
            w.cmd(reg::PRIMITIVE_CONFIG, e.primitive_mode << 8, 8);
            w.cmd(reg::PRIMITIVE_CONFIG, e.primitive_mode << 8, 8);
            w.end();
            let cid = s.g.new_u32s(w.c);
            s.g.set(id, "Commands", V::N(cid));
            Ok(false)
        }
        Cls::CullFace => {
            let Ext::CullFace(ix) = s.g.ext(id).clone() else { unreachable!() };
            s.g.set(id, "BufferCount", V::U32(ix.len() as u32));
            let mx = ix.iter().copied().max().unwrap_or(0);
            let (sec, data) = if mx <= 255 {
                (SEC_RAW_INDEX8, s.g.new_bytes(ix.iter().map(|&x| x as u8).collect()))
            } else {
                (SEC_RAW_INDEX16, s.g.new_u16s(ix))
            };
            let pos = s.w.pos;
            s.add_cmd_reloc(sec, pos)?;
            let mut r = s.new_ref(V::N(data));
            r.parent = Some(id);
            r.pos = pos as i64;
            r.padding = 0x10;
            s.push_section(RAW_DATA, r);
            Ok(false)
        }
        Cls::Material => ser_material(s, id),
        Cls::MatParams => ser_params(s, id),
        Cls::Texture => {
            let Ext::Texture(t) = s.g.ext(id) else { unreachable!() };
            let (w_, h_) = (t.width, t.height);
            if w_ > 1024 || h_ > 1024 {
                let name = s.g.get(id, "_Name").str().map(|x| x.to_string()).unwrap_or_default();
                return Err(format!("Texture \"{name}\" with size {w_}x{h_} is too big!"));
            }
            let res = (h_ | (w_ << 16)) as u32;
            let mips = s.g.get(id, "MipmapSize").as_u32();
            let fmt = s.g.get(id, "_Format").as_u32();
            for (unit, (dim, lod, addr, ty)) in [
                (reg::TEXUNIT0_DIM, reg::TEXUNIT0_LOD, reg::TEXUNIT0_ADDR1, reg::TEXUNIT0_TYPE),
                (reg::TEXUNIT1_DIM, reg::TEXUNIT1_LOD, reg::TEXUNIT1_ADDR, reg::TEXUNIT1_TYPE),
                (reg::TEXUNIT2_DIM, reg::TEXUNIT2_LOD, reg::TEXUNIT2_ADDR, reg::TEXUNIT2_TYPE),
            ].into_iter().enumerate() {
                let mut w = Writer::new();
                w.cmd(dim, res, 0xf);
                w.cmd(lod, mips, 0xf);
                w.cmd(addr, 0, 0xf);
                w.cmd(ty, fmt, 0xf);
                w.end();
                let cid = s.g.new_u32s(w.c);
                s.g.set(id, ["Texture0Commands", "Texture1Commands", "Texture2Commands"][unit], V::N(cid));
            }
            Ok(false)
        }
        Cls::LutSampler => {
            let Ext::Lut(t) = s.g.ext(id) else { unreachable!() };
            let q: Vec<u32> = t.iter().map(|&v| ((v * 0xfff as f32) as i32 as u32) & 0xff_ffff).collect();
            let mut w = Writer::new();
            w.cmds(reg::LIGHTING_LUT_DATA0, false, 0xf, &q);
            w.end();
            let cid = s.g.new_u32s(w.c);
            s.g.set(id, "Commands", V::N(cid));
            Ok(false)
        }
        Cls::Utf16 => {
            let Ext::Utf16(st) = s.g.ext(id) else { unreachable!() };
            let text = st.clone().unwrap_or_else(|| "\0".to_string());
            let b: Vec<u8> = text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
            s.w.write(&b);
            Ok(true)
        }
        Cls::Kfg => ser_kfg(s, id).map(|_| true),
        Cls::AnimFloat | Cls::AnimVec2 | Cls::AnimVec3 | Cls::AnimRgba => {
            let gs = groups(s.g, id);
            let position = s.w.pos;
            let mut flags = 0u32;
            s.w.u32(0);
            let (mut cm, mut nm) = (1u32, 1u32 << 8);
            for &g in &gs {
                let (n, first) = { let k = kfs(s.g, g); (k.len(), k.first().map(|x| x.value).unwrap_or(0.0)) };
                if n > 1 {
                    let mut r = s.new_ref(V::N(g));
                    r.pos = s.w.pos as i64;
                    s.push_section(CONTENTS, r);
                    s.w.u32(0);
                } else if n == 0 {
                    flags |= nm;
                    s.w.u32(0);
                } else {
                    flags |= cm;
                    s.w.f32(first);
                }
                cm <<= 1;
                nm <<= 1;
            }
            s.w.pos = position;
            s.w.u32(flags);
            s.w.pos = position + 4 + gs.len() * 4;
            Ok(true)
        }
        Cls::AnimTransform => {
            let gs = groups(s.g, id);
            let (mut cm, mut nm) = (1u32 << 6, 1u32 << 16);
            let position = s.w.pos;
            let mut flags = 0u32;
            s.w.u32(0);
            for &g in &gs {
                let (n, first) = { let k = kfs(s.g, g); (k.len(), k.first().map(|x| x.value).unwrap_or(0.0)) };
                if n == 1 {
                    flags |= cm;
                    s.w.f32(first);
                } else {
                    if n > 1 {
                        let mut r = s.new_ref(V::N(g));
                        r.pos = s.w.pos as i64;
                        s.push_section(CONTENTS, r);
                    } else {
                        flags |= nm;
                    }
                    s.w.u32(0);
                }
                cm <<= 1;
                nm <<= 1;
                if cm == 1 << 12 { cm <<= 1; }
            }
            s.g.set(id, "Flags", V::U32(flags));
            s.w.pos = position;
            s.w.u32(flags);
            s.w.pos = position + 4 + 9 * 4;
            Ok(true)
        }
        Cls::Elem => {
            if s.rev <= 0x21 {
                let mut t = s.g.get(id, "TargetType").as_u32() as u16;
                if t >= 33 { t -= 1; }
                if t >= 34 { t -= 1; }
                if t >= 38 { t -= 1; }
                s.g.set(id, "TargetType", V::U16(t));
            }
            Ok(false)
        }
        Cls::CamAnim => {
            let els = s.g.list_ids(node_of(s.g.get(id, "Elements"), "H3DCameraAnim.Elements")?);
            let mut ix = vec![-1i8; 10];
            for (i, e) in els.iter().enumerate() {
                let t = s.g.get(*e, "TargetType").as_u32() as i32 - 40;
                *ix.get_mut(t as usize).filter(|_| t >= 0).ok_or("camera animation element is not a camera target")? = i as i8;
            }
            let nid = s.g.new_seq(Ty::Array(super::schema::El::I8), Seq::I8(ix));
            s.g.set(id, "ElementIndices", V::N(nid));
            Ok(false)
        }
        _ => Ok(false),
    }
}

fn ser_tree(s: &mut Ser, id: Id) -> R<bool> {
    let Ext::Tree(t) = s.g.ext_mut(id) else { unreachable!() };
    super::edit::rebuild(t)?;
    let nodes = t.nodes.clone();
    let name_field = &Cls::TreeNode.info().fields[3];
    for n in nodes {
        s.w.u32(n.ref_bit);
        s.w.u16(n.left);
        s.w.u16(n.right);
        let mut r = s.new_ref(n.name.map(V::Str).unwrap_or(V::Null));
        r.info = Some(name_field);
        r.pos = s.w.pos as i64;
        s.add_reference(T::Str, r)?;
        s.w.pos += 4;
    }
    Ok(true)
}

fn ser_mesh(s: &mut Ser, id: Id) -> R<bool> {
    let e = mesh_ext(s.g, id).clone();
    let (mut formats, mut attrs, mut perm) = (0u64, 0u64, 0u64);
    let mut total: i32 = 0;
    let mut scales = [1f32, 0., 0., 0., 1., 0., 0., 0.];
    for (index, a) in e.attributes.iter().enumerate() {
        let shift = (total * 4) as u32;
        total += 1;
        let fmt = a.format as u64 | ((((a.elements - 1) & 3) as u64) << 2);
        formats |= fmt.wrapping_shl(shift);
        perm |= (a.name as u64).wrapping_shl(shift);
        attrs |= (index as u64).wrapping_shl(shift);
        match a.name {
            0 => scales[3] = a.scale, 1 => scales[2] = a.scale, 2 => scales[1] = a.scale, 3 => scales[0] = a.scale,
            4 => scales[7] = a.scale, 5 => scales[6] = a.scale, 6 => scales[5] = a.scale, 8 => scales[4] = a.scale,
            _ => {}
        }
    }
    attrs |= ((e.vertex_stride & 0xff) as u64) << 48;
    attrs |= (e.attributes.len() as u64).wrapping_shl(60);
    for f in &e.fixed {
        formats |= 1u64.wrapping_shl(48 + total as u32);
        perm |= (f.name as u64).wrapping_shl((total * 4) as u32);
        total += 1;
    }
    formats |= ((total as i64 - 1) as u64).wrapping_shl(60);
    let tm1 = (total - 1) as u32;
    let mut w = Writer::new();
    w.cmd(reg::VSH_INPUTBUFFER_CONFIG, 0xa000_0000 | tm1, 0xb);
    w.cmd(reg::VSH_NUM_ATTR, tm1, 1);
    w.cmd(reg::VSH_ATTRIBUTES_PERMUTATION_LOW, perm as u32, 0xf);
    w.cmd(reg::VSH_ATTRIBUTES_PERMUTATION_HIGH, (perm >> 32) as u32, 0xf);
    let base = if s.rev <= 7 { 0x0300_0000 } else { 0 };
    w.cmds(reg::ATTRIBBUFFERS_LOC, true, 0xf, &[base, formats as u32, (formats >> 32) as u32, 0, attrs as u32, (attrs >> 32) as u32]);
    for (i, f) in e.fixed.iter().enumerate() {
        w.cmds(reg::FIXEDATTRIB_INDEX, true, 0xf, &[(e.attributes.len() + i) as u32, f.words[0], f.words[1], f.words[2]]);
    }
    let po = e.position_offset;
    w.cmds(reg::VSH_FLOATUNIFORM_INDEX, true, 0xf, &[0x8000_0006, po[3].to_bits(), po[2].to_bits(), po[1].to_bits(), po[0].to_bits()]);
    w.cmd(reg::VSH_FLOATUNIFORM_INDEX, 0x8000_0007, 0xf);
    w.cmds_f(reg::VSH_FLOATUNIFORM_DATA0, false, &scales);
    w.end();
    let en = s.g.new_u32s(w.c);
    s.g.set(id, "EnableCommands", V::N(en));
    let mut w = Writer::new();
    w.cmds(reg::ATTRIBBUFFER0_OFFSET, true, 0xf, &[0, 0, 0]);
    for index in 1..12u32 {
        w.cmd(reg::ATTRIBBUFFER0_CONFIG2 + index * 3, 0, 0xf);
        if e.fixed.iter().any(|f| f.name == index) {
            w.cmds(reg::FIXEDATTRIB_INDEX, true, 0xf, &[index, 0, 0, 0]);
        }
    }
    w.end();
    let dis = s.g.new_u32s(w.c);
    s.g.set(id, "DisableCommands", V::N(dis));
    Ok(false)
}

fn ser_material(s: &mut Ser, id: Id) -> R<bool> {
    let params = node_of(s.g.get(id, "MaterialParams"), "H3DMaterial.MaterialParams")?;
    let mut cc = i32_of(s.g.get(params, "ConstantColors"));
    let consts: Vec<i32> = params_ext(s.g, params).stages.iter().map(|st| st.constant).collect();
    for (i, &k) in consts.iter().enumerate() {
        if k < 6 { cc = (cc & !(0xf << (i * 4))) | (k << (i * 4)); }
    }
    s.g.set(params, "ConstantColors", V::I32(cc));
    let name = s.g.get(id, "_Name").str().map(|x| x.to_string()).unwrap_or_default();
    let r = s.new_ref(V::Str(Rc::from(format!("{name}-silhouette"))));
    s.push_section(STRINGS, r);
    let Ext::Material { enabled: en } = *s.g.ext(id) else { unreachable!() };
    let cfg = 0x0001_1000u32 | en[0] as u32 | (en[1] as u32) << 1 | (en[2] as u32) << 2 | (en[3] as u32) << 10;
    let mut w = Writer::new();
    w.cmds(reg::TEXUNIT_CONFIG, false, 0, &[0, 0, 0]);
    w.cmd(reg::TEXUNIT_CONFIG, cfg, 0xf);
    if s.rev >= 34 { w.cmd(reg::TEXUNIT_CONFIG, 4103, 0xf); }
    for (bc, dim, param, lod, addr, ty) in [
        (reg::TEXUNIT0_BORDER_COLOR, reg::TEXUNIT0_DIM, reg::TEXUNIT0_PARAM, reg::TEXUNIT0_LOD, reg::TEXUNIT0_ADDR1, reg::TEXUNIT0_TYPE),
        (reg::TEXUNIT1_BORDER_COLOR, reg::TEXUNIT1_DIM, reg::TEXUNIT1_PARAM, reg::TEXUNIT1_LOD, reg::TEXUNIT1_ADDR, reg::TEXUNIT1_TYPE),
        (reg::TEXUNIT2_BORDER_COLOR, reg::TEXUNIT2_DIM, reg::TEXUNIT2_PARAM, reg::TEXUNIT2_LOD, reg::TEXUNIT2_ADDR, reg::TEXUNIT2_TYPE),
    ] {
        w.cmd(bc, 0, 0xf);
        w.cmd(dim, 0, 0xf);
        w.cmd(param, 0x2220, 0xf);
        w.cmd(lod, 0, 0xf);
        w.cmd(addr, 0, 0xf);
        w.cmd(ty, 0xc, 0xf);
    }
    w.end();
    let cid = s.g.new_u32s(w.c);
    s.g.set(id, "TextureCommands", V::N(cid));
    Ok(false)
}

/// TextureTransform.GetTransform as the 12 floats written (M41, M31, M21, M11, M42, ... M13)
fn tex_matrix(g: &Graph, tc: Id) -> [f32; 12] {
    let V::Vec2([sx, sy]) = *g.get(tc, "Scale") else { return [0.0; 12] };
    if sx == 0.0 && sy == 0.0 { return [0.0; 12]; }
    let r = g.get(tc, "Rotation").f32();
    let V::Vec2([tx, ty]) = *g.get(tc, "Translation") else { return [0.0; 12] };
    let ca = (r as f64).cos() as f32;
    let sa = (r as f64).sin() as f32;
    let (m11, m12, m21, m22) = (sx * ca, sy * sa, sx * -sa, sy * ca);
    let (m41, m42) = match g.get(tc, "TransformType").as_u32() {
        0 => (sx * ((0.5 * sa - 0.5 * ca) + 0.5 - tx), sy * ((0.5 * -sa - 0.5 * ca) + 0.5 - ty)),
        1 => (sx * (-ca * tx - sa * ty), sy * (sa * tx - ca * ty)),
        2 => (sx * ca * (-tx - 0.5) - sx * sa * (ty - 0.5) + 0.5, sy * sa * (-tx - 0.5) + sy * ca * (ty - 0.5) + 0.5),
        _ => (0.0, 0.0),
    };
    // M31 M32 = 0, M33 = 1, M13 M23 M43 = 0
    [m41, 0.0, m21, m11, m42, 0.0, m22, m12, 0.0, 1.0, 0.0, 0.0]
}

struct Fnv(u32);
impl Fnv {
    fn b(&mut self, v: u8) {
        self.0 ^= v as u32;
        self.0 = self.0.wrapping_mul(16777619);
    }
    fn u16(&mut self, v: u16) { self.b(v as u8); self.b((v >> 8) as u8); }
    fn u32(&mut self, v: u32) { for k in 0..4 { self.b((v >> (8 * k)) as u8); } }
    fn f32(&mut self, v: f32) { self.u32(v.to_bits()); }
    fn s(&mut self, v: &V) { if let V::Str(x) = v { for c in super::ser::ascii(x) { self.b(c); } } }
}

fn ser_params(s: &mut Ser, id: Id) -> R<bool> {
    let pe = params_ext(s.g, id).clone();
    let mut w = Writer::new();
    w.cmd(reg::LIGHTING_LUTINPUT_ABS, pe.lut_abs, 0xf);
    w.cmd(reg::LIGHTING_LUTINPUT_SELECT, pe.lut_sel, 0xf);
    w.cmd(reg::LIGHTING_LUTINPUT_SCALE, pe.lut_scale, 0xf);
    let lut = w.c.clone();
    let lut_id = s.g.new_u32s(w.c);
    s.g.set(id, "LUTConfigCommands", V::N(lut_id));

    let mut w = Writer::new();
    for (k, st) in pe.stages.iter().enumerate() {
        let r = [0xC0, 0xC8, 0xD0, 0xD8, 0xF0, 0xF8][k];
        w.cmds(r, true, 0xf, &[st.source, st.operand, st.combiner, st.color, st.scale]);
    }
    let mut ub = 0u32;
    for k in 0..4 {
        if pe.stages[k + 1].update_color { ub |= 0x100 << k; }
        if pe.stages[k + 1].update_alpha { ub |= 0x1000 << k; }
    }
    w.cmd(reg::TEXENV_UPDATE_BUFFER, ub, 2);
    w.cmd(reg::TEXENV_BUFFER_COLOR, pe.buffer_color, 0xf);
    w.cmd(reg::COLOR_OPERATION, 0x00e4_0000 | pe.color_op, 3);
    w.cmd(reg::BLEND_FUNC, pe.blend_func, 0xf);
    if pe.logic_op != 0 {
        w.cmd(reg::LOGIC_OP, pe.logic_op, 0xf);
        w.cmd(reg::BLEND_COLOR, rgba_u32(s.g.get(id, "BlendColor")) | 0xff00_0000, 0xf);
    }
    w.cmd(reg::FRAGOP_ALPHA_TEST, pe.alpha_test, 3);
    w.cmd(reg::STENCIL_TEST, pe.stencil_test, 0xf);
    w.cmd(reg::STENCIL_OP, pe.stencil_op, 0xf);
    w.cmd(reg::DEPTH_COLOR_MASK, pe.depth_color_mask, 0xf);
    w.cmd(reg::FACECULLING_CONFIG, pe.face_culling, 0xf);
    w.cmd(reg::FRAMEBUFFER_FLUSH, 1, 0xf);
    w.cmd(reg::FRAMEBUFFER_INVALIDATE, 1, 0xf);
    s.g.set(id, "FrameAccessOffset", V::U8(w.index() as u8));
    w.cmd(reg::COLORBUFFER_READ, if pe.color_read { 0xf } else { 0 }, 1);
    w.cmd(reg::COLORBUFFER_WRITE, if pe.color_write { 0xf } else { 0 }, 1);
    w.cmd_bools(reg::DEPTHBUFFER_READ, &[pe.stencil_read, pe.depth_read]);
    w.cmd_bools(reg::DEPTHBUFFER_WRITE, &[pe.stencil_write, pe.depth_write]);
    let tcs = s.g.list_ids(node_of(s.g.get(id, "TextureCoords"), "TextureCoords")?);
    let m: Vec<[f32; 12]> = tcs.iter().map(|&t| tex_matrix(s.g, t)).collect();
    w.cmd(reg::VSH_FLOATUNIFORM_INDEX, 0x8000_000b, 0xf);
    let mut mf: Vec<f32> = vec![];
    mf.extend_from_slice(&m[0]);
    mf.extend_from_slice(&m[1]);
    mf.extend_from_slice(&m[2][..8]);
    w.cmds_f(reg::VSH_FLOATUNIFORM_DATA0, false, &mf);
    let tr = |t: Id| if let V::Vec2(a) = *s.g.get(t, "Translation") { a } else { [0.0; 2] };
    let (t0, t1) = (tr(tcs[0]), tr(tcs[1]));
    w.cmds(reg::VSH_FLOATUNIFORM_INDEX, true, 0xf, &[0x8000_0013, t1[1].to_bits(), t1[0].to_bits(), t0[1].to_bits(), t0[0].to_bits()]);
    let ts = pe.texture_sources;
    w.cmds(reg::VSH_FLOATUNIFORM_INDEX, true, 0xf, &[0x8000_000a, ts[3].to_bits(), ts[2].to_bits(), ts[1].to_bits(), ts[0].to_bits()]);
    let col = |n: &str| if let V::Rgba(b) = *s.g.get(id, n) { b } else { [0; 4] };
    let (amb, dif) = (col("AmbientColor"), col("DiffuseColor"));
    let cs = s.g.get(id, "ColorScale").f32();
    let q = |x: u8| (x as f32 / 255f32).to_bits();
    w.cmds(reg::VSH_FLOATUNIFORM_INDEX, true, 0xf, &[0x8000_0014, cs.to_bits(), q(amb[2]), q(amb[1]), q(amb[0])]);
    w.cmds(reg::VSH_FLOATUNIFORM_INDEX, true, 0xf, &[0x8000_0015, q(dif[3]), q(dif[2]), q(dif[1]), q(dif[0])]);
    for (k, v) in &pe.vtx_uniforms {
        if *k <= 0x15 { continue; }
        w.cmds(reg::VSH_FLOATUNIFORM_INDEX, true, 0xf, &[0x8000_0000 + k, v[3].to_bits(), v[2].to_bits(), v[1].to_bits(), v[0].to_bits()]);
    }
    w.end();
    let frag = w.c.clone();
    let fid = s.g.new_u32s(w.c);
    s.g.set(id, "FragmentShaderCommands", V::N(fid));
    s.g.set(id, "FragmentShaderCommandsCompat", V::N(fid));

    // GenerateUniqueId
    let g = &*s.g;
    let mut h = Fnv(0x811c_9dc5);
    h.u16((g.get(id, "Flags").as_u32() as u16) | (1 << 6));
    h.b(g.get(id, "FragmentFlags").as_u32() as u8);
    for &t in &tcs {
        h.b(g.get(t, "Flags").as_u32() as u8);
        h.b(g.get(t, "TransformType").as_u32() as u8);
        h.b(g.get(t, "MappingType").as_u32() as u8);
        h.b(g.get(t, "ReferenceCameraIndex").as_u32() as u8);
        let V::Vec2(sc) = *g.get(t, "Scale") else { unreachable!() };
        let V::Vec2(tr) = *g.get(t, "Translation") else { unreachable!() };
        h.f32(sc[0]);
        h.f32(sc[1]);
        h.f32(g.get(t, "Rotation").f32());
        h.f32(tr[0]);
        h.f32(tr[1]);
    }
    for st in &pe.stages {
        h.u32(st.color);
        h.u32(st.combiner);
        h.u32(st.operand);
        h.u32(st.scale);
        h.u32(st.source);
        h.u32(st.update_alpha as u32);
        h.u32(st.update_color as u32);
    }
    h.u32(pe.buffer_color);
    h.u16(g.get(id, "LightSetIndex").as_u32() as u16);
    h.u16(g.get(id, "FogIndex").as_u32() as u16);
    for n in [
        "EmissionColor", "AmbientColor", "DiffuseColor", "Specular0Color", "Specular1Color", "Constant0Color", "Constant1Color",
        "Constant2Color", "Constant3Color", "Constant4Color", "Constant5Color", "BlendColor",
    ] {
        h.u32(rgba_u32(g.get(id, n)));
    }
    h.f32(cs);
    for n in ["LayerConfig", "FresnelSelector", "BumpMode", "BumpTexture"] { h.b(g.get(id, n).as_u32() as u8); }
    for x in &lut { h.u32(*x); }
    h.u32(i32_of(g.get(id, "ConstantColors")) as u32);
    h.f32(g.get(id, "PolygonOffsetUnit").f32());
    for x in &frag { h.u32(*x); }
    for n in [
        "LUTDist0TableName", "LUTDist1TableName", "LUTFresnelTableName", "LUTReflecRTableName", "LUTReflecGTableName",
        "LUTReflecBTableName", "LUTDist0SamplerName", "LUTDist1SamplerName", "LUTFresnelSamplerName", "LUTReflecRSamplerName",
        "LUTReflecGSamplerName", "LUTReflecBSamplerName", "ShaderReference",
    ] {
        h.s(g.get(id, n));
    }
    let uid = h.0;
    s.g.set(id, "UniqueId", V::U32(uid));
    Ok(false)
}

fn value_scale(q: u32, v: f32) -> R<f32> {
    Ok(match q {
        0 | 3 | 6 => 1.0,
        1 | 7 => v * (1.0 / 0xfffff as f32),
        2 | 4 => v * (1.0 / 0xffff as f32),
        5 => v * (1.0 / 0xfff as f32),
        _ => return Err(format!("Invalid Segment quantization {q}!")),
    })
}
fn frame_scale(q: u32, v: f32) -> R<f32> {
    Ok(match q {
        0 | 3 | 4 | 6 => 1.0,
        1 | 7 => v * (1.0 / 0xfff as f32),
        2 | 5 => v * (1.0 / 0xff as f32),
        _ => return Err(format!("Invalid Segment quantization {q}!")),
    })
}

fn ser_kfg(s: &mut Ser, id: Id) -> R<()> {
    let k = kfs(s.g, id).clone();
    let g = &*s.g;
    let q = g.get(id, "Quantization").as_u32();
    let count = k.len() as u16;
    let (mut min_f, mut max_f, mut min_v, mut max_v) = match k.first() { Some(f) => (f.frame, f.frame, f.value, f.value), None => (0.0, 0.0, 0.0, 0.0) };
    for kf in k.iter().skip(1) {
        if kf.frame < min_f { min_f = kf.frame; }
        if kf.frame > max_f { max_f = kf.frame; }
        if kf.value < min_v { min_v = kf.value; }
        if kf.value > max_v { max_v = kf.value; }
    }
    // the Constant quantization throws in GetValueScale (only reached for 2+ key frames)
    let vs = value_scale(q, max_v - min_v)?;
    let fs = frame_scale(q, max_f - min_f)?;
    let mut vo = min_v;
    let end_frame = g.get(id, "EndFrame").f32();
    let inv = 1.0f32 / end_frame;
    if vs == 1.0 { vo = 0.0; }
    let start_frame = g.get(id, "StartFrame").f32();
    let (pre, post) = (g.get(id, "PreRepeat").as_u32() as u8, g.get(id, "PostRepeat").as_u32() as u8);
    let ci = g.get(id, "CurveIndex").as_u32() as u16;
    let interp = g.get(id, "InterpolationType").as_u32() as u8;
    for (n, v) in [("Count", V::U16(count)), ("ValueScale", V::F32(vs)), ("FrameScale", V::F32(fs)), ("ValueOffset", V::F32(vo)), ("InvDuration", V::F32(inv))] {
        s.g.set(id, n, v);
    }
    let w = &mut s.w;
    w.f32(start_frame);
    w.f32(end_frame);
    w.u8(pre);
    w.u8(post);
    w.u16(ci);
    if s.rev < 0x20 { return Err("BCH < 0x20 key frame groups are not ported".into()); }
    w.u8(interp);
    w.u8(q as u8);
    w.u16(count);
    w.f32(vs);
    w.f32(vo);
    w.f32(fs);
    w.f32(inv);
    if q != 8 {
        let p = s.w.pos as u32 + 4;
        s.write_pointer(p);
        let w = &mut s.w;
        let i16_ = |x: f32| (x as i32) as u16;
        for key in &k {
            let f = key.frame / fs;
            let v = (key.value - vo) / vs;
            let (i, o) = (key.in_slope, key.out_slope);
            match q {
                0 => { w.f32(f); w.f32(v); w.f32(i); w.f32(o); }
                1 => {
                    w.u32(((f as u32) & 0xfff) | (((v as u32) & 0xfffff) << 12));
                    w.u16(i16_(i * 256.0));
                    w.u16(i16_(o * 256.0));
                }
                2 => {
                    let sl = (((i * 32.0) as i32) & 0xfff) | ((((o * 32.0) as i32) & 0xfff) << 12);
                    w.u8((f as i32) as u8);
                    w.u16((v as i32) as u16);
                    w.u24(sl as u32);
                }
                3 => { w.f32(f); w.f32(v); w.f32(i); }
                4 => {
                    w.u16(((f * 32.0) as i32) as u16);
                    w.u16((v as i32) as u16);
                    w.u16(((i * 256.0) as i32) as u16);
                }
                5 => {
                    let vsl = ((v as i32) & 0xfff) | ((((i * 32.0) as i32) & 0xfff) << 12);
                    w.u8((f as i32) as u8);
                    w.u24(vsl as u32);
                }
                6 => { w.f32(f); w.f32(v); }
                7 => w.u32(((f as u32) & 0xfff) | (((v as u32) & 0xfffff) << 12)),
                _ => {}
            }
        }
        while w.pos & 3 != 0 { w.u8(0); }
    } else {
        let v = k.first().ok_or("constant key frame group without key frames")?.value;
        s.w.f32(v);
    }
    Ok(())
}

/// ICustomSerializeCmd.SerializeCmd (called while the Commands section writes `value`)
pub fn serialize_cmd(s: &mut Ser, parent: Id, value: &V) -> R<()> {
    match s.g.cls(parent) {
        Some(Cls::Mesh) => {
            if s.g.get(parent, "EnableCommands") == value {
                let pos = s.w.pos;
                let raw = mesh_ext(s.g, parent).raw_buffer.map(V::N).unwrap_or(V::Null);
                let mut r = s.new_ref(raw);
                r.parent = Some(parent);
                r.pos = (pos + 0x30) as i64;
                r.padding = 0x10;
                s.push_section(RAW_DATA, r);
                s.add_cmd_reloc(SEC_BASE_ADDRESS, pos + 0x20)?;
                s.add_cmd_reloc(SEC_RAW_VERTEX, pos + 0x30)?;
            }
        }
        Some(Cls::SubMesh) => {
            let e = sub_ext(s.g, parent).clone();
            let ix = e.indices.ok_or("H3DSubMesh.Indices is null")?;
            let (sec, data) = if max_index(s.g, Some(ix)) <= 255 {
                let b: Vec<u8> = match s.g.seq(ix) { Seq::U16(v) => v.iter().map(|&x| x as u8).collect(), _ => vec![] };
                (SEC_RAW_INDEX8, s.g.new_bytes(b))
            } else {
                (SEC_RAW_INDEX16, ix)
            };
            let pos = s.w.pos + 0x10;
            s.add_cmd_reloc(sec, pos)?;
            let mut r = s.new_ref(V::N(data));
            r.parent = Some(parent);
            r.pos = pos as i64;
            r.padding = 0x10;
            s.push_section(RAW_DATA, r);
        }
        Some(Cls::Texture) => {
            let pos = s.w.pos + 0x10;
            s.add_cmd_reloc(SEC_RAW_TEXTURE, pos)?;
            let Ext::Texture(t) = s.g.ext(parent) else { unreachable!() };
            let raw = t.faces[0].map(V::N).unwrap_or(V::Null);
            let mut r = s.new_ref(raw);
            r.parent = Some(parent);
            r.pos = pos as i64;
            s.push_section(RAW_DATA, r);
        }
        _ => {}
    }
    Ok(())
}
