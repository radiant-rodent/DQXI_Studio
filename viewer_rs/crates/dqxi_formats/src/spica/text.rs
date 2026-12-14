//! BchBuild's text commands (`info`, `clips`, `clipdump`): the same lines, with .NET's float and enum text
//! (float.ToString(), `:F3`, Vector3/Vector4 `<x, y, z>`, enum names / [Flags] lists / numbers). The Python model
//! tools parse these lines (texture and material names, bone transforms, clip names and frame counts).

use std::fmt::Write;

use super::edit::{dict_items, name_of};
use super::graph::{Ext, Graph, Id, Seq, V};
use super::pica::float24;

type R<T> = Result<T, String>;

/// float.ToString() on .NET Core 3.0+: the shortest round-trip digits, fixed notation for decimal exponents -5 < e < 9
/// (precision 9), else `d.dddE+XX`.
pub fn net_f32(x: f32) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    // the shortest digit count, correctly rounded (ties to even) unless that no longer reads back as x
    let short = format!("{:e}", x);
    let n = short.split_once('e').map(|(m, _)| m.chars().filter(|c| c.is_ascii_digit()).count()).unwrap_or(1);
    let even = format!("{:.*e}", n.max(1) - 1, x);
    let sci = if even.parse::<f32>() == Ok(x) { even } else { short };
    let (mant, exp) = sci.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let neg = mant.starts_with('-');
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if exp >= 9 || exp < -4 {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        let _ = write!(out, "E{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs());
    } else if exp < 0 {
        out.push_str("0.");
        for _ in 0..(-exp - 1) {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        let e = exp as usize;
        if digits.len() <= e + 1 {
            out.push_str(&digits);
            for _ in digits.len()..e + 1 {
                out.push('0');
            }
        } else {
            out.push_str(&digits[..e + 1]);
            out.push('.');
            out.push_str(&digits[e + 1..]);
        }
    }
    out
}

/// `{x:F3}` on .NET Core 3.0+: the exact value rounded to 3 decimals, ties to even (what Rust's `{:.3}` does)
pub fn net_f3(x: f32) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    format!("{:.3}", x)
}

fn v3(v: [f32; 3]) -> String { format!("<{}, {}, {}>", net_f32(v[0]), net_f32(v[1]), net_f32(v[2])) }
fn v4(v: [f32; 4]) -> String { format!("<{}, {}, {}, {}>", net_f32(v[0]), net_f32(v[1]), net_f32(v[2]), net_f32(v[3])) }

/// a plain enum's ToString: its name, or the number when no member has that value
fn name(names: &[&str], v: u32) -> String { names.get(v as usize).map(|s| s.to_string()).unwrap_or_else(|| v.to_string()) }

/// a [Flags] enum's ToString: the member names in value order joined by ", ", or the number when bits stay unnamed
fn flags(members: &[(u32, &str)], v: u32) -> String {
    if v == 0 {
        return "0".into();
    }
    let mut rest = v;
    let mut parts = vec![];
    for &(bit, n) in members {
        if v & bit == bit {
            parts.push(n);
            rest &= !bit;
        }
    }
    if rest != 0 { v.to_string() } else { parts.join(", ") }
}

const TEX_FORMAT: [&str; 14] = ["RGBA8", "RGB8", "RGBA5551", "RGB565", "RGBA4", "LA8", "HiLo8", "L8", "A8", "LA4", "L4", "A4", "ETC1", "ETC1A4"];
const MODEL_FLAGS: [(u32, &str); 4] = [(1, "IsDrawingEnabled"), (2, "HasSkeleton"), (4, "HasSubMeshCulling"), (8, "HasSilhouette")];
const BONE_FLAGS: [(u32, &str); 12] = [
    (1 << 1, "IsMatrixDirty"), (1 << 2, "IsWorldMatrixUpdated"), (1 << 4, "IsCallBackEnabled"), (1 << 22, "IsSegmentScaleCompensate"),
    (1 << 23, "IsScaleUniform"), (1 << 25, "IsScaleVolumeOne"), (1 << 26, "IsRotationZero"), (1 << 27, "IsTranslationZero"),
    (1 << 28, "IsHiScaleUniform"), (1 << 29, "IsHiScaleVolumeOne"), (1 << 30, "IsHiRotationZero"), (1 << 31, "IsHiTranslationZero"),
];
const MESH_SKINNING: [&str; 3] = ["Mixed", "Rigid", "Smooth"];
const SUB_SKINNING: [&str; 3] = ["None", "Smooth", "Rigid"];
const MESH_TYPE: [&str; 2] = ["Normal", "Silhouette"];
const PRIM_MODE: [&str; 4] = ["Triangles", "TriangleStrip", "TriangleFan", "GeometryPrimitive"];
const ATTR_NAME: [&str; 22] = [
    "Position", "Normal", "Tangent", "Color", "TexCoord0", "TexCoord1", "TexCoord2", "BoneIndex", "BoneWeight", "UserAttribute0",
    "UserAttribute1", "UserAttribute2", "UserAttribute3", "UserAttribute4", "UserAttribute5", "UserAttribute6", "UserAttribute7",
    "UserAttribute8", "UserAttribute9", "UserAttribute10", "UserAttribute11", "Interleave",
];
const ATTR_FORMAT: [&str; 4] = ["Byte", "Ubyte", "Short", "Float"];
const TARGET_TYPE: [&str; 54] = [
    "Bone", "MaterialConstant0", "MaterialConstant1", "MaterialConstant2", "MaterialConstant3", "MaterialConstant4", "MaterialConstant5",
    "MaterialEmission", "MaterialAmbient", "MaterialDiffuse", "MaterialSpecular0", "MaterialSpecular1", "MaterialMapper0BorderCol",
    "MaterialMapper0Texture", "MaterialMapper1BorderCol", "MaterialMapper1Texture", "MaterialMapper2BorderCol", "MaterialMapper2Texture",
    "MaterialBlendColor", "MaterialTexCoord0Scale", "MaterialTexCoord0Rot", "MaterialTexCoord0Trans", "MaterialTexCoord1Scale",
    "MaterialTexCoord1Rot", "MaterialTexCoord1Trans", "MaterialTexCoord2Scale", "MaterialTexCoord2Rot", "MaterialTexCoord2Trans",
    "LightTransform", "LightAmbient", "LightDiffuse", "LightSpecular0", "LightSpecular1", "LightGround", "LightSky", "LightDirection",
    "LightAttenuationStart", "LightAttenuationEnd", "LightInterpolationFactor", "LightEnabled", "CameraTransform", "CameraTargetPos",
    "CameraTwist", "CameraUpVector", "CameraViewRotation", "CameraZNear", "CameraZFar", "CameraFovY", "CameraAspectRatio", "CameraHeight",
    "MeshNodeVisibility", "ModelVisibility", "FogColor", "MeshIndexNodeVisibility",
];
const PRIM_TYPE: [&str; 10] = ["Float", "Integer", "Vector2D", "Vector3D", "Transform", "RGBA", "Texture", "QuatTransform", "Boolean", "MtxTransform"];
const INTERP: [&str; 3] = ["Step", "Linear", "Hermite"];
const QUANT: [&str; 9] = [
    "Hermite128", "Hermite64", "Hermite48", "UnifiedHermite96", "UnifiedHermite48", "UnifiedHermite32", "StepLinear64", "StepLinear32", "Constant",
];
const LOOP: [&str; 4] = ["None", "Repeat", "MirroredRepeat", "RelativeRepeat"];

fn s(g: &Graph, id: Id, f: &str) -> String { g.get(id, f).str().map(|s| s.to_string()).unwrap_or_default() }
fn u(g: &Graph, id: Id, f: &str) -> u32 { g.get(id, f).as_u32() }
fn items(g: &Graph, root: Id, f: &str) -> Vec<Id> { g.get(root, f).id().map(|d| dict_items(g, d)).unwrap_or_default() }
fn vec3(v: &V) -> [f32; 3] { if let V::Vec3(a) = v { *a } else { [0.0; 3] } }

/// `BchBuild info FILE [x]` (x: also every bone)
pub fn info(data: &[u8], bones: bool) -> R<String> {
    let (g, root) = super::open(data)?;
    let mut o = String::new();
    let (bc, fc) = if let Ext::H3D { bc, fc, .. } = g.ext(root) { (*bc, *fc) } else { (0, 0) };
    let models = items(&g, root, "Models");
    let texs = items(&g, root, "Textures");
    let _ = writeln!(
        o,
        "compat {bc}/{fc} models {} tex {} mats {} anims {}",
        models.len(), texs.len(), items(&g, root, "Materials").len(), items(&g, root, "SkeletalAnimations").len()
    );
    for &t in &texs {
        let (w, h) = if let Ext::Texture(e) = g.ext(t) { (e.width, e.height) } else { (0, 0) };
        let _ = writeln!(o, "  tex {} {w}x{h} {} mips {}", s(&g, t, "_Name"), name(&TEX_FORMAT, u(&g, t, "_Format")), u(&g, t, "MipmapSize"));
    }
    for &m in &models {
        let mats = items(&g, m, "Materials");
        let skel = items(&g, m, "Skeleton");
        let meshes = g.get(m, "Meshes").id().map(|l| g.list_ids(l)).unwrap_or_default();
        let _ = writeln!(
            o,
            " model {} meshes {} mats {} bones {} flags {} layer? ",
            s(&g, m, "_Name"), meshes.len(), mats.len(), skel.len(), flags(&MODEL_FLAGS, u(&g, m, "Flags"))
        );
        if bones {
            for (i, &b) in skel.iter().enumerate() {
                let parent = if let V::I16(p) = g.get(b, "ParentIndex") { *p } else { 0 };
                // H3DBone.Flags masks out the billboard bits 16..18
                let fl = u(&g, b, "_Flags") & !(7 << 16);
                let _ = writeln!(
                    o,
                    "   bone {i} {} parent {parent} t {} r {} s {} flags {}",
                    s(&g, b, "_Name"), v3(vec3(g.get(b, "Translation"))), v3(vec3(g.get(b, "Rotation"))), v3(vec3(g.get(b, "Scale"))),
                    flags(&BONE_FLAGS, fl)
                );
            }
        }
        for &mt in &mats {
            let p = g.get(mt, "MaterialParams").id().ok_or("material without params")?;
            let _ = writeln!(
                o,
                "   mat {} tex0 {} tex1 {} shader {} lut {}",
                name_of(&g, mt).map(|s| s.to_string()).unwrap_or_default(), s(&g, mt, "Texture0Name"), s(&g, mt, "Texture1Name"),
                s(&g, p, "ShaderReference"), s(&g, p, "LUTDist0TableName")
            );
        }
        for (mi, &me) in meshes.iter().enumerate() {
            let Ext::Mesh(e) = g.ext(me) else { return Err("mesh without data".into()) };
            let attrs: Vec<String> = e
                .attributes
                .iter()
                .map(|a| format!("{}:{}x{}*{}", name(&ATTR_NAME, a.name), name(&ATTR_FORMAT, a.format), a.elements, net_f32(a.scale)))
                .collect();
            let fixed: Vec<String> = e
                .fixed
                .iter()
                .map(|f| {
                    let [w0, w1, w2] = f.words;
                    let (x, y, z, w) = (float24(w2 & 0xff_ffff), float24((w2 >> 24) | ((w1 & 0xffff) << 8)), float24((w1 >> 16) | ((w0 & 0xff) << 16)), float24(w0 >> 8));
                    format!("{}=X: {} Y: {} Z: {} W: {}", name(&ATTR_NAME, f.name), net_f32(x), net_f32(y), net_f32(z), net_f32(w))
                })
                .collect();
            let raw_len = e.raw_buffer.map(|r| g.seq(r).len()).unwrap_or(0);
            let stride = e.vertex_stride;
            let subs = g.get(me, "SubMeshes").id().map(|l| g.list_ids(l)).unwrap_or_default();
            let &sm = subs.first().ok_or("Index was out of range. Must be non-negative and less than the size of the collection. (Parameter 'index')")?;
            let bc = u(&g, sm, "BoneIndicesCount") as usize;
            let bi: Vec<String> = match g.get(sm, "_BoneIndices").id().map(|l| g.seq(l)) {
                Some(Seq::U16(v)) => v.iter().take(bc).map(|x| x.to_string()).collect(),
                _ => vec![],
            };
            let Ext::SubMesh(se) = g.ext(sm) else { return Err("submesh without data".into()) };
            let mflags = u(&g, me, "Flags");
            let key = u(&g, me, "Key");
            let _ = writeln!(
                o,
                "   mesh {mi} mat {} node {} layer {} prio {} skin {} stride {stride} verts {} posoff {} subs {} [{}] fixed [{}] bones0 [{}] subskin {} bools 0x{:X} type {} prim {}",
                u(&g, me, "MaterialIndex"), u(&g, me, "NodeIndex"), (key >> 8) & 3, key & 0xff, name(&MESH_SKINNING, (mflags >> 2) & 3),
                raw_len as i64 / (stride.max(1) as i64), v4(e.position_offset), subs.len(), attrs.join(" "), fixed.join(" "), bi.join(","),
                name(&SUB_SKINNING, u(&g, sm, "Skinning")), se.bool_uniforms, name(&MESH_TYPE, mflags & 3), name(&PRIM_MODE, se.primitive_mode)
            );
        }
    }
    Ok(o)
}

/// H3DAnimationFlags (not [Flags]): 1 IsLooping, 2 IsConstant, anything else the number
fn aflags(v: u32) -> String {
    match v { 1 => "IsLooping".into(), 2 => "IsConstant".into(), v => v.to_string() }
}

/// the skeletal clip names, in file order
pub fn clip_names(data: &[u8]) -> R<Vec<String>> {
    let (g, root) = super::open(data)?;
    Ok(items(&g, root, "SkeletalAnimations").into_iter().map(|a| s(&g, a, "_Name")).collect())
}

/// `BchBuild clips FILE`
pub fn clips(data: &[u8]) -> R<String> {
    let (g, root) = super::open(data)?;
    let mut o = String::new();
    for a in items(&g, root, "SkeletalAnimations") {
        let els = g.get(a, "Elements").id().map(|l| g.list_ids(l)).unwrap_or_default();
        let first: Vec<String> = els.iter().take(6).map(|&e| format!("{}:{}", s(&g, e, "_Name"), name(&PRIM_TYPE, u(&g, e, "PrimitiveType")))).collect();
        let _ = writeln!(
            o,
            "{} frames {} loop {} els {} [{}]",
            s(&g, a, "_Name"), net_f32(g.get(a, "FramesCount").f32()), aflags(u(&g, a, "AnimationFlags")), els.len(), first.join(",")
        );
    }
    Ok(o)
}

/// `BchBuild clipdump FILE [CLIP]`: every clip's header line; with CLIP, that clip's elements and curves
pub fn clipdump(data: &[u8], clip: Option<&str>) -> R<String> {
    let (g, root) = super::open(data)?;
    let mut o = String::new();
    for a in items(&g, root, "SkeletalAnimations") {
        let an = s(&g, a, "_Name");
        if clip.is_some_and(|c| c != an) {
            continue;
        }
        let els = g.get(a, "Elements").id().map(|l| g.list_ids(l)).unwrap_or_default();
        let _ = writeln!(
            o,
            "{an} frames {} flags {} els {} curves {}",
            net_f32(g.get(a, "FramesCount").f32()), aflags(u(&g, a, "AnimationFlags")), els.len(), u(&g, a, "CurvesCount")
        );
        if clip.is_none() {
            continue;
        }
        for e in els {
            let tt = u(&g, e, "TargetType");
            let pt = u(&g, e, "PrimitiveType");
            let _ = write!(o, "  {} {}={tt} {}={pt}", s(&g, e, "_Name"), name(&TARGET_TYPE, tt), name(&PRIM_TYPE, pt));
            if let Some(c) = g.get(e, "_Content").id()
                && g.cls(c) == Some(super::schema::Cls::AnimTransform) {
                    let Ext::Groups(gs) = g.ext(c) else { return Err("transform without groups".into()) };
                    for (n, &k) in ["sx", "sy", "sz", "rx", "ry", "rz", "tx", "ty", "tz"].iter().zip(gs.iter()) {
                        let Ext::Kfg(kf) = g.ext(k) else { continue };
                        if kf.is_empty() {
                            continue;
                        }
                        let _ = write!(
                            o,
                            " {n}:{}/{}/{}/{}-{}/{}{}[{}]#{}",
                            kf.len(), name(&INTERP, u(&g, k, "InterpolationType")), name(&QUANT, u(&g, k, "Quantization")),
                            net_f32(g.get(k, "StartFrame").f32()), net_f32(g.get(k, "EndFrame").f32()),
                            name(&LOOP, u(&g, k, "PreRepeat")), name(&LOOP, u(&g, k, "PostRepeat")), net_f3(kf[0].value), u(&g, k, "CurveIndex")
                        );
                    }
                }
            o.push('\n');
        }
    }
    Ok(o)
}

#[cfg(test)]
mod tests {
    /// .NET float text recorded by `BchBuild nettest3` (skipped when the file is missing)
    #[test]
    fn float_text_matches_dotnet() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../build/rp/h3d/nettest3.txt");
        let Ok(text) = std::fs::read_to_string(&p) else { return };
        let mut bad = vec![];
        let mut n = 0;
        for line in text.lines() {
            let c: Vec<&str> = line.split('\t').collect();
            if c[0] == "v3" || c[0] == "v4" {
                continue;
            }
            let x = f32::from_bits(u32::from_str_radix(c[0], 16).unwrap());
            n += 1;
            if super::net_f32(x) != c[1] || super::net_f3(x) != c[2] {
                bad.push(format!("{} {} {} | {} {}", c[0], c[1], c[2], super::net_f32(x), super::net_f3(x)));
            }
        }
        assert!(bad.is_empty(), "{} of {n} differ:\n{}", bad.len(), bad[..bad.len().min(20)].join("\n"));
    }
}
