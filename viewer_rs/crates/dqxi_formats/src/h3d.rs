//! H3D (BCH) scene reader for the per-draw manifests: port of the parts of SPICA's `H3D.Open` that
//! `tools/spica_ref` (`materials`, `skin`) reads, and of those two dumps. Every DQXI BCH is revision
//! 0x22, so SPICA's version-dependent fields are fixed here. Layouts follow SPICA's field order
//! (BinaryDeserializer: lists = pointer + count, strings and classes = pointer, [Inline] = in place).

use crate::paths::Shown;
use serde_json::{json, Map, Value};

/// The relocated file (pointers resolved to absolute offsets, like `H3DRelocator.ToAbsolute`).
struct R {
    d: Vec<u8>,
}

impl R {
    fn need(&self, off: usize, n: usize) -> Result<(), String> {
        if off.checked_add(n).is_none_or(|e| e > self.d.len()) {
            Err(format!("read of {n} bytes at 0x{off:x} past the end (0x{:x})", self.d.len()))
        } else {
            Ok(())
        }
    }
    fn u8(&self, o: usize) -> Result<u8, String> {
        self.need(o, 1)?;
        Ok(self.d[o])
    }
    fn u16(&self, o: usize) -> Result<u16, String> {
        self.need(o, 2)?;
        Ok(u16::from_le_bytes([self.d[o], self.d[o + 1]]))
    }
    fn u32(&self, o: usize) -> Result<u32, String> {
        self.need(o, 4)?;
        Ok(u32::from_le_bytes(self.d[o..o + 4].try_into().unwrap()))
    }
    fn i32(&self, o: usize) -> Result<i32, String> {
        Ok(self.u32(o)? as i32)
    }
    fn f32(&self, o: usize) -> Result<f32, String> {
        Ok(f32::from_bits(self.u32(o)?))
    }
    fn v3(&self, o: usize) -> Result<[f32; 3], String> {
        Ok([self.f32(o)?, self.f32(o + 4)?, self.f32(o + 8)?])
    }
    /// A string field (pointer; 0 = null).
    fn str_at(&self, o: usize) -> Result<Option<String>, String> {
        let p = self.u32(o)? as usize;
        if p == 0 {
            return Ok(None);
        }
        let end = self.d.get(p..).and_then(|s| s.iter().position(|&b| b == 0)).ok_or_else(|| format!("unterminated string at 0x{p:x}"))?;
        Ok(Some(String::from_utf8_lossy(&self.d[p..p + end]).into_owned()))
    }
    /// A list field: (address, count); empty when the pointer is 0 or the count is 0.
    fn list(&self, o: usize) -> Result<(usize, usize), String> {
        let (p, n) = (self.u32(o)? as usize, self.i32(o + 4)?);
        if p == 0 || n <= 0 { Ok((0, 0)) } else { Ok((p, n as usize)) }
    }
    fn words(&self, o: usize) -> Result<Vec<u32>, String> {
        let (p, n) = self.list(o)?;
        (0..n).map(|i| self.u32(p + i * 4)).collect()
    }
    /// An `H3DDict<T>` stored in place: (values address, count, name list).
    fn dict(&self, o: usize) -> Result<(usize, usize, Vec<String>), String> {
        let (p, n) = self.list(o)?;
        let tree = self.u32(o + 8)? as usize;
        Ok((p, n, self.tree_names(tree)?))
    }
    /// `H3DPatriciaTree`: nodes (ref bit u32, left u16, right u16, name ptr) until the highest index
    /// a node refers to; the names are the nodes after the root.
    fn tree_names(&self, p: usize) -> Result<Vec<String>, String> {
        if p == 0 {
            return Ok(vec![]);
        }
        let (mut max, mut index, mut names) = (0usize, 0usize, Vec::new());
        while index <= max {
            let n = p + index * 12;
            max = max.max(self.u16(n + 4)? as usize).max(self.u16(n + 6)? as usize);
            if index > 0 {
                names.push(self.str_at(n + 8)?.unwrap_or_default());
            }
            index += 1;
        }
        Ok(names)
    }
}

fn relocate(data: &[u8]) -> Result<R, String> {
    if data.len() < 0x44 || &data[..4] != b"BCH\0" {
        return Err("not a BCH file".into());
    }
    let mut d = data.to_vec();
    let w = |o: usize| u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
    let (contents, strings, commands, raw, raw_ext, reloc) = (w(8), w(12), w(16), w(20), w(24), w(28));
    let reloc_len = w(52) as usize;
    let base = |s: u32| -> u32 {
        match s {
            0 => contents,
            1 => strings,
            2 | 3 => commands,
            4..=6 | 8 => raw,
            7 => raw | 1 << 31,
            9..=11 | 13 => raw_ext,
            12 => raw_ext | 1 << 31,
            _ => 0,
        }
    };
    let mut off = 0;
    while off < reloc_len {
        let at = reloc as usize + off;
        if at + 4 > data.len() {
            return Err("relocation table past the end".into());
        }
        let v = u32::from_le_bytes(d[at..at + 4].try_into().unwrap());
        let target = (v >> 25) & 0xF;
        let source = v >> 29;
        let mut ptr = v & 0x1FFFFFF;
        if target != 1 {
            ptr <<= 2;
        }
        let addr = base(source).wrapping_add(ptr) as usize;
        if addr + 4 > d.len() {
            return Err(format!("relocation into 0x{addr:x} past the end"));
        }
        let value = u32::from_le_bytes(d[addr..addr + 4].try_into().unwrap()).wrapping_add(base(target));
        d[addr..addr + 4].copy_from_slice(&value.to_le_bytes());
        off += 4;
    }
    Ok(R { d })
}

// ------------------------------------------------------------------ PICA command streams

/// `PICACommandReader`: (register, parameters).
fn commands(words: &[u32]) -> Result<Vec<(u32, Vec<u32>)>, String> {
    let mut out = Vec::new();
    let mut i = 0;
    let get = |i: usize| words.get(i).copied().ok_or_else(|| "command stream ends inside a command".to_string());
    while i < words.len() {
        let mut parameter = get(i)?;
        let command = get(i + 1)?;
        i += 2;
        let mut id = command & 0xFFFF;
        let extra = (command >> 20) & 0x7FF;
        if command >> 31 != 0 {
            for k in 0..=extra {
                out.push((id, vec![parameter]));
                id += 1;
                if k < extra {
                    parameter = get(i)?;
                    i += 1;
                }
            }
        } else {
            let mut params = vec![parameter];
            for _ in 0..extra {
                params.push(get(i)?);
                i += 1;
            }
            out.push((id, params));
        }
        if i & 1 == 1 {
            i += 1;
        }
    }
    Ok(out)
}

fn float24(v: u32) -> f32 {
    let bits = if v & 0x7FFFFF != 0 {
        let mantissa = v & 0xFFFF;
        let exponent = ((v >> 16) & 0x7F) + 64;
        let sign = (v >> 23) & 1;
        (mantissa << 7) | (exponent << 23) | (sign << 31)
    } else {
        (v & 0x800000) << 8
    };
    f32::from_bits(bits)
}

/// `PICAVectorFloat24` (X, Y, Z, W) from its three words.
fn vec_f24(w: [u32; 3]) -> [f32; 4] {
    [
        float24(w[2] & 0xFFFFFF),
        float24((w[2] >> 24) | ((w[1] & 0xFFFF) << 8)),
        float24((w[1] >> 16) | ((w[0] & 0xFF) << 16)),
        float24(w[0] >> 8),
    ]
}

fn enum_name(names: &[&str], v: u32) -> String {
    names.get(v as usize).map(|s| s.to_string()).unwrap_or_else(|| v.to_string())
}
const COMBINER_MODE: [&str; 10] = ["Replace", "Modulate", "Add", "AddSigned", "Interpolate", "Subtract", "DotProduct3Rgb", "DotProduct3Rgba", "MultAdd", "AddMult"];
const COMBINER_SCALE: [&str; 3] = ["One", "Two", "Four"];
const ALPHA_OP: [&str; 8] = ["Alpha", "OneMinusAlpha", "Red", "OneMinusRed", "Green", "OneMinusGreen", "Blue", "OneMinusBlue"];
const BLEND_FUNC: [&str; 15] = [
    "Zero", "One", "SourceColor", "OneMinusSourceColor", "DestinationColor", "OneMinusDestinationColor", "SourceAlpha",
    "OneMinusSourceAlpha", "DestinationAlpha", "OneMinusDestinationAlpha", "ConstantColor", "OneMinusConstantColor",
    "ConstantAlpha", "OneMinusConstantAlpha", "SourceAlphaSaturate",
];
const TEST_FUNC: [&str; 8] = ["Never", "Always", "Equal", "Notequal", "Less", "Lequal", "Greater", "Gequal"];
const FACE_CULLING: [&str; 3] = ["Never", "FrontFace", "BackFace"];
const BLEND_MODE: [&str; 2] = ["LogicalOp", "Blend"];
const WRAP: [&str; 4] = ["ClampToEdge", "ClampToBorder", "Repeat", "Mirror"];
const TEXCOORD_CONFIG: [&str; 6] = ["Config0120", "Config0110", "Config0111", "Config0112", "Config0121", "Config0122"];
const TRANSLUCENCY: [&str; 9] = ["LayerConfig0", "LayerConfig1", "LayerConfig2", "LayerConfig3", "LayerConfig4", "LayerConfig5", "LayerConfig6", "LayerConfig7", "LayerConfig8"];
const TRANSFORM_TYPE: [&str; 3] = ["DccMaya", "DccSoftImage", "Dcc3dsMax"];
const MAPPING_TYPE: [&str; 6] = ["UvCoordinateMap", "CameraCubeEnvMap", "CameraSphereEnvMap", "ProjectionMap", "Shadow", "ShadowBox"];
const SKINNING: [&str; 3] = ["None", "Smooth", "Rigid"];
const ATTRIBUTE: [&str; 22] = [
    "Position", "Normal", "Tangent", "Color", "TexCoord0", "TexCoord1", "TexCoord2", "BoneIndex", "BoneWeight", "UserAttribute0",
    "UserAttribute1", "UserAttribute2", "UserAttribute3", "UserAttribute4", "UserAttribute5", "UserAttribute6", "UserAttribute7",
    "UserAttribute8", "UserAttribute9", "UserAttribute10", "UserAttribute11", "Interleave",
];

fn combiner_source(v: u32) -> String {
    match v {
        0 => "PrimaryColor".into(),
        1 => "FragmentPrimaryColor".into(),
        2 => "FragmentSecondaryColor".into(),
        3 => "Texture0".into(),
        4 => "Texture1".into(),
        5 => "Texture2".into(),
        6 => "Texture3".into(),
        13 => "PreviousBuffer".into(),
        14 => "Constant".into(),
        15 => "Previous".into(),
        v => v.to_string(),
    }
}
fn color_op(v: u32) -> String {
    match v {
        0 => "Color".into(),
        1 => "OneMinusColor".into(),
        2 => "Alpha".into(),
        3 => "OneMinusAlpha".into(),
        4 => "Red".into(),
        5 => "OneMinusRed".into(),
        8 => "Green".into(),
        9 => "OneMinusGreen".into(),
        12 => "Blue".into(),
        13 => "OneMinusBlue".into(),
        v => v.to_string(),
    }
}
fn light_type(v: u8) -> String {
    match v {
        1 => "Hemisphere".into(),
        2 => "Ambient".into(),
        4 => "Vertex".into(),
        8 => "Fragment".into(),
        5 => "VertexDir".into(),
        6 => "VertexPoint".into(),
        7 => "VertexSpot".into(),
        9 => "FragmentDir".into(),
        10 => "FragmentPoint".into(),
        11 => "FragmentSpot".into(),
        v => v.to_string(),
    }
}

/// A float as System.Text.Json writes it (shortest float32 digits; whole numbers without a point).
fn jf(x: f32) -> Value {
    if x.is_finite() && x.fract() == 0.0 && x.abs() < 1e15 {
        return Value::from(x as i64);
    }
    // shortest digit count, then correctly rounded (ties to even) like .NET: -19.5078125 -> -19.507812
    Value::from(dotnet_f32(x))
}

/// The f64 a JSON reader gets from System.Text.Json's text of float32 `x`: the shortest digits,
/// correctly rounded (ties to even) unless that string no longer reads back as `x`.
pub fn dotnet_f32(x: f32) -> f64 {
    let sci = format!("{:e}", x);
    let n = sci.split_once('e').map(|(m, _)| m.chars().filter(|c| c.is_ascii_digit()).count()).unwrap_or(1);
    let even = format!("{:.*e}", n.max(1) - 1, x);
    let text = if even.parse::<f32>() == Ok(x) { even } else { sci };
    text.parse::<f64>().unwrap_or(x as f64)
}
fn jfs(v: &[f32]) -> Value {
    Value::Array(v.iter().map(|&x| jf(x)).collect())
}

#[derive(Clone, Default)]
struct Stage {
    src_color: [u32; 3],
    src_alpha: [u32; 3],
    op_color: [u32; 3],
    op_alpha: [u32; 3],
    comb_color: u32,
    comb_alpha: u32,
    color: [u8; 4],
    scale_color: u32,
}

struct Params {
    flags: u16,
    tex_coords: Vec<(u8, u8, [f32; 2], f32, [f32; 2])>, // transform type, mapping, scale, rotation, translation
    light_set: u16,
    emission: [u8; 4],
    ambient: [u8; 4],
    diffuse: [u8; 4],
    layer_config: u8,
    /// what each texture unit's coordinates come from: 0..2 = UV set, 3 / 4 = generated (vertex shader uniform 10)
    tex_sources: [f32; 3],
    shader_reference: String,
    stages: Vec<Stage>,
    blend_mode: u32,
    blend_src: u32,
    blend_dst: u32,
    alpha_test: Option<(u32, u8)>,
    depth_write: bool,
    cull: u32,
}

struct Material {
    params: Params,
    tex: [String; 3],
    name: String,
    wrap: Vec<(u32, u32)>,
}

fn rgba(r: &R, o: usize) -> Result<[u8; 4], String> {
    Ok([r.u8(o)?, r.u8(o + 1)?, r.u8(o + 2)?, r.u8(o + 3)?])
}

/// Follows the vertex shader uniform writes of a command stream and keeps x, y, z of uniform 10.
#[derive(Default)]
struct Uniforms {
    word: u32,
    as_f32: bool,
    packed: [u32; 3],
    sources: [f32; 3],
}

impl Uniforms {
    const SOURCES: u32 = 10;

    fn feed(&mut self, reg: u32, params: &[u32]) {
        match reg {
            0x2C0 => {
                self.word = (params[0] & 0xFF) << 2;
                self.as_f32 = params[0] >> 31 != 0;
            }
            0x2C1..=0x2C8 => {
                for &p in params {
                    let (uniform, part) = ((self.word >> 2) & 0x5F, (self.word & 3) as usize);
                    let ours = uniform == Self::SOURCES;
                    if self.as_f32 {
                        // stored w, z, y, x
                        if ours && part > 0 {
                            self.sources[3 - part] = f32::from_bits(p);
                        }
                    } else {
                        // three words hold all four values
                        self.packed[part.min(2)] = p;
                        if part == 2 {
                            self.word += 1;
                            if ours {
                                let v = vec_f24(self.packed);
                                self.sources = [v[0], v[1], v[2]];
                            }
                        }
                    }
                    self.word += 1;
                }
            }
            _ => {}
        }
    }
}

/// `H3DMaterialParams` at `p` (+ its Deserialize: the fragment shader command stream).
fn read_params(r: &R, p: usize) -> Result<Params, String> {
    let mut tex_coords = Vec::new();
    for i in 0..3 {
        let o = p + 0x0C + i * 24;
        tex_coords.push((r.u8(o + 1)?, r.u8(o + 2)?, [r.f32(o + 4)?, r.f32(o + 8)?], r.f32(o + 12)?, [r.f32(o + 16)?, r.f32(o + 20)?]));
    }
    let mut prm = Params {
        flags: r.u16(p + 4)?,
        tex_coords,
        light_set: r.u16(p + 0x54)?,
        emission: rgba(r, p + 0x58)?,
        ambient: rgba(r, p + 0x5C)?,
        diffuse: rgba(r, p + 0x60)?,
        layer_config: r.u8(p + 0xA4)?,
        tex_sources: [0.0; 3],
        shader_reference: r.str_at(p + 0xD4 + 12 * 4)?.unwrap_or_default(),
        stages: vec![Stage::default(); 6],
        blend_mode: 0,
        blend_src: 0,
        blend_dst: 0,
        alpha_test: None,
        depth_write: false,
        cull: 0,
    };
    let mut uniforms = Uniforms::default();
    for (reg, params) in commands(&r.words(p + 0xC8)?)? {
        uniforms.feed(reg, &params);
        let v = params[0];
        let mut stage = ((reg >> 3) & 7) as usize;
        if stage >= 6 {
            stage -= 2;
        }
        let is_stage = matches!(reg, 0xC0..=0xDC | 0xF0..=0xFC);
        match (reg, is_stage) {
            (_, true) if matches!(reg & 7, 0..=4) && stage < 6 => {
                let st = &mut prm.stages[stage];
                match reg & 7 {
                    0 => {
                        st.src_color = [v & 0xF, (v >> 4) & 0xF, (v >> 8) & 0xF];
                        st.src_alpha = [(v >> 16) & 0xF, (v >> 20) & 0xF, (v >> 24) & 0xF];
                    }
                    1 => {
                        st.op_color = [v & 0xF, (v >> 4) & 0xF, (v >> 8) & 0xF];
                        st.op_alpha = [(v >> 12) & 7, (v >> 16) & 7, (v >> 20) & 7];
                    }
                    2 => {
                        st.comb_color = v & 0xF;
                        st.comb_alpha = (v >> 16) & 0xF;
                    }
                    3 => st.color = v.to_le_bytes(),
                    _ => st.scale_color = v & 3,
                }
            }
            (0x100, _) => prm.blend_mode = (v >> 8) & 1,
            (0x101, _) => {
                prm.blend_src = (v >> 16) & 0xF;
                prm.blend_dst = (v >> 20) & 0xF;
            }
            (0x104, _) => prm.alpha_test = if v & 1 != 0 { Some(((v >> 4) & 7, (v >> 8) as u8)) } else { None },
            (0x107, _) => prm.depth_write = v & 0x1000 != 0,
            (0x040, _) => prm.cull = v & 3,
            _ => {}
        }
    }
    prm.tex_sources = uniforms.sources;
    Ok(prm)
}

struct SubMesh {
    skinning: u8,
    bone_indices: Vec<u16>,
    ibo: u32,
    indices: usize,
}

struct Mesh {
    material: u16,
    node: u16,
    priority: u16,
    vbo: u32,
    attributes: Vec<u32>,
    fixed: Vec<(u32, [f32; 4])>,
    submeshes: Vec<SubMesh>,
    outline: Option<f32>,
}

fn read_metadata_outline(r: &R, p: usize) -> Result<Option<f32>, String> {
    if p == 0 {
        return Ok(None);
    }
    let (vp, n, _) = r.dict(p)?;
    for i in 0..n {
        let o = vp + i * 12; // name ptr, type u16, count u16, values ptr
        if r.str_at(o)?.as_deref() == Some("$Outline") {
            let kind = r.u16(o + 4)?;
            let (count, vals) = (r.u16(o + 6)?, r.u32(o + 8)? as usize);
            if count == 0 || vals == 0 {
                return Err("$Outline without values".into());
            }
            return Ok(Some(match kind {
                0 => r.i32(vals)? as f32,
                1 => r.f32(vals)?,
                _ => return Err("$Outline is not a number".into()),
            }));
        }
    }
    Ok(None)
}

/// `H3DMesh` stored in place at `o` (+ its Deserialize: the enable command stream).
fn read_mesh(r: &R, o: usize) -> Result<Mesh, String> {
    let (mut formats, mut attrs, mut perm) = (0u64, 0u64, 0u64);
    let (mut vbo, mut total, mut fixed_index) = (0u32, 0usize, 0usize);
    let mut fixed = [[0u32; 3]; 12];
    for (reg, params) in commands(&r.words(o + 8)?)? {
        let v = params[0];
        match reg {
            0x201 => formats |= v as u64,
            0x202 => formats |= (v as u64) << 32,
            0x203 => vbo = v,
            0x204 => attrs |= v as u64,
            0x205 => attrs |= ((v & 0xFFFF) as u64) << 32,
            0x232 => fixed_index = v as usize,
            0x233..=0x235 => {
                let slot = fixed.get_mut(fixed_index).ok_or("fixed attribute index out of range")?;
                slot[(reg - 0x233) as usize] = v;
            }
            0x242 => total = v as usize + 1,
            0x2BB => perm |= v as u64,
            0x2BC => perm |= (v as u64) << 32,
            _ => {}
        }
    }
    let (mut attributes, mut fixed_attrs) = (Vec::new(), Vec::new());
    for i in 0..total {
        if (formats >> (48 + i)) & 1 != 0 {
            let f = fixed.get(i).ok_or("fixed attribute index out of range")?;
            fixed_attrs.push((((perm >> (i * 4)) & 0xF) as u32, vec_f24(*f)));
        } else {
            let pidx = (attrs >> (i * 4)) & 0xF;
            attributes.push(((perm >> (pidx * 4)) & 0xF) as u32);
        }
    }
    let (sp, sn) = r.list(o + 16)?;
    let mut submeshes = Vec::new();
    for k in 0..sn {
        let s = sp + k * 52;
        let count = r.u16(s + 2)? as usize;
        let bone_indices: Vec<u16> = (0..20).map(|b| r.u16(s + 4 + b * 2)).collect::<Result<_, _>>()?;
        let (mut ibo, mut n) = (0u32, 0usize);
        for (reg, params) in commands(&r.words(s + 44)?)? {
            match reg {
                0x227 => ibo = params[0],
                0x228 => n = params[0] as usize,
                _ => {}
            }
        }
        let start = (ibo & 0x7FFFFFFF) as usize;
        r.need(start, n * if ibo >> 31 != 0 { 2 } else { 1 })?;
        if count > 20 {
            return Err("more than 20 bone indices".into());
        }
        submeshes.push(SubMesh { skinning: r.u8(s)?, bone_indices: bone_indices[..count].to_vec(), ibo: ibo & 0x7FFFFFFF, indices: n });
    }
    Ok(Mesh {
        material: r.u16(o)?,
        node: r.u16(o + 4)?,
        priority: r.u16(o + 6)? & 0xFF,
        vbo,
        attributes,
        fixed: fixed_attrs,
        submeshes,
        outline: read_metadata_outline(r, r.u32(o + 52)? as usize)?,
    })
}

struct Bone {
    parent: i16,
    scale: [f32; 3],
    rotation: [f32; 3],
    translation: [f32; 3],
}

struct Model {
    name: String,
    materials: Vec<Material>,
    meshes: Vec<Mesh>,
    bones: Vec<Bone>,
    visibility: Vec<bool>,
    node_names: Vec<String>,
}

fn read_model(r: &R, p: usize) -> Result<Model, String> {
    let (mp, mn, _) = r.dict(p + 52)?;
    let mut materials = Vec::new();
    for i in 0..mn {
        let o = mp + i * 44;
        let params = read_params(r, r.u32(o)? as usize)?;
        let mappers = r.u32(o + 24)? as usize;
        if mappers == 0 {
            return Err("material without texture mappers".into());
        }
        let wrap = (0..3).map(|k| Ok((r.u8(mappers + k * 16 + 1)? as u32, r.u8(mappers + k * 16 + 2)? as u32))).collect::<Result<_, String>>()?;
        materials.push(Material {
            params,
            tex: [r.str_at(o + 28)?.unwrap_or_default(), r.str_at(o + 32)?.unwrap_or_default(), r.str_at(o + 36)?.unwrap_or_default()],
            name: r.str_at(o + 40)?.unwrap_or_default(),
            wrap,
        });
    }
    let (sp, sn) = r.list(p + 64)?;
    let meshes = (0..sn).map(|i| read_mesh(r, sp + i * 56)).collect::<Result<Vec<_>, _>>()?;
    let (bp, bn, _) = r.dict(p + 112)?;
    let mut bones = Vec::new();
    for i in 0..bn {
        let o = bp + i * 100;
        bones.push(Bone { parent: r.u16(o + 4)? as i16, scale: r.v3(o + 8)?, rotation: r.v3(o + 20)?, translation: r.v3(o + 32)? });
    }
    let (vp, vn) = r.list(p + 124)?;
    let mut visibility = Vec::with_capacity(vn);
    for i in 0..vn {
        visibility.push((r.u32(vp + (i / 32) * 4)? >> (i % 32)) & 1 != 0);
    }
    Ok(Model {
        name: r.str_at(p + 132)?.unwrap_or_default(),
        materials,
        meshes,
        bones,
        visibility,
        node_names: r.tree_names(r.u32(p + 140)? as usize)?,
    })
}

struct Light {
    name: String,
    kind: u8,
    translation: [f32; 3],
    ambient: [u8; 4],
    diffuse: [u8; 4],
    direction: [f32; 3],
}

struct Scene {
    models: Vec<Model>,
    lights: Vec<Light>,
    light_sets: Vec<(i32, Vec<String>)>,
}

fn read_scene(data: &[u8]) -> Result<Scene, String> {
    let r = relocate(data)?;
    let contents = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
    let dict_at = |i: usize| r.dict(contents + i * 12);
    let (mp, mn, _) = dict_at(0)?;
    let models = (0..mn).map(|i| read_model(&r, r.u32(mp + i * 4)? as usize)).collect::<Result<Vec<_>, _>>()?;
    let (lp, ln, _) = dict_at(5)?;
    let mut lights = Vec::new();
    for i in 0..ln {
        let p = r.u32(lp + i * 4)? as usize;
        let kind = r.u8(p + 40)?;
        lights.push(Light {
            name: r.str_at(p)?.unwrap_or_default(),
            kind,
            translation: r.v3(p + 28)?,
            ambient: rgba(&r, p + 48)?,
            diffuse: rgba(&r, p + 52)?,
            direction: r.v3(p + 64)?,
        });
    }
    let (sp, sn, _) = dict_at(14)?;
    let mut light_sets = Vec::new();
    for i in 0..sn {
        let p = r.u32(sp + i * 4)? as usize;
        let (lsp, lsn) = r.list(p + 12)?;
        for k in 0..lsn {
            let o = lsp + k * 12;
            let (np, nn) = r.list(o + 4)?;
            let names = (0..nn).map(|j| Ok(r.str_at(np + j * 4)?.unwrap_or_default())).collect::<Result<Vec<_>, String>>()?;
            light_sets.push((r.i32(o)?, names));
        }
    }
    Ok(Scene { models, lights, light_sets })
}

// ------------------------------------------------------------------ the two dumps

fn stage_str(comb: u32, src: &[u32; 3]) -> String {
    format!("{}({})", enum_name(&COMBINER_MODE, comb), src.iter().map(|&s| combiner_source(s)).collect::<Vec<_>>().join(","))
}

/// `DumpMaterials` entries of one BCH.
pub fn material_entries(data: &[u8]) -> Result<Vec<Value>, String> {
    let scene = read_scene(data)?;
    Ok(material_entries_from_scene(&scene))
}

fn material_entries_from_scene(scene: &Scene) -> Vec<Value> {
    let is_fragment = |k: u8| (8..=11).contains(&k);
    let mut light_sets: Vec<(i32, Value)> = Vec::new();
    for (index, names) in &scene.light_sets {
        let list: Vec<Value> = names
            .iter()
            .filter_map(|n| scene.lights.iter().find(|l| &l.name == n))
            .filter(|l| is_fragment(l.kind))
            .map(|l| {
                json!({
                    "name": l.name, "type": light_type(l.kind),
                    "ambient": [l.ambient[0], l.ambient[1], l.ambient[2]],
                    "diffuse": [l.diffuse[0], l.diffuse[1], l.diffuse[2]],
                    "direction": jfs(&l.direction), "position": jfs(&l.translation),
                })
            })
            .collect();
        match light_sets.iter_mut().find(|(i, _)| i == index) {
            Some((_, v)) => *v = Value::Array(list),
            None => light_sets.push((*index, Value::Array(list))),
        }
    }
    let mut list: Vec<Value> = Vec::new();
    for model in &scene.models {
        for mesh in &model.meshes {
            let mat = model.materials.get(mesh.material as usize);
            for (s, sm) in mesh.submeshes.iter().enumerate() {
                let mut e = Map::new();
                let prm = mat.map(|m| &m.params);
                let stages = |n: usize| -> Vec<&Stage> { prm.map(|p| p.stages.iter().take(n).collect()).unwrap_or_default() };
                e.insert("model".into(), model.name.clone().into());
                e.insert("mesh".into(), list.len().into());
                e.insert("submesh".into(), s.into());
                e.insert("material".into(), mesh.material.into());
                e.insert("material_name".into(), mat.map(|m| m.name.clone()).unwrap_or_default().into());
                for k in 0..3 {
                    e.insert(format!("tex{k}"), mat.map(|m| m.tex[k].clone()).unwrap_or_default().into());
                }
                e.insert("vbo".into(), mesh.vbo.into());
                e.insert("ibo".into(), sm.ibo.into());
                e.insert("texcoord_config".into(), prm.map(|p| enum_name(&TEXCOORD_CONFIG, (p.layer_config >> 4) as u32)).unwrap_or_default().into());
                e.insert("tex_sources".into(), prm.map(|p| p.tex_sources.iter().map(|&x| x as i32).collect::<Vec<_>>()).unwrap_or_default().into());
                e.insert("tev".into(), stages(2).iter().map(|st| stage_str(st.comb_color, &st.src_color)).collect::<Vec<_>>().into());
                e.insert("tev_alpha".into(), stages(6).iter().map(|st| stage_str(st.comb_alpha, &st.src_alpha)).collect::<Vec<_>>().into());
                e.insert("tev_alpha_ops".into(), stages(2).iter().map(|st| {
                    let args: Vec<String> = (0..3).map(|k| format!("{}:{}", combiner_source(st.src_alpha[k]), enum_name(&ALPHA_OP, st.op_alpha[k]))).collect();
                    format!("{}({})", enum_name(&COMBINER_MODE, st.comb_alpha), args.join(","))
                }).collect::<Vec<_>>().into());
                e.insert("tev_full".into(), Value::Array(stages(6).iter().map(|st| json!({
                    "op": enum_name(&COMBINER_MODE, st.comb_color),
                    "src": st.src_color.iter().map(|&x| combiner_source(x)).collect::<Vec<_>>(),
                    "arg": st.op_color.iter().map(|&x| color_op(x)).collect::<Vec<_>>(),
                    "scale": enum_name(&COMBINER_SCALE, st.scale_color),
                    "const": st.color,
                })).collect()));
                let col3 = |c: [u8; 4]| json!([c[0], c[1], c[2]]);
                e.insert("mat_ambient".into(), prm.map(|p| col3(p.ambient)).unwrap_or(Value::Null));
                e.insert("mat_diffuse".into(), prm.map(|p| col3(p.diffuse)).unwrap_or(Value::Null));
                e.insert("mat_emission".into(), prm.map(|p| col3(p.emission)).unwrap_or(Value::Null));
                e.insert("shader".into(), prm.map(|p| p.shader_reference.clone()).unwrap_or_default().into());
                e.insert("cull".into(), prm.map(|p| enum_name(&FACE_CULLING, p.cull)).unwrap_or_default().into());
                e.insert("fixed_color".into(), mesh.fixed.iter().find(|(n, _)| *n == 3).map(|(_, v)| jfs(v)).unwrap_or(Value::Null));
                // constant UVs of the sets the vertices leave out
                e.insert("fixed_uv".into(), Value::Object(mesh.fixed.iter().filter(|(n, _)| (4..=6).contains(n)).map(|(n, v)| ((n - 4).to_string(), jfs(&v[..2]))).collect()));
                e.insert("outline".into(), mesh.outline.map(jf).unwrap_or(Value::Null));
                e.insert("attributes".into(), mesh.attributes.iter().map(|&a| enum_name(&ATTRIBUTE, a)).collect::<Vec<_>>().into());
                e.insert("tev_color_ops".into(), stages(2).iter().map(|st| {
                    let args: Vec<String> = (0..3).map(|k| format!("{}:{}", combiner_source(st.src_color[k]), color_op(st.op_color[k]))).collect();
                    format!("{}({})", enum_name(&COMBINER_MODE, st.comb_color), args.join(","))
                }).collect::<Vec<_>>().into());
                e.insert("tev_scale".into(), stages(2).iter().map(|st| enum_name(&COMBINER_SCALE, st.scale_color)).collect::<Vec<_>>().into());
                e.insert("tev_const".into(), Value::Array(stages(2).iter().map(|st| json!(st.color)).collect()));
                e.insert("fog".into(), prm.is_some_and(|p| p.flags & (1 << 4) != 0).into());
                e.insert("frag_light".into(), prm.is_some_and(|p| p.flags & 1 != 0).into());
                e.insert("lights".into(), prm.and_then(|p| light_sets.iter().find(|(i, _)| *i == p.light_set as i32)).map(|(_, v)| v.clone()).unwrap_or(Value::Null));
                e.insert("blend_mode".into(), prm.map(|p| enum_name(&BLEND_MODE, p.blend_mode)).unwrap_or_default().into());
                e.insert("blend".into(), prm.map(|p| format!("{},{}", enum_name(&BLEND_FUNC, p.blend_src), enum_name(&BLEND_FUNC, p.blend_dst))).unwrap_or_default().into());
                e.insert("alpha_test".into(), prm.and_then(|p| p.alpha_test).map(|(f, r)| format!("{},{r}", enum_name(&TEST_FUNC, f))).unwrap_or_default().into());
                e.insert("depth_write".into(), prm.map(|p| p.depth_write).unwrap_or(true).into());
                e.insert("layer".into(), prm.map(|p| enum_name(&TRANSLUCENCY, (p.layer_config & 0xF) as u32)).unwrap_or_default().into());
                let node = mesh.node as usize;
                e.insert("node".into(), model.node_names.get(node).cloned().unwrap_or_default().into());
                e.insert("visible".into(), model.visibility.get(node).copied().unwrap_or(true).into());
                e.insert("priority".into(), mesh.priority.into());
                e.insert("uv_coords".into(), Value::Array(prm.map(|p| p.tex_coords.iter().map(|(t, m, sc, rot, tr)| json!({
                    "scale": jfs(sc), "rotation": jf(*rot), "translation": jfs(tr),
                    "type": enum_name(&TRANSFORM_TYPE, *t as u32), "mapping": enum_name(&MAPPING_TYPE, *m as u32),
                })).collect()).unwrap_or_default()));
                e.insert("wrap".into(), Value::Array(mat.map(|m| m.wrap.iter().map(|&(u, v)| json!([enum_name(&WRAP, u), enum_name(&WRAP, v)])).collect()).unwrap_or_default()));
                list.push(Value::Object(e));
            }
        }
    }
    list
}

type M4 = [[f32; 4]; 4];

fn mul(a: &M4, b: &M4) -> M4 {
    let mut r = [[0.0f32; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            // .NET 9 Matrix4x4.Multiply: Vector4.MultiplyAddEstimate chain (FMA on this hardware)
            r[i][j] = a[i][3].mul_add(b[3][j], a[i][2].mul_add(b[2][j], a[i][1].mul_add(b[1][j], a[i][0] * b[0][j])));
        }
    }
    r
}

fn identity() -> M4 {
    [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]
}

/// `H3DBone.Transform`: scale * rotX * rotY * rotZ * translation (System.Numerics, row vectors).
fn bone_transform(b: &Bone) -> M4 {
    let mut s = identity();
    s[0][0] = b.scale[0];
    s[1][1] = b.scale[1];
    s[2][2] = b.scale[2];
    let (cx, sx) = (b.rotation[0].cos(), b.rotation[0].sin());
    let (cy, sy) = (b.rotation[1].cos(), b.rotation[1].sin());
    let (cz, sz) = (b.rotation[2].cos(), b.rotation[2].sin());
    let mut rx = identity();
    rx[1][1] = cx;
    rx[1][2] = sx;
    rx[2][1] = -sx;
    rx[2][2] = cx;
    let mut ry = identity();
    ry[0][0] = cy;
    ry[0][2] = -sy;
    ry[2][0] = sy;
    ry[2][2] = cy;
    let mut rz = identity();
    rz[0][0] = cz;
    rz[0][1] = sz;
    rz[1][0] = -sz;
    rz[1][1] = cz;
    let mut t = identity();
    t[3][0] = b.translation[0];
    t[3][1] = b.translation[1];
    t[3][2] = b.translation[2];
    mul(&mul(&mul(&mul(&s, &rx), &ry), &rz), &t)
}

fn world_transform(bones: &[Bone], index: usize) -> Result<M4, String> {
    let mut m = identity();
    let mut b = index;
    for _ in 0..=bones.len() {
        m = mul(&m, &bone_transform(&bones[b]));
        let parent = bones[b].parent;
        if parent == -1 {
            return Ok(m);
        }
        b = usize::try_from(parent).ok().filter(|&p| p < bones.len()).ok_or("bone parent out of range")?;
    }
    Err("bone parent loop".into())
}

/// `DumpSkin` entries of one BCH; None when no draw needs bone placement (SpicaRef leaves the file out).
pub fn skin_entries(data: &[u8]) -> Result<Option<Vec<Value>>, String> {
    let scene = read_scene(data)?;
    skin_entries_from_scene(&scene)
}

fn skin_entries_from_scene(scene: &Scene) -> Result<Option<Vec<Value>>, String> {
    let mut draws = Vec::new();
    let mut any = false;
    for model in &scene.models {
        let mut world_cache: Vec<Option<M4>> = vec![None; model.bones.len()];
        for mesh in &model.meshes {
            let fixed_bone = mesh.fixed.iter().filter(|(n, _)| *n == 7).next_back().map(|(_, v)| v[0] as i32);
            for sm in &mesh.submeshes {
                let mut d = Map::new();
                d.insert("skinning".into(), enum_name(&SKINNING, sm.skinning as u32).into());
                d.insert("indices".into(), sm.indices.into());
                d.insert("vbo".into(), mesh.vbo.into());
                d.insert("ibo".into(), sm.ibo.into());
                if model.bones.is_empty() || sm.skinning == 1 {
                    draws.push(Value::Object(d));
                    continue;
                }
                let mut palette = Vec::with_capacity(sm.bone_indices.len());
                for &b in &sm.bone_indices {
                    let bi = b as usize;
                    let m = if bi < model.bones.len() {
                        if let Some(cached) = world_cache[bi] {
                            cached
                        } else {
                            let w = world_transform(&model.bones, bi)?;
                            world_cache[bi] = Some(w);
                            w
                        }
                    } else {
                        identity()
                    };
                    if m != identity() {
                        any = true;
                    }
                    palette.push(jfs(&[m[0][0], m[0][1], m[0][2], m[1][0], m[1][1], m[1][2], m[2][0], m[2][1], m[2][2], m[3][0], m[3][1], m[3][2]]));
                }
                d.insert("palette".into(), Value::Array(palette));
                if let Some(fb) = fixed_bone {
                    d.insert("fixed_bone".into(), fb.into());
                }
                draws.push(Value::Object(d));
            }
        }
    }
    Ok(if any { Some(draws) } else { None })
}

/// Index buffer -> vertex buffer of every draw (positions in the file).
pub fn draw_buffers(bch: &[u8]) -> Result<std::collections::HashMap<u64, u64>, String> {
    let scene = read_scene(bch)?;
    Ok(scene.models.iter().flat_map(|m| &m.meshes).flat_map(|m| m.submeshes.iter().map(|s| (s.ibo as u64, m.vbo as u64))).collect())
}

/// The two maps of one BCH, under `key`.
pub fn maps_of(key: &str, bch: &[u8]) -> Result<crate::bch::Maps, String> {
    let scene = read_scene(bch)?;
    let value = |v: Result<Value, serde_json::Error>| v.map_err(|e| e.to_string());
    let mut maps = crate::bch::Maps::default();
    maps.material.insert(key.into(), value(serde_json::to_value(material_entries_from_scene(&scene)))?);
    if let Some(s) = skin_entries_from_scene(&scene)? {
        maps.skin.insert(key.into(), value(serde_json::to_value(s))?);
    }
    Ok(maps)
}

/// `dqxi model-maps`: `material_map.json.gz` and `skin_map.json.gz` for every BCH under game_data/
/// (what `tools/setup_project.py`'s .NET step writes). Keys are `game_data/...` paths with `/`.
pub fn write_maps(root: &std::path::Path, out_dir: &std::path::Path, log: &(dyn Fn(String) + Sync)) -> std::io::Result<()> {
    use rayon::prelude::*;
    let data = root.join("game_data");
    let (mut files, romfs_files) = rayon::join(
        || crate::convert::rglob(&data.join("packs"), "bch"),
        || crate::convert::rglob(&data.join("romfs"), "bch"),
    );
    files.extend(romfs_files);
    if let Some(only) = std::env::var_os("DQXI_ONLY") {
        let only = only.to_string_lossy().to_lowercase();
        files.retain(|s| only.split(',').any(|o| s.to_string_lossy().to_lowercase().contains(o)));
    }
    let keyed: Vec<(String, &std::path::PathBuf)> = files
        .iter()
        .map(|p| (p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/"), p))
        .collect();
    log(format!("Reading {} BCH files for the material / skin maps...", keyed.len()));
    let results: Vec<(String, Result<(String, Option<String>), String>)> = keyed
        .par_iter()
        .map(|(key, path)| {
            let r = std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| {
                let scene = read_scene(&b)?;
                let m_json = serde_json::to_string(&material_entries_from_scene(&scene)).map_err(|e| e.to_string())?;
                let s_json = match skin_entries_from_scene(&scene)? {
                    Some(s) => Some(serde_json::to_string(&s).map_err(|e| e.to_string())?),
                    None => None,
                };
                Ok((m_json, s_json))
            });
            (key.clone(), r)
        })
        .collect();
    let (mut materials, mut skins, mut failed): (Vec<(String, String)>, Vec<(String, String)>, usize) = (Vec::with_capacity(results.len()), Vec::new(), 0);
    for (key, r) in results {
        match r {
            Ok((m, s)) => {
                materials.push((key.clone(), m));
                if let Some(s) = s {
                    skins.push((key, s));
                }
            }
            Err(e) => {
                failed += 1;
                log(format!("  {key}: {e}"));
            }
        }
    }
    materials.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    skins.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    crate::extract::mkdirs(out_dir)?;
    let write_one = |name: &str, entries: Vec<(String, String)>| -> std::io::Result<()> {
        use std::io::Write;
        let f = std::fs::File::create(out_dir.join(name))?;
        let mut gz = flate2::write::GzEncoder::new(std::io::BufWriter::with_capacity(256 * 1024, f), flate2::Compression::fast());
        gz.write_all(b"{")?;
        for (i, (k, v)) in entries.iter().enumerate() {
            if i > 0 {
                gz.write_all(b",")?;
            }
            serde_json::to_writer(&mut gz, k).map_err(std::io::Error::other)?;
            gz.write_all(b":")?;
            gz.write_all(v.as_bytes())?;
        }
        gz.write_all(b"}")?;
        gz.finish()?;
        Ok(())
    };
    let (r1, r2) = rayon::join(
        || write_one("material_map.json.gz", materials),
        || write_one("skin_map.json.gz", skins),
    );
    r1?;
    r2?;
    log(format!("{} BCH ok, {failed} failed -> {}", keyed.len() - failed, out_dir.shown()));
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn texture_sources_come_from_uniform_10() {
        let mut u = super::Uniforms::default();
        // as f32, stored w z y x, right after uniform 9
        u.feed(0x2C0, &[0x8000_0009]);
        u.feed(0x2C1, &[7f32, 7.0, 7.0, 7.0, 0.0, 4.0, 0.0, 1.0].map(f32::to_bits));
        assert_eq!(u.sources, [1.0, 0.0, 4.0]);
    }

    #[test]
    fn floats_like_dotnet() {
        // .NET: (-19.5078125f).ToString() == "-19.507812", 1.90735E-06 stays, whole numbers are ints
        assert_eq!(super::jf(-19.5078125), serde_json::json!(-19.507812));
        assert_eq!(super::jf(1.90735e-6), serde_json::json!(1.90735e-6));
        assert_eq!(super::jf(2.0), serde_json::json!(2));
        assert_eq!(super::jf(-0.46147472), serde_json::json!(-0.46147472));
    }
}

// ------------------------------------------------------------------ material animations (`matanims`)

/// One element of a material animation: material name, `H3DTargetType` value and, for 2D vector
/// tracks, the X / Y key frames (frame, value) as SPICA decodes them.
pub struct MatAnimElement {
    pub material: String,
    pub target: u16,
    pub xy: Option<[Vec<(f32, f32)>; 2]>,
}

pub struct MatAnim {
    pub name: String,
    pub frames: f32,
    pub elements: Vec<MatAnimElement>,
}

/// `H3DFloatKeyFrameGroup` at `p` (revision > 0x20 layout).
fn key_frames(r: &R, p: usize) -> Result<Vec<(f32, f32)>, String> {
    let quant = r.u8(p + 13)?;
    let count = r.u16(p + 14)? as usize;
    let (vscale, voff, fscale) = (r.f32(p + 16)?, r.f32(p + 20)?, r.f32(p + 24)?);
    if quant == 8 {
        return Ok(vec![(0.0, r.f32(p + 32)?)]);
    }
    let mut at = r.u32(p + 32)? as usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let (frame, value, size): (f32, f32, usize) = match quant {
            0 => (r.f32(at)?, r.f32(at + 4)?, 16),
            1 => {
                let fv = r.u32(at)?;
                ((fv & 0xFFF) as f32, ((fv >> 12) & 0xFFFFF) as f32, 8)
            }
            2 => (r.u8(at)? as f32, r.u16(at + 1)? as f32, 6),
            3 => (r.f32(at)?, r.f32(at + 4)?, 12),
            4 => (r.u16(at)? as f32 * (1.0 / 32.0), r.u16(at + 2)? as f32, 6),
            5 => {
                let vs = r.u8(at + 1)? as u32 | (r.u8(at + 2)? as u32) << 8 | (r.u8(at + 3)? as u32) << 16;
                (r.u8(at)? as f32, (vs & 0xFFF) as f32, 4)
            }
            6 => (r.f32(at)?, r.f32(at + 4)?, 8),
            7 => {
                let fv = r.u32(at)?;
                ((fv & 0xFFF) as f32, ((fv >> 12) & 0xFFFFF) as f32, 4)
            }
            q => return Err(format!("Invalid Segment quantization {q}!")),
        };
        // C# float arithmetic, no fused multiply-add
        out.push((frame * fscale, std::hint::black_box(value * vscale) + voff));
        at += size;
    }
    Ok(out)
}

/// `h3d.MaterialAnimations` (dict 9 of the contents header).
pub fn material_anims(data: &[u8]) -> Result<Vec<MatAnim>, String> {
    let r = relocate(data)?;
    let contents = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
    let (ap, an, _) = r.dict(contents + 9 * 12)?;
    let mut out = Vec::with_capacity(an);
    for i in 0..an {
        let p = r.u32(ap + i * 4)? as usize;
        let (ep, en) = r.list(p + 12)?;
        let mut elements = Vec::with_capacity(en);
        for k in 0..en {
            let e = r.u32(ep + k * 4)? as usize;
            let prim = r.u16(e + 6)?;
            let xy = if prim == 2 {
                let flags = r.u32(e + 8)?;
                let mut axes: [Vec<(f32, f32)>; 2] = [vec![], vec![]];
                for (a, axis) in axes.iter_mut().enumerate() {
                    if flags & (0x100 << a) != 0 {
                        continue;
                    }
                    let w = e + 12 + 4 * a;
                    *axis = if flags & (1 << a) != 0 { vec![(0.0, r.f32(w)?)] } else { key_frames(&r, r.u32(w)? as usize)? };
                }
                Some(axes)
            } else {
                None
            };
            elements.push(MatAnimElement { material: r.str_at(e)?.unwrap_or_default(), target: r.u16(e + 4)?, xy });
        }
        out.push(MatAnim { name: r.str_at(p)?.unwrap_or_default(), frames: r.f32(p + 8)?, elements });
    }
    Ok(out)
}
