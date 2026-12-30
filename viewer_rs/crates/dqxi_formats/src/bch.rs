//! NW4C BCH models: port of `BchParser` in `tools/model_tool.py` (mesh decode from the PICA command
//! stream, embedded textures, SPICA material/skin maps, face baking, blend state, dedupe).
//!
//! Float work follows the Python/numpy evaluation order exactly so the exports match byte for byte:
//! numpy matmul / norm / dot are fused multiply-add chains (OpenBLAS), `x ** y` is the C runtime `pow`,
//! the face composite is float32 like the numpy arrays.

use crate::paths::Shown;
use crate::pica_tex::{decode_tiled, tiled_size, Fmt};
use serde_json::Value;
use std::collections::HashMap;
use std::hint::black_box;

pub type V2 = [f64; 2];
pub type V3 = [f64; 3];

/// An RGBA8 image (rows top to bottom).
#[derive(Clone)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FragLight {
    pub amb: V3,
    pub dif: V3,
    pub kind: i64,
    pub vec: Vec<f64>,
    pub s0: f64,
}

#[derive(Clone)]
pub struct Mesh {
    pub name: String,
    pub positions: Vec<V3>,
    pub normals: Vec<V3>,
    pub uvs: Vec<V2>,
    pub uvs1: Vec<V2>,
    pub uvs2: Vec<V2>,
    pub colors: Vec<[f64; 4]>,
    pub bone_indices: Vec<i64>,
    pub indices: Vec<u32>,
    pub material_name: String,
    pub texture_name: String,
    pub blend: String,
    pub alpha_cutoff: f64,
    pub corner_uvs: Option<Vec<Option<V2>>>,
    pub mask_texture: String,
    pub mask_channel: String,
    pub mask_uvs: Vec<V2>,
    pub mask_wrap: (String, String),
    pub vertex_alpha: Vec<f64>,
    pub vertex_rgb: Vec<V3>,
    pub color_scale: f64,
    pub frag_light: Option<FragLight>,
    pub tev: Vec<String>,
    pub tev_rgb: Vec<V3>,
    pub outline: f64,
    pub outline_pass: f64,
    pub outline_rgb: V3,
    pub wrap: (String, String),
    pub hidden: bool,
    pub priority: i64,
    pub node_name: String,
    pub vbo_abs: u64,
    pub ibo_abs: u64,
    pub stride: u64,
    pub vertex_count: u64,
    pub index_size: u64,
    /// the draw's vertex record layout (PICA semantic name, format, elements, scale, byte offset)
    pub layout: Vec<LayoutAttr>,
    /// added to every stored position (vertex shader uniform 6): parts with short coordinates are stored around their centre
    pub position_offset: V3,
    /// per-vertex bone matrix bone placement applied (12 floats, row vectors); None when not placed
    pub placement: Option<Vec<Vec<f64>>>,
}

/// One attribute of a draw's vertex record (model_tool `MeshGeometry.layout`).
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutAttr {
    pub name: u64,
    pub format: u64,
    pub elements: u64,
    pub scale: f64,
    pub offset: u64,
}

impl Mesh {
    fn new(name: String) -> Mesh {
        Mesh {
            name,
            positions: vec![],
            normals: vec![],
            uvs: vec![],
            uvs1: vec![],
            uvs2: vec![],
            colors: vec![],
            bone_indices: vec![],
            indices: vec![],
            material_name: "default_mat".into(),
            texture_name: String::new(),
            blend: "opaque".into(),
            alpha_cutoff: 0.0,
            corner_uvs: None,
            mask_texture: String::new(),
            mask_channel: String::new(),
            mask_uvs: vec![],
            mask_wrap: ("repeat".into(), "repeat".into()),
            vertex_alpha: vec![],
            vertex_rgb: vec![],
            color_scale: 1.0,
            frag_light: None,
            tev: vec![],
            tev_rgb: vec![],
            outline: 0.0,
            outline_pass: 0.0,
            outline_rgb: [0.2, 0.2, 0.2],
            wrap: ("repeat".into(), "repeat".into()),
            hidden: false,
            priority: 0,
            node_name: String::new(),
            vbo_abs: 0,
            stride: 0,
            vertex_count: 0,
            index_size: 2,
            layout: vec![],
            position_offset: [0.0; 3],
            placement: None,
            ibo_abs: 0,
        }
    }
    fn has_corner_uvs(&self) -> bool {
        self.corner_uvs.as_ref().is_some_and(|c| !c.is_empty())
    }
}

pub struct Model {
    pub name: String,
    pub meshes: Vec<Mesh>,
    pub textures: Vec<(String, Image)>,
}

/// The SPICA manifests (`game_assets/models/material_map.json.gz`, `skin_map.json.gz`).
#[derive(Default)]
pub struct Maps {
    pub material: serde_json::Map<String, Value>,
    pub skin: serde_json::Map<String, Value>,
}

impl Maps {
    pub fn load(models_dir: &std::path::Path) -> Result<Maps, String> {
        Self::load_parts(models_dir, true)
    }

    /// `material` false leaves the material map empty: geometry edits only need the skin map (bone placement).
    pub fn load_parts(models_dir: &std::path::Path, material: bool) -> Result<Maps, String> {
        fn one(p: &std::path::Path) -> Result<serde_json::Map<String, Value>, String> {
            use std::io::Read;
            if !p.is_file() {
                return Ok(Default::default());
            }
            let f = std::fs::File::open(p).map_err(|e| e.to_string())?;
            // inflate first: serde_json on a byte slice is several times faster than on a reader
            let mut raw = Vec::new();
            flate2::read::GzDecoder::new(std::io::BufReader::new(f)).read_to_end(&mut raw).map_err(|e| format!("{}: {e}", p.shown()))?;
            match serde_json::from_slice(&raw).map_err(|e| format!("{}: {e}", p.shown()))? {
                Value::Object(m) => Ok(m),
                _ => Ok(Default::default()),
            }
        }
        let (material, skin) = rayon::join(
            || if material { one(&models_dir.join("material_map.json.gz")) } else { Ok(Default::default()) },
            || one(&models_dir.join("skin_map.json.gz")),
        );
        Ok(Maps { material: material?, skin: skin? })
    }
}

// ------------------------------------------------------------------ python helpers

fn pmin(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}
fn pmax(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}
fn clamp01(x: f64) -> f64 {
    pmin(pmax(x, 0.0), 1.0)
}
/// Python `x ** y` for floats: the C runtime `pow` (black_box keeps LLVM from turning it into x*x / sqrt).
pub fn py_pow(x: f64, y: f64) -> f64 {
    if y == 0.0 || x == 1.0 {
        return 1.0;
    }
    let odd = y.fract() == 0.0 && (y / 2.0).fract() != 0.0;
    if x < 0.0 {
        let r = black_box(-x).powf(black_box(y));
        return if odd { -r } else { r };
    }
    black_box(x).powf(black_box(y))
}
fn fma(a: f64, b: f64, c: f64) -> f64 {
    a.mul_add(b, c)
}
/// numpy `a @ b` / `np.linalg.norm` for 3-vectors (OpenBLAS ddot: fused chain).
fn dot3(a: V3, b: V3) -> f64 {
    fma(a[2], b[2], fma(a[1], b[1], a[0] * b[0]))
}
/// numpy float `np.mod(x, b)`.
fn np_mod(x: f64, b: f64) -> f64 {
    let mut m = x % b;
    if m != 0.0 {
        if (b < 0.0) != (m < 0.0) {
            m += b;
        }
    } else {
        m = 0.0f64.copysign(b);
    }
    m
}
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}
fn s<'a>(e: &'a Value, k: &str) -> &'a str {
    e.get(k).and_then(Value::as_str).unwrap_or("")
}
fn arr<'a>(e: &'a Value, k: &str) -> &'a [Value] {
    match e.get(k) {
        Some(Value::Array(a)) => a,
        _ => &[],
    }
}
fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}
fn strs(v: &[Value]) -> Vec<String> {
    v.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()
}
fn unpack_err(size: usize, off: usize, len: usize) -> String {
    format!("unpack_from requires a buffer of at least {} bytes for unpacking {size} bytes at offset {off} (actual buffer size is {len})", off + size)
}
fn u32s(buf: &[u8], off: usize, count: usize) -> Result<Vec<u32>, String> {
    let size = count * 4;
    if off.checked_add(size).is_none_or(|e| e > buf.len()) {
        return Err(unpack_err(size, off, buf.len()));
    }
    Ok((0..count).map(|i| u32::from_le_bytes(buf[off + i * 4..off + i * 4 + 4].try_into().unwrap())).collect())
}
fn u32at(buf: &[u8], off: usize) -> Result<u32, String> {
    Ok(u32s(buf, off, 1)?[0])
}
fn u16at(buf: &[u8], off: usize) -> Result<u16, String> {
    if off + 2 > buf.len() {
        return Err(unpack_err(2, off, buf.len()));
    }
    Ok(u16::from_le_bytes([buf[off], buf[off + 1]]))
}
fn ascii_replace(b: &[u8]) -> String {
    b.iter().map(|&c| if c < 0x80 { c as char } else { '\u{FFFD}' }).collect()
}
fn last_digit(src: &str) -> Result<usize, String> {
    src.chars().last().and_then(|c| c.to_digit(10)).map(|d| d as usize).ok_or_else(|| {
        format!("invalid literal for int() with base 10: '{}'", src.chars().last().map(String::from).unwrap_or_default())
    })
}
const IDX_ERR: &str = "list index out of range";

// ------------------------------------------------------------------ material-map rules

pub fn unit_wrap(entry: &Value, unit: usize) -> (String, String) {
    let wrap = arr(entry, "wrap");
    let name = |w: &Value| match w.as_str().unwrap_or("") {
        "Mirror" => "mirror",
        "ClampToEdge" | "ClampToBorder" => "clamp",
        _ => "repeat",
    };
    match wrap.get(unit).and_then(Value::as_array) {
        Some(w) if w.len() == 2 => (name(&w[0]).into(), name(&w[1]).into()),
        _ => ("repeat".into(), "repeat".into()),
    }
}

pub fn pick_diffuse(tex0: &str, tex1: &str) -> String {
    if tex0.is_empty() {
        return tex1.to_string();
    }
    let low = tex0.to_lowercase();
    if (low.contains("cubemap") || low.starts_with("ya_") || low.contains("env")) && !tex1.is_empty() {
        return tex1.to_string();
    }
    tex0.to_string()
}

fn tev_args(op: &str) -> usize {
    match op {
        "Replace" => 1,
        "Interpolate" | "MultAdd" | "AddMult" => 3,
        _ => 2,
    }
}

/// `str.partition("(")` then `rest.rstrip(")").split(",")`.
fn split_stage(stage: &str) -> (&str, Vec<&str>) {
    let (op, rest) = match stage.find('(') {
        Some(i) => (&stage[..i], &stage[i + 1..]),
        None => (stage, ""),
    };
    (op, rest.trim_end_matches(')').split(',').collect())
}

fn tev_inputs(stages: &[String]) -> Vec<(String, String)> {
    let mut parsed: Vec<Vec<(String, String)>> = Vec::new();
    for stage in stages.iter().take(2) {
        let (op, args) = split_stage(stage);
        let args: Vec<(String, String)> = args
            .iter()
            .map(|a| {
                let mut p = a.split(':');
                (p.next().unwrap_or("").to_string(), p.next().unwrap_or("").to_string())
            })
            .collect();
        parsed.push(args.into_iter().take(tev_args(op)).collect());
    }
    if parsed.len() == 2 && !parsed[1].iter().any(|(src, _)| src == "Previous") {
        parsed.remove(0);
    }
    parsed.into_iter().flatten().collect()
}

fn has_input(stages: &[String], src: &str, operand: &str) -> bool {
    tev_inputs(stages).iter().any(|(s, o)| s == src && o == operand)
}

fn frag_light(entry: &Value, scales: &[f64]) -> Option<FragLight> {
    let ops = strs(arr(entry, "tev_color_ops"));
    if !truthy(entry.get("frag_light")) || !has_input(&ops, "FragmentPrimaryColor", "Color") {
        return None;
    }
    let lights = arr(entry, "lights");
    if lights.is_empty() {
        return None;
    }
    let sum = |key: &str, k: usize| lights.iter().fold(0.0, |acc, l| acc + l.get(key).and_then(|v| v.get(k)).map(f).unwrap_or(0.0));
    let amb = [0, 1, 2].map(|k| pmin(sum("ambient", k) / 255.0, 1.0));
    let dif = [0, 1, 2].map(|k| pmin(sum("diffuse", k) / 255.0, 1.0));
    let first = &lights[0];
    let point = first.get("type").and_then(Value::as_str) == Some("FragmentPoint");
    let vec = first.get(if point { "position" } else { "direction" });
    let vec: Vec<f64> = if truthy(vec) { vec.unwrap().as_array().map(|a| a.iter().map(f).collect()).unwrap_or_default() } else { vec![0.0, -1.0, 0.0] };
    let s0_reads = !ops.is_empty() && has_input(&ops[..1], "FragmentPrimaryColor", "Color");
    let s0 = if s0_reads { scales[0] } else { 1.0 };
    Some(FragLight { amb, dif, kind: if point { 1 } else { 0 }, vec, s0 })
}

fn const_tint(entry: &Value) -> Option<V3> {
    let consts = arr(entry, "tev_const");
    let stages: Vec<String> = strs(arr(entry, "tev_color_ops")).into_iter().take(2).collect();
    if consts.is_empty() || stages.is_empty() {
        return None;
    }
    let mut used: Vec<usize> = (0..stages.len()).collect();
    if stages.len() == 2 {
        let rest = stages[1].find('(').map(|i| &stages[1][i + 1..]).unwrap_or("");
        if !rest.contains("Previous") {
            used = vec![1];
        }
    }
    let mut tint = [1.0f64; 3];
    for i in used {
        let (op, args) = split_stage(&stages[i]);
        if op != "Modulate" || i >= consts.len() {
            continue;
        }
        let reads = args.iter().take(2).any(|a| {
            let mut p = a.split(':');
            p.next() == Some("Constant") && p.next().unwrap_or("") == "Color"
        });
        if reads {
            let c = consts[i].as_array().map(|a| a.as_slice()).unwrap_or(&[]);
            for k in 0..3.min(c.len()) {
                tint[k] = tint[k] * f(&c[k]) / 255.0;
            }
        }
    }
    if tint.iter().all(|&t| t >= 0.999) { None } else { Some(tint) }
}

/// The UV set of each texture unit as the material names it, when that is usable: two or more units with UVs, each
/// reading another set. Shaders that ignore the setting leave it at 0, 0, 0. Only trusted on `/3d/model/` files.
pub(crate) fn uv_sources(key: &str, entry: &Value) -> Option<Vec<usize>> {
    if !key.contains("/3d/model/") {
        return None;
    }
    let sources: Vec<i64> = arr(entry, "tex_sources").iter().filter_map(Value::as_i64).collect();
    let coords = arr(entry, "uv_coords");
    let mapped = (0..3).filter(|&u| !s(entry, &format!("tex{u}")).is_empty() && coords.get(u).is_none_or(|c| mapping(c) == "UvCoordinateMap"));
    let mut picked: Vec<i64> = mapped.map(|u| sources.get(u).copied().unwrap_or(-1)).collect();
    let n = picked.len();
    picked.sort_unstable();
    picked.dedup();
    (n >= 2 && picked.len() == n && picked.iter().all(|p| (0..=2).contains(p))).then(|| sources.iter().map(|&x| x as usize).collect())
}

fn unit_uv_set(entry: &Value, unit: usize) -> usize {
    let cfg = entry.get("texcoord_config").and_then(Value::as_str).unwrap_or("Config0120");
    let digits: Vec<char> = cfg.chars().skip(6).collect();
    match digits.get(unit) {
        Some(c) if c.is_ascii_digit() => c.to_digit(10).unwrap() as usize,
        _ => unit,
    }
}

fn mapping(coord: &Value) -> &str {
    coord.get("mapping").and_then(Value::as_str).unwrap_or("UvCoordinateMap")
}

/// (colour unit, (mask unit, channel)) from the material's combiners (`_draw_layers`).
pub fn draw_layers(entry: &Value) -> Result<(Option<usize>, Option<(usize, &'static str)>), String> {
    let coords = arr(entry, "uv_coords");
    let tex = |u: usize| s(entry, &format!("tex{u}"));
    let uv_mapped = |u: usize| !tex(u).is_empty() && (u >= coords.len() || mapping(&coords[u]) == "UvCoordinateMap");
    let ops = if truthy(entry.get("tev_color_ops")) { strs(arr(entry, "tev_color_ops")) } else { strs(arr(entry, "tev")) };
    let mut sampled = Vec::new();
    for (src, _) in tev_inputs(&ops) {
        if src.starts_with("Texture") {
            let u = last_digit(&src)?;
            if uv_mapped(u) {
                sampled.push(u);
            }
        }
    }
    let plain: Vec<usize> = sampled
        .iter()
        .copied()
        .filter(|&u| {
            let l = tex(u).to_lowercase();
            !(l.contains("env") || l.contains("cubemap"))
        })
        .collect();
    let colour = if !plain.is_empty() { Some(plain[0]) } else { sampled.first().copied() };
    let mut mask = None;
    for (src, operand) in tev_inputs(&strs(arr(entry, "tev_alpha_ops"))) {
        if !src.starts_with("Texture") {
            continue;
        }
        let unit = last_digit(&src)?;
        if !uv_mapped(unit) {
            continue;
        }
        if Some(unit) == colour && operand == "Alpha" {
            continue;
        }
        let channel = match operand.as_str() {
            "Alpha" => "alpha",
            "OneMinusAlpha" => "one_minus_alpha",
            "Red" => "red",
            "OneMinusRed" => "one_minus_red",
            "Green" => "green",
            "OneMinusGreen" => "one_minus_green",
            "Blue" => "blue",
            "OneMinusBlue" => "one_minus_blue",
            _ => continue,
        };
        mask = Some((unit, channel));
        break;
    }
    Ok((colour, mask))
}

/// (m11, m12, m21, m22, m41, m42) of a texture transform; None for identity / non-UV mappings.
/// `translation` replaces the material's own (a face pose).
fn uv_matrix(coord: Option<&Value>, translation: Option<[f64; 2]>) -> Option<[f64; 6]> {
    let coord = coord?;
    if !truthy(Some(coord)) || mapping(coord) != "UvCoordinateMap" {
        return None;
    }
    let pair = |k: &str, d: [f64; 2]| -> [f64; 2] {
        match coord.get(k).and_then(Value::as_array) {
            Some(a) if a.len() >= 2 => [f(&a[0]), f(&a[1])],
            _ => d,
        }
    };
    let [sx, sy] = pair("scale", [1.0, 1.0]);
    let r = coord.get("rotation").map(f).unwrap_or(0.0);
    let [tx, ty] = translation.unwrap_or_else(|| pair("translation", [0.0, 0.0]));
    if (sx, sy, r, tx, ty) == (1.0, 1.0, 0.0, 0.0, 0.0) {
        return None;
    }
    let (ca, sa) = (r.cos(), r.sin());
    let (m41, m42) = match coord.get("type").and_then(Value::as_str).unwrap_or("DccMaya") {
        "DccSoftImage" => (sx * (-ca * tx - sa * ty), sy * (sa * tx - ca * ty)),
        "Dcc3dsMax" => (
            sx * ca * (-tx - 0.5) - sx * sa * (ty - 0.5) + 0.5,
            sy * sa * (-tx - 0.5) + sy * ca * (ty - 0.5) + 0.5,
        ),
        _ => (sx * ((0.5 * sa - 0.5 * ca) + 0.5 - tx), sy * ((0.5 * -sa - 0.5 * ca) + 0.5 - ty)),
    };
    Some([sx * ca, sy * sa, sx * -sa, sy * ca, m41, m42])
}

fn transform_uv(m: &[f64; 6], u: f64, v: f64) -> V2 {
    [u * m[0] + v * m[2] + m[4], u * m[1] + v * m[3] + m[5]]
}

/// Mordegon (cha01509a) calls his eyes + mouth + skin material "Head_high_MT".
fn is_face(entry: &Value) -> bool {
    let name = s(entry, "material_name").to_lowercase();
    (name.contains("face") || name.contains("head")) && !is_gold(entry)
}

fn face_base_unit(entry: &Value) -> Option<usize> {
    for unit in [2usize, 1, 0] {
        let name = s(entry, &format!("tex{unit}")).to_lowercase();
        if name.ends_with("face") && !name.contains("env") {
            return Some(unit);
        }
    }
    let tev = strs(arr(entry, "tev"));
    if tev.len() >= 2 {
        let (op, srcs) = split_stage(&tev[1]);
        let first2: Vec<&str> = srcs.iter().take(2).copied().collect();
        if matches!(op, "AddMult" | "Add" | "MultAdd" | "Modulate") && first2.contains(&"Previous") {
            for src in first2 {
                if src.starts_with("Texture") {
                    let d = src.chars().last().and_then(|c| c.to_digit(10))? as usize;
                    let name = s(entry, &format!("tex{d}")).to_lowercase();
                    if !name.is_empty() && !name.contains("env") {
                        return Some(d);
                    }
                }
            }
        }
    }
    None
}

/// `hand_?[lr]?_?(\d{2})` (case-insensitive) found with a number above 1.
fn is_alternate_variant(node: &str) -> bool {
    let b = node.to_ascii_lowercase().into_bytes();
    for i in 0..b.len() {
        if !b[i..].starts_with(b"hand") {
            continue;
        }
        let p = i + 4;
        // the regex's greedy choices in backtracking order
        for (u1, lr, u2) in [(1, 1, 1), (1, 1, 0), (1, 0, 1), (1, 0, 0), (0, 1, 1), (0, 1, 0), (0, 0, 1), (0, 0, 0)] {
            let mut q = p;
            if u1 == 1 {
                if b.get(q) != Some(&b'_') {
                    continue;
                }
                q += 1;
            }
            if lr == 1 {
                if !matches!(b.get(q), Some(b'l') | Some(b'r')) {
                    continue;
                }
                q += 1;
            }
            if u2 == 1 {
                if b.get(q) != Some(&b'_') {
                    continue;
                }
                q += 1;
            }
            if q + 2 <= b.len() && b[q].is_ascii_digit() && b[q + 1].is_ascii_digit() {
                return ((b[q] - b'0') as u32 * 10 + (b[q + 1] - b'0') as u32) > 1;
            }
        }
    }
    false
}

fn tev_source(src: &str) -> Option<&'static str> {
    Some(match src {
        "Previous" => "prev",
        "Texture0" => "t0",
        "Texture1" => "t1",
        "Texture2" => "t2",
        "FragmentPrimaryColor" => "frag",
        "PrimaryColor" => "vtx",
        "Constant" => "const",
        _ => return None,
    })
}
fn tev_operand(arg: &str) -> Option<&'static str> {
    Some(match arg {
        "Color" => "",
        "Alpha" => ".a",
        "OneMinusAlpha" => ".ia",
        _ => return None,
    })
}
const CHARA_LIGHT: ([f64; 3], [f64; 3], [f64; 3]) = ([101.0, 126.0, 152.0], [88.0, 101.0, 140.0], [0.21, -0.87, -0.44]);

fn blend_mode(b: &str) -> &'static str {
    match b {
        "SourceAlpha,OneMinusSourceAlpha" => "alpha",
        "SourceAlpha,One" | "One,One" | "DestinationColor,One" => "additive",
        "DestinationColor,Zero" => "multiply",
        _ => "opaque",
    }
}

fn is_monster_key(key: &str) -> bool {
    key.match_indices("/3d/model/m").any(|(i, m)| {
        let rest = key[i + m.len()..].as_bytes();
        rest.len() >= 3 && rest[..3].iter().all(u8::is_ascii_digit)
    })
}

/// Animals whose colour is two textures added up, each with its own UVs: one texture alone is black in places.
fn adds_textures(key: &str, entry: &Value) -> bool {
    key.contains("/3d/model/ani")
        && arr(entry, "tev").first().and_then(Value::as_str).is_some_and(|t| t.starts_with("Add(Texture0,Texture1,"))
        && s(entry, "texcoord_config") == "Config0120"
}

/// People turned to gold (cha05513b, cha01521b): a gold reflection over their normal textures.
fn is_gold(entry: &Value) -> bool {
    s(entry, "material_name").starts_with("G_") && arr(entry, "uv_coords").iter().any(|c| mapping(c) == "CameraSphereEnvMap")
}

/// Red-hot items on the forge (g3900a - g3930a).
fn is_red_hot(key: &str) -> bool {
    key.contains("/3d/model/g39")
}

/// Draws that versions before 0.2.5 exported differently: their own UV sets, constant UVs, mask wrapping, added
/// textures, gold people, red-hot items and Mordegon's head.
pub(crate) fn changed_in_rev_2(key: &str, entry: &Value) -> bool {
    uv_sources(key, entry).is_some_and(|s| (0..3).any(|u| s.get(u).is_some_and(|&x| x != unit_uv_set(entry, u))))
        || (key.contains("/3d/model/") && truthy(entry.get("fixed_uv")))
        || matches!(draw_layers(entry), Ok((_, Some(_))))
        || adds_textures(key, entry)
        || is_gold(entry)
        || is_red_hot(key)
        || (key.contains("/3d/model/") && s(entry, "material_name").to_lowercase().contains("head"))
}

/// The game lays the molten metal over red-hot items from the camera, about one picture per item.
fn red_hot_uvs(mesh: &Mesh, turned: bool) -> Vec<V2> {
    const SIZE: f64 = 1.8;
    let k = if turned { -1.0 } else { 1.0 };
    mesh.positions.iter().map(|p| [k * p[0] / SIZE, k * p[1] / SIZE]).collect()
}

// ------------------------------------------------------------------ parser

struct Vbo {
    fmt_low: Option<u32>,
    fmt_high: Option<u32>,
    offset: Option<u32>,
    cfg1: Option<u32>,
    cfg2: Option<u32>,
    stride: Option<u32>,
    attr_cnt: Option<u32>,
    perm_low: Option<u32>,
    perm_high: Option<u32>,
    num_attr: Option<u32>,
    uniforms: Option<Vec<[f64; 4]>>,
}

impl Vbo {
    fn empty() -> Vbo {
        Vbo { fmt_low: None, fmt_high: None, offset: None, cfg1: None, cfg2: None, stride: None, attr_cnt: None, perm_low: None, perm_high: None, num_attr: None, uniforms: None }
    }
    fn snapshot(&self) -> Vbo {
        Vbo { uniforms: self.uniforms.clone(), ..*self }
    }
}

fn key_err(k: &str) -> String {
    format!("'{k}'")
}
fn need(v: Option<u32>, k: &str) -> Result<u64, String> {
    v.map(|x| x as u64).ok_or_else(|| key_err(k))
}

/// Vertex shader uniform that holds the position offset of a mesh.
const POSITION_OFFSET: usize = 6;

struct Attr {
    name: u64,
    format: u64,
    elements: u64,
    scale: f64,
}

fn vertex_attributes(vbo: &Vbo) -> Result<Vec<Attr>, String> {
    let formats = need(vbo.fmt_low, "fmt_low")? | (need(vbo.fmt_high, "fmt_high")? << 32);
    let attrs = need(vbo.cfg1, "cfg1")? | ((need(vbo.cfg2, "cfg2")? & 0xFFFF) << 32);
    let perm = need(vbo.perm_low, "perm_low")? | (need(vbo.perm_high, "perm_high")? << 32);
    let count = match (vbo.attr_cnt, vbo.num_attr) {
        (Some(c), _) if c != 0 => c,
        (_, Some(c)) if c != 0 => c,
        _ => 4,
    }
    .clamp(1, 16) as u64;
    let uni = |reg: usize, k: usize| vbo.uniforms.as_ref().map(|u| u[reg][k]).unwrap_or(1.0);
    let mut out = Vec::new();
    for slot in 0..count {
        let pidx = (attrs >> (slot * 4)) & 0xF;
        let name = (perm >> (pidx * 4)) & 0xF;
        let fmt = (formats >> (pidx * 4)) & 0xF;
        let mut scale = match name {
            0 => uni(7, 0),
            1 | 2 => uni(7, name as usize - 1),
            3 => uni(7, 3),
            4..=6 => uni(8, name as usize - 4),
            8 => uni(8, 3),
            _ => 1.0,
        };
        if scale == 0.0 || !(scale.abs() > 1e-30) {
            scale = 1.0;
        }
        out.push(Attr { name, format: fmt & 3, elements: (fmt >> 2) + 1, scale });
    }
    Ok(out)
}

struct Draw {
    vbo: Vbo,
    ibo_offset: u64,
    ibo_u16: bool,
    num_indices: u64,
}

pub struct BchParser<'a> {
    data: &'a [u8],
    rel: Vec<u8>,
    bcomp: u8,
    hdr_off: usize,
    str_off: usize,
    cmd_off: usize,
    data_off: usize,
    data_ext_off: usize,
    str_len: usize,
    cmd_len: usize,
    /// `game_data/...` path with forward slashes (the manifests' key)
    key: Option<String>,
    /// eye (unit 0) and mouth (unit 1) atlas translations for the baked face (`face_pose`); None = the material's
    pub face_pose: Option<[[f64; 2]; 2]>,
}

impl<'a> BchParser<'a> {
    pub fn new(data: &'a [u8], key: Option<String>) -> Result<BchParser<'a>, String> {
        if data.len() < 0x44 || &data[..4] != b"BCH\0" {
            return Err("Invalid BCH binary model header".into());
        }
        let w = u32s(data, 8, 12)?;
        let mut p = BchParser {
            data,
            rel: Vec::new(),
            bcomp: data[4],
            hdr_off: w[0] as usize,
            str_off: w[1] as usize,
            cmd_off: w[2] as usize,
            data_off: w[3] as usize,
            data_ext_off: w[4] as usize,
            str_len: w[7] as usize,
            cmd_len: w[8] as usize,
            key,
            face_pose: None,
        };
        p.rel = p.relocated(w[5] as usize, w[11] as usize);
        Ok(p)
    }

    /// The file with every pointer relocated (`BchParser._relocated()`).
    pub fn relocated_bytes(&self) -> &[u8] {
        &self.rel
    }

    /// Offset of the H3D content header (`BchParser.hdr_off`).
    pub fn header_offset(&self) -> usize {
        self.hdr_off
    }

    /// Names of the skeletal animations (content table entry 8; each H3DAnimation starts with its name pointer),
    /// what `BchBuild clipdump` lists.
    pub fn skeletal_animation_names(&self) -> Result<Vec<String>, String> {
        let h = u32s(self.data, self.hdr_off + 8 * 12, 3)?;
        let (table, count) = (h[0] as usize, h[1] as usize);
        if count == 0 {
            return Ok(vec![]);
        }
        if count > 65536 || self.hdr_off + table + count * 4 > self.rel.len() {
            return Err("skeletal animation table out of range".into());
        }
        let ptrs = u32s(&self.rel, self.hdr_off + table, count)?;
        ptrs.iter().map(|&p| Ok(self.abs_string(u32at(&self.rel, p as usize)?))).collect()
    }

    fn legacy_section(&self, section: u32) -> u32 {
        let bc = self.bcomp;
        if 7 < bc && bc < 0x21 && section >= 6 {
            section - 1
        } else if bc < 7 && section >= 3 {
            section + 1
        } else {
            section
        }
    }

    fn section_base(&self, section: u32) -> Option<u64> {
        Some(match section {
            0 => self.hdr_off as u64,
            1 => self.str_off as u64,
            2 | 3 => self.cmd_off as u64,
            4..=8 => self.data_off as u64 | if section == 7 { 1 << 31 } else { 0 },
            9..=13 => self.data_ext_off as u64 | if section == 12 { 1 << 31 } else { 0 },
            _ => return None,
        })
    }

    fn relocated(&self, reloc_off: usize, reloc_len: usize) -> Vec<u8> {
        let mut data = self.data.to_vec();
        let mut off = 0;
        while off < reloc_len {
            if reloc_off + off + 4 > self.data.len() {
                break;
            }
            let v = u32::from_le_bytes(self.data[reloc_off + off..reloc_off + off + 4].try_into().unwrap());
            off += 4;
            let mut ptr = (v & 0x1FFFFFF) as u64;
            let target = self.legacy_section((v >> 25) & 0xF);
            let source = v >> 29;
            if target != 1 {
                ptr <<= 2;
            }
            let (Some(src_base), Some(dst_base)) = (self.section_base(source), self.section_base(target)) else { continue };
            let addr = ((src_base & 0x7FFFFFFF) + ptr) as usize;
            if addr + 4 > data.len() {
                continue;
            }
            let value = u32::from_le_bytes(data[addr..addr + 4].try_into().unwrap()) as u64;
            data[addr..addr + 4].copy_from_slice(&(((value + dst_base) & 0xFFFFFFFF) as u32).to_le_bytes());
        }
        data
    }

    fn abs_string(&self, offset: u32) -> String {
        let o = offset as usize;
        if o == 0 || o >= self.data.len() {
            return String::new();
        }
        let end = self.data[o..].iter().position(|&b| b == 0).map(|p| o + p).unwrap_or(self.data.len());
        ascii_replace(&self.data[o..end])
    }

    fn get_string(&self, offset: u32) -> String {
        let offset = offset as usize;
        if offset >= self.str_len {
            return String::new();
        }
        let a = self.str_off + offset;
        let end = if a < self.data.len() { self.data[a..].iter().position(|&b| b == 0).map(|p| a + p) } else { None };
        let end = end.unwrap_or(self.str_off + self.str_len);
        let (lo, hi) = (a.min(self.data.len()), end.min(self.data.len()));
        if lo >= hi { String::new() } else { ascii_replace(&self.data[lo..hi]) }
    }

    fn material_texture_names(&self, texture_names: &[String]) -> Result<Vec<String>, String> {
        let h = u32s(self.data, self.hdr_off + 12, 3)?;
        let (tree, count) = (h[0] as usize, h[1] as usize);
        if count == 0 || count > 4096 || self.hdr_off + tree + count * 4 > self.rel.len() {
            return Ok(vec![]);
        }
        let ptrs = u32s(&self.rel, self.hdr_off + tree, count)?;
        let mut names: Vec<String> = texture_names.to_vec();
        names.sort();
        names.dedup();
        let mut out = Vec::new();
        for ptr in ptrs {
            let ptr = ptr as usize;
            let mut mat_name = String::new();
            if ptr != 0 && ptr + 0x10C <= self.rel.len() {
                let r = self.abs_string(u32at(&self.rel, ptr + 0x108)?);
                mat_name = r.split('@').next().unwrap_or("").to_string();
            }
            out.push(match_material_texture(&mat_name, &names));
        }
        Ok(out)
    }

    pub fn mesh_material_indices(&self) -> Result<Vec<i64>, String> {
        let h = u32s(self.data, self.hdr_off, 3)?;
        let (tree, count) = (h[0] as usize, h[1] as usize);
        let rel = &self.rel;
        if count == 0 || count > 4096 || self.hdr_off + tree + count * 4 > rel.len() {
            return Ok(vec![]);
        }
        let model_ptrs = u32s(rel, self.hdr_off + tree, count)?;
        let mut indices = Vec::new();
        let mut global_mat: i64 = 0;
        for mp in model_ptrs {
            let mp = mp as usize;
            if mp == 0 || mp + 0x48 > rel.len() {
                continue;
            }
            let mat_count = u16at(rel, mp + 0x38)? as i64;
            let mesh_ptr = u32at(rel, mp + 0x40)? as usize;
            let mesh_count = u32at(rel, mp + 0x44)? as usize;
            if mesh_count > 10000 || mesh_ptr + mesh_count * 0x38 > rel.len() {
                global_mat += mat_count;
                continue;
            }
            for i in 0..mesh_count {
                let base = mesh_ptr + i * 0x38;
                let local = u16at(rel, base)? as i64;
                let mut subs = u16at(rel, base + 0x14)? as usize;
                if !(1..=64).contains(&subs) {
                    subs = 1;
                }
                indices.extend(std::iter::repeat_n(global_mat + local, subs));
            }
            global_mat += mat_count;
        }
        Ok(indices)
    }

    pub fn extract_textures(&self) -> Result<Vec<(String, Image)>, String> {
        let h = u32s(self.data, self.hdr_off + 36, 3)?;
        let (tree, count) = (h[0] as usize, h[1] as usize);
        if count == 0 || tree == 0 || count > 100 {
            return Ok(vec![]);
        }
        let ptrs = u32s(self.data, self.hdr_off + tree, count)?;
        let mut textures: Vec<(String, Image)> = Vec::new();
        for ptr in ptrs {
            let base = self.hdr_off + ptr as usize;
            if base + 32 > self.data.len() {
                continue;
            }
            let t = u32s(self.data, base, 8)?;
            let mut name = self.get_string(t[7]);
            if name.is_empty() {
                name = format!("texture_{}", textures.len());
            }
            let cmd = self.cmd_off + t[0] as usize;
            if cmd + 32 > self.data.len() {
                continue;
            }
            let dim = u32at(self.data, cmd)?;
            let (width, height) = ((dim >> 16) as usize, (dim & 0xFFFF) as usize);
            if width == 0 || height == 0 || width > 2048 || height > 2048 {
                continue;
            }
            let blk = u32s(&self.rel, cmd, 8)?;
            let mut addr = 0u32;
            for i in 1..8 {
                if matches!(blk[i] & 0xFFFF, 0x0085 | 0x0095 | 0x009D) {
                    addr = blk[i - 1];
                }
            }
            let Some(fmt) = Fmt::from_pica(t[6] & 0xFF) else { continue };
            let start = (addr & 0x7FFFFFFF) as usize;
            let end = (start + tiled_size(width, height, fmt)).min(self.data.len());
            if start >= end {
                continue;
            }
            if let Ok(rgba) = decode_tiled(&self.data[start..end], width, height, fmt) {
                textures.push((name, Image { w: width, h: height, rgba }));
            }
        }
        Ok(textures)
    }

    fn pica_commands(words: &[u32]) -> Vec<(u32, Vec<u32>)> {
        let mut out = Vec::new();
        let n = words.len();
        let mut i = 0;
        while i + 1 < n {
            let mut parameter = words[i];
            let command = words[i + 1];
            i += 2;
            let reg = command & 0xFFFF;
            let extra = (command >> 20) & 0x7FF;
            if command >> 31 != 0 {
                for k in 0..=extra {
                    out.push((reg + k, vec![parameter]));
                    if k < extra && i < n {
                        parameter = words[i];
                        i += 1;
                    }
                }
            } else {
                let mut params = vec![parameter];
                for _ in 0..extra {
                    if i >= n {
                        break;
                    }
                    params.push(words[i]);
                    i += 1;
                }
                out.push((reg, params));
            }
            if i & 1 == 1 {
                i += 1;
            }
        }
        out
    }

    /// Some part is stored around its own centre (versions before 0.3.0 left all of them at the origin).
    pub(crate) fn has_position_offsets(&self) -> bool {
        let Ok(words) = u32s(&self.rel, self.cmd_off, self.cmd_len / 4) else { return false };
        let mut at = 0u32;
        for (reg, params) in Self::pica_commands(&words) {
            match reg {
                0x02C0 => at = (params[0] & 0xFF) << 2 | (params[0] >> 31 << 16),
                0x02C1..=0x02C8 => {
                    for v in &params {
                        // written w z y x, as 32-bit floats
                        if at >> 16 != 0 && (at & 0xFFFF) >> 2 == POSITION_OFFSET as u32 && at & 3 != 0 && f32::from_bits(*v) != 0.0 {
                            return true;
                        }
                        at += 1;
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn parse_meshes(&self, model_name: &str) -> Result<Vec<Mesh>, String> {
        if self.cmd_len == 0 {
            return Ok(vec![]);
        }
        let words = u32s(&self.rel, self.cmd_off, self.cmd_len / 4)?;
        let mut cur: Option<Vbo> = None;
        let mut draws: Vec<Draw> = Vec::new();
        let mut uniforms = vec![[1.0f64; 4]; 96];
        uniforms[POSITION_OFFSET] = [0.0; 4];
        let (mut uniform_index, mut uniform_32) = (0u32, false);
        let (mut perm_low, mut perm_high, mut num_attr) = (0u32, 0u32, 0u32);
        let (mut ibo_addr, mut num_indices) = (0u32, 0u32);
        // files built by the Studio set up all vertex buffers first and draw later: each setup as it was when
        // it got cleared again, by its address
        let mut cleared: std::collections::HashMap<u32, Vbo> = Default::default();
        for (reg, params) in Self::pica_commands(&words) {
            let param = params[0];
            match reg {
                0x0203 if param == 0 && cur.as_ref().is_some_and(|b| b.offset.is_some_and(|o| o != 0)) => {
                    let mut b = cur.take().unwrap_or_else(Vbo::empty);
                    let mut was = b.snapshot();
                    was.uniforms = Some(uniforms.clone());
                    cleared.insert(b.offset.unwrap_or(0) & 0x7FFFFFFF, was);
                    b.offset = Some(0);
                    cur = Some(b);
                }
                0x0201 => { let mut b = cur.take().unwrap_or_else(Vbo::empty); b.fmt_low = Some(param); cur = Some(b); }
                0x0202 => { let mut b = cur.take().unwrap_or_else(Vbo::empty); b.fmt_high = Some(param); cur = Some(b); }
                0x0203 => { let mut b = cur.take().unwrap_or_else(Vbo::empty); b.offset = Some(param); cur = Some(b); }
                0x0204 => { let mut b = cur.take().unwrap_or_else(Vbo::empty); b.cfg1 = Some(param); cur = Some(b); }
                0x0205 => {
                    let mut b = cur.take().unwrap_or_else(Vbo::empty);
                    b.cfg2 = Some(param);
                    let stride = (param >> 16) & 0xFF;
                    b.stride = Some(if stride == 0 { 24 } else { stride });
                    b.attr_cnt = Some((param >> 28) & 0xF);
                    b.perm_low = Some(perm_low);
                    b.perm_high = Some(perm_high);
                    b.num_attr = Some(num_attr);
                    b.uniforms = Some(uniforms.clone());
                    cur = Some(b);
                }
                0x0242 => num_attr = param.wrapping_add(1),
                0x02BB => perm_low = param,
                0x02BC => perm_high = param,
                0x02C0 => {
                    uniform_index = (param & 0xFF) << 2;
                    uniform_32 = param >> 31 != 0;
                }
                0x02C1..=0x02C8 => {
                    for value in &params {
                        let uidx = ((uniform_index >> 2) & 0x5F) as usize;
                        if uniform_32 {
                            let comp = (uniform_index & 3) as usize;
                            uniforms[uidx][3 - comp] = f32::from_bits(*value) as f64;
                        }
                        uniform_index = uniform_index.wrapping_add(1);
                    }
                }
                0x0227 => ibo_addr = param,
                0x0228 => num_indices = param,
                0x022F if cur.is_some() && num_indices > 0 && num_indices < 100000 => {
                    let mut snap = cur.as_ref().unwrap().snapshot();
                    snap.uniforms = Some(uniforms.clone());
                    draws.push(Draw { vbo: snap, ibo_offset: (ibo_addr & 0x7FFFFFFF) as u64, ibo_u16: ibo_addr >> 31 != 0, num_indices: num_indices as u64 });
                }
                _ => {}
            }
        }
        if draws.is_empty()
            && let Some(b) = &cur {
                draws.push(Draw { vbo: b.snapshot(), ibo_offset: 0, ibo_u16: false, num_indices: 3 });
            }

        if draws.iter().any(|d| d.vbo.offset == Some(0))
            && let Ok(pairs) = crate::h3d::draw_buffers(self.data)
        {
            for d in draws.iter_mut().filter(|d| d.vbo.offset == Some(0)) {
                if let Some(b) = pairs.get(&d.ibo_offset).and_then(|v| cleared.get(&(*v as u32))) {
                    d.vbo = b.snapshot();
                }
            }
        }

        let data = self.data;
        let len = data.len() as u64;
        let mut meshes = Vec::new();
        for (idx, call) in draws.iter().enumerate() {
            let vbo = &call.vbo;
            let stride = need(vbo.stride, "stride")?;
            let vbo_abs = need(vbo.offset, "offset")? & 0x7FFFFFFF;
            let ibo = call.ibo_offset;
            let n = call.num_indices;
            let indices: Vec<u32> = if !call.ibo_u16 {
                let (a, b) = (ibo.min(len) as usize, (ibo + n).min(len) as usize);
                data[a..b.max(a)].iter().map(|&x| x as u32).collect()
            } else if ibo + n * 2 <= len {
                (0..n as usize).map(|i| u16::from_le_bytes([data[ibo as usize + i * 2], data[ibo as usize + i * 2 + 1]]) as u32).collect()
            } else {
                vec![]
            };
            if indices.is_empty() {
                continue;
            }
            let max_vtx = *indices.iter().max().unwrap() as u64;
            let mut g = Mesh::new(format!("{model_name}_mesh{idx}"));
            g.indices = indices;
            g.vbo_abs = vbo_abs;
            g.ibo_abs = ibo;
            g.stride = stride;
            g.vertex_count = max_vtx + 1;
            g.index_size = if call.ibo_u16 { 2 } else { 1 };
            let attributes = vertex_attributes(vbo)?;
            if let Some(u) = &vbo.uniforms {
                let [x, y, z, _] = u[POSITION_OFFSET];
                g.position_offset = [x, y, z];
            }
            let move_by = g.position_offset;
            let mut lay_off = 0u64;
            for a in &attributes {
                if a.format != 0 && a.format != 1 {
                    lay_off += lay_off & 1;
                }
                g.layout.push(LayoutAttr { name: a.name, format: a.format, elements: a.elements, scale: a.scale, offset: lay_off });
                lay_off += a.elements * match a.format { 3 => 4, 2 => 2, _ => 1 };
            }
            for v_idx in 0..=max_vtx {
                let pos = vbo_abs + v_idx * stride;
                if pos + stride > len {
                    break;
                }
                let mut values: Vec<(u64, Vec<f64>)> = Vec::new();
                let mut off = 0u64;
                for a in &attributes {
                    if a.format != 0 && a.format != 1 {
                        off += off & 1;
                    }
                    let mut vals = Vec::new();
                    let at = |o: u64| (pos + o) as usize;
                    match a.format {
                        3 => {
                            for _ in 0..a.elements {
                                if pos + off + 4 > len {
                                    break;
                                }
                                vals.push(f32::from_le_bytes(data[at(off)..at(off) + 4].try_into().unwrap()) as f64);
                                off += 4;
                            }
                        }
                        2 => {
                            for _ in 0..a.elements {
                                if pos + off + 2 > len {
                                    break;
                                }
                                vals.push(i16::from_le_bytes([data[at(off)], data[at(off) + 1]]) as f64 * a.scale);
                                off += 2;
                            }
                        }
                        1 => {
                            for _ in 0..a.elements {
                                if pos + off >= len {
                                    break;
                                }
                                vals.push(data[at(off)] as f64 * a.scale);
                                off += 1;
                            }
                        }
                        _ => {
                            for _ in 0..a.elements {
                                if pos + off >= len {
                                    break;
                                }
                                vals.push(data[at(off)] as i8 as f64 * a.scale);
                                off += 1;
                            }
                        }
                    }
                    match values.iter_mut().find(|(k, _)| *k == a.name) {
                        Some((_, old)) => *old = vals,
                        None => values.push((a.name, vals)),
                    }
                }
                let get = |k: u64| values.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_slice());
                let p = get(0).unwrap_or(&[0.0, 0.0, 0.0]);
                if p.len() < 2 {
                    return Err("tuple index out of range".into());
                }
                g.positions.push([p[0] + move_by[0], p[1] + move_by[1], if p.len() > 2 { p[2] } else { 0.0 } + move_by[2]]);
                let nv = get(1).unwrap_or(&[0.0, 1.0, 0.0]);
                if nv.len() < 2 {
                    return Err("tuple index out of range".into());
                }
                g.normals.push([nv[0], nv[1], if nv.len() > 2 { nv[2] } else { 0.0 }]);
                let uv = get(4).unwrap_or(&[0.0, 0.0]);
                if uv.is_empty() {
                    return Err("tuple index out of range".into());
                }
                g.uvs.push([uv[0], if uv.len() > 1 { uv[1] } else { 0.0 }]);
                for (name, target) in [(5u64, &mut g.uvs1), (6, &mut g.uvs2)] {
                    if let Some(e) = get(name)
                        && !e.is_empty() {
                            target.push([e[0], if e.len() > 1 { e[1] } else { 0.0 }]);
                        }
                }
                if let Some(c) = get(3)
                    && !c.is_empty() {
                        let mut col = [1.0f64; 4];
                        for (k, x) in c.iter().take(4).enumerate() {
                            col[k] = *x;
                        }
                        g.colors.push(col);
                    }
                if let Some(b) = get(7)
                    && !b.is_empty() {
                        g.bone_indices.push(b[0].round_ties_even() as i64);
                    }
            }
            if !g.positions.is_empty() && !g.indices.is_empty() {
                meshes.push(g);
            }
        }
        Ok(meshes)
    }

    fn entries<'m>(&self, map: &'m serde_json::Map<String, Value>) -> &'m [Value] {
        self.key.as_ref().and_then(|k| map.get(k)).and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[])
    }

    /// Model export of the file (None: no meshes, like Python's empty list).
    pub fn parse_model(&self, default_name: &str, maps: &Maps) -> Result<Option<Model>, String> {
        self.parse_model_opts(default_name, maps, true)
    }

    /// `parse_models(default_name, dedupe)`: with `dedupe` false every draw stays (model_import counts draws).
    pub fn parse_model_opts(&self, default_name: &str, maps: &Maps, dedupe: bool) -> Result<Option<Model>, String> {
        u32s(self.data, self.hdr_off, 3)?;
        u32s(self.data, self.hdr_off + 12, 3)?;
        let prof = std::env::var_os("DQXI_PROFILE_BCH").is_some_and(|v| self.key.as_deref().is_some_and(|k| k.contains(v.to_str().unwrap_or("?"))));
        let mut t = std::time::Instant::now();
        let mut lap = |what: &str| {
            if prof {
                eprintln!("    {what}: {:.3}s", t.elapsed().as_secs_f64());
            }
            t = std::time::Instant::now();
        };
        let mut model_name = if default_name.is_empty() { "model".to_string() } else { default_name.to_string() };
        // without a default name: the first plain string of the string table (Python's "clean model name")
        if self.str_len > 0 && default_name.is_empty() {
            let d = &self.data[self.str_off.min(self.data.len())..(self.str_off + self.str_len).min(self.data.len())];
            let skip = ["$", "0@", "1@", "j_", "n_"];
            if let Some(s) = d.split(|&b| b == 0).filter(|s| !s.is_empty()).map(crate::pack::ascii_replace).find(|s| !skip.iter().any(|p| s.starts_with(p))) {
                model_name = s;
            }
        }
        let mut meshes = self.parse_meshes(&model_name)?;
        if meshes.is_empty() {
            return Ok(None);
        }
        lap("meshes");
        let mat_entries = self.entries(&maps.material);
        self.apply_fixed_uvs(&mut meshes, mat_entries);
        let mut textures = self.extract_textures()?;
        lap("textures");
        if !textures.is_empty() {
            let names: Vec<String> = textures.iter().map(|(n, _)| n.clone()).collect();
            let per_material = self.material_texture_names(&names)?;
            let mesh_materials = self.mesh_material_indices()?;
            let aligned = align_draws(mat_entries, &meshes);
            for (i, mesh) in meshes.iter_mut().enumerate() {
                let mut tex = String::new();
                if let Some(e) = aligned[i].filter(|e| truthy(Some(e))) {
                    tex = pick_diffuse(s(e, "tex0"), s(e, "tex1"));
                } else if i < mesh_materials.len() {
                    let mi = mesh_materials[i];
                    if mi >= 0 && (mi as usize) < per_material.len() {
                        tex = per_material[mi as usize].clone();
                    }
                }
                mesh.texture_name = if tex.is_empty() { String::new() } else { format!("{tex}.png") };
                if !tex.is_empty() {
                    mesh.material_name = format!("Material_{i}");
                }
            }
            lap("assign");
            let baked = self.bake_layered_faces(&mut meshes, &textures, mat_entries)?;
            textures.extend(baked);
            lap("bake");
        }
        self.apply_bone_placement(&mut meshes, self.entries(&maps.skin))?;
        self.apply_blend_state(&mut meshes, mat_entries, &textures)?;
        for (i, m) in meshes.iter_mut().enumerate() {
            if m.hidden && m.material_name == "default_mat" {
                m.material_name = format!("Hidden_{i}");
            }
        }
        lap("placement+blend");
        if !dedupe {
            return Ok(Some(Model { name: model_name, meshes, textures }));
        }
        // collapse exact geometry + index duplicates (layered effects, two-pass alpha)
        let mut unique: Vec<Mesh> = Vec::new();
        let mut seen: HashMap<(String, Vec<u64>, Vec<u32>), usize> = HashMap::new();
        for mesh in meshes {
            let node = mesh.node_name.strip_suffix("_Outline").unwrap_or(&mesh.node_name).to_string();
            let mut has_nan = false;
            let rounded: Vec<u64> = mesh
                .positions
                .iter()
                .flatten()
                .map(|&c| {
                    has_nan |= c.is_nan();
                    let r: f64 = format!("{c:.4}").parse().unwrap_or(c);
                    if r == 0.0 { 0 } else { r.to_bits() }
                })
                .collect();
            let key = (node, rounded, mesh.indices.clone());
            if !has_nan {
                if let Some(&k) = seen.get(&key) {
                    let kept = &mut unique[k];
                    if mesh.outline != 0.0 && kept.outline == 0.0 {
                        kept.outline_pass = mesh.outline;
                        kept.outline_rgb = mesh.tev_rgb.first().copied().unwrap_or([0.2, 0.2, 0.2]);
                    }
                    continue;
                }
                seen.insert(key, unique.len());
            }
            unique.push(mesh);
        }
        lap("dedupe");
        Ok(Some(Model { name: model_name, meshes: unique, textures }))
    }

    fn apply_bone_placement(&self, meshes: &mut [Mesh], entries: &[Value]) -> Result<(), String> {
        if entries.is_empty() {
            return Ok(());
        }
        let aligned = align_draws(entries, meshes);
        for (mesh, entry) in meshes.iter_mut().zip(aligned) {
            let Some(entry) = entry else { continue };
            if !truthy(Some(entry)) || entry.get("indices").and_then(Value::as_f64) != Some(mesh.indices.len() as f64) {
                continue;
            }
            let palette = arr(entry, "palette");
            if palette.is_empty() {
                continue;
            }
            let fixed = entry.get("fixed_bone").map(f).unwrap_or(0.0) as i64;
            let mat = |b: i64| -> Vec<f64> {
                let m = if b >= 0 && (b as usize) < palette.len() { &palette[b as usize] } else { &palette[0] };
                m.as_array().map(|a| a.iter().map(f).collect()).unwrap_or_default()
            };
            let mut positions = Vec::with_capacity(mesh.positions.len());
            let mut normals = Vec::new();
            let mut placement = Vec::with_capacity(mesh.positions.len());
            for (v, &[x, y, z]) in mesh.positions.iter().enumerate() {
                let b = mesh.bone_indices.get(v).copied().unwrap_or(fixed);
                let m = mat(b);
                if m.len() < 12 {
                    return Err(IDX_ERR.into());
                }
                placement.push(m.clone());
                positions.push([
                    x * m[0] + y * m[3] + z * m[6] + m[9],
                    x * m[1] + y * m[4] + z * m[7] + m[10],
                    x * m[2] + y * m[5] + z * m[8] + m[11],
                ]);
                if let Some(&[nx, ny, nz]) = mesh.normals.get(v) {
                    let n = [nx * m[0] + ny * m[3] + nz * m[6], nx * m[1] + ny * m[4] + nz * m[7], nx * m[2] + ny * m[5] + nz * m[8]];
                    let mut length = py_pow(py_pow(n[0], 2.0) + py_pow(n[1], 2.0) + py_pow(n[2], 2.0), 0.5);
                    if length == 0.0 {
                        length = 1.0;
                    }
                    normals.push([n[0] / length, n[1] / length, n[2] / length]);
                }
            }
            mesh.positions = positions;
            mesh.placement = Some(placement);
            if !normals.is_empty() {
                mesh.normals = normals;
            }
        }
        Ok(())
    }

    /// UV sets the vertices leave out get the draw's constant ones (`fixed_uv`); without them they would read (0, 0).
    fn apply_fixed_uvs(&self, meshes: &mut [Mesh], entries: &[Value]) {
        // not for levels: the lit shop windows (b014_110a) would shine all day, in the game they are dark
        if !self.key.as_deref().is_some_and(|k| k.contains("/3d/model/")) {
            return;
        }
        let aligned = align_draws(entries, meshes);
        for (mesh, entry) in meshes.iter_mut().zip(aligned) {
            let Some(fixed) = entry.and_then(|e| e.get("fixed_uv")).and_then(Value::as_object) else { continue };
            let n = mesh.positions.len();
            for (k, uv) in fixed {
                let (Ok(k), Some(&[ref u, ref v])) = (k.parse::<u64>(), uv.as_array().and_then(|a| a.first_chunk::<2>())) else { continue };
                if k <= 2 && !mesh.layout.iter().any(|a| a.name == 4 + k) {
                    *[&mut mesh.uvs, &mut mesh.uvs1, &mut mesh.uvs2][k as usize] = vec![[f(u), f(v)]; n];
                }
            }
        }
    }

    fn apply_blend_state(&self, meshes: &mut [Mesh], entries: &[Value], textures: &[(String, Image)]) -> Result<(), String> {
        let aligned = align_draws(entries, meshes);
        let key = self.key.clone().unwrap_or_default();
        for (index, (mesh, entry)) in meshes.iter_mut().zip(aligned).enumerate() {
            let Some(entry) = entry else { continue };
            if !truthy(Some(entry)) {
                continue;
            }
            let coords = arr(entry, "uv_coords");
            let orig = [mesh.uvs.clone(), mesh.uvs1.clone(), mesh.uvs2.clone()];
            let sources = uv_sources(&key, entry);
            let unit_uvs = |mesh: &Mesh, unit: usize| -> Option<Vec<V2>> {
                if is_red_hot(&key) && coords.get(unit).is_some_and(|c| mapping(c) == "ProjectionMap") {
                    return Some(red_hot_uvs(mesh, unit == 1));
                }
                let mut idx = sources.as_ref().and_then(|s| s.get(unit).copied()).filter(|&i| i <= 2).unwrap_or_else(|| unit_uv_set(entry, unit));
                let n = mesh.positions.len();
                let generated = |u: usize| u < coords.len() && mapping(&coords[u]) != "UvCoordinateMap";
                if !coords.is_empty() && sources.is_none() && mesh.uvs2.is_empty() && (0..unit).any(generated) {
                    let rank = (0..unit).filter(|&u| !generated(u)).count();
                    if rank < 3 && orig[rank].len() == n {
                        idx = rank;
                    }
                }
                let mut uvs: &Vec<V2> = orig.get(idx)?;
                if uvs.len() != n && mesh.uvs1.is_empty() && mesh.uvs2.is_empty() {
                    uvs = &mesh.uvs;
                }
                if uvs.len() != n {
                    return None;
                }
                match if unit < coords.len() { uv_matrix(Some(&coords[unit]), None) } else { None } {
                    Some(m) => Some(uvs.iter().map(|&[u, v]| transform_uv(&m, u, v)).collect()),
                    None => Some(uvs.clone()),
                }
            };
            if !mesh.texture_name.ends_with("_composite.png") {
                let (colour, mask) = draw_layers(entry)?;
                if let Some(c) = colour
                    && let Some(uvs) = unit_uvs(mesh, c) {
                        mesh.texture_name = format!("{}.png", s(entry, &format!("tex{c}")));
                        mesh.uvs = uvs;
                        mesh.wrap = unit_wrap(entry, c);
                        if mesh.material_name == "default_mat" {
                            mesh.material_name = format!("Material_{index}");
                        }
                    }
                if let Some((mu, channel)) = mask
                    && !mesh.texture_name.is_empty()
                        && let Some(uvs) = unit_uvs(mesh, mu) {
                            mesh.mask_texture = format!("{}.png", s(entry, &format!("tex{mu}")));
                            mesh.mask_channel = channel.into();
                            mesh.mask_uvs = uvs;
                            mesh.mask_wrap = unit_wrap(entry, mu);
                        }
            }
            mesh.blend = blend_mode(s(entry, "blend")).into();
            let colour_ops = strs(arr(entry, "tev_color_ops"));
            let mut scales: Vec<f64> = arr(entry, "tev_scale")
                .iter()
                .map(|x| match x.as_str() {
                    Some("Two") => 2.0,
                    Some("Four") => 4.0,
                    _ => 1.0,
                })
                .collect();
            scales.extend([1.0, 1.0]);
            let stage0_reads = !colour_ops.is_empty() && has_input(&colour_ops[..1], "PrimaryColor", "Color");
            let mut reads_vertex_rgb = has_input(&colour_ops, "PrimaryColor", "Color");
            let mut light = frag_light(entry, &scales);
            if is_red_hot(&key) && coords.first().is_some_and(|c| mapping(c) == "ProjectionMap") {
                mesh.uvs = red_hot_uvs(mesh, false);
            }
            // their glowing edge is one colour; its texture only fades it out
            let edge = is_red_hot(&key) && mesh.blend == "additive";
            let tev = !edge && tev_material(&key, mesh, entry, &|m: &Mesh, u| unit_uvs(m, u), textures)?;
            mesh.outline = if tev { entry.get("outline").filter(|v| truthy(Some(v))).map(f).unwrap_or(0.0) } else { 0.0 };
            if tev {
                reads_vertex_rgb = false;
                light = None;
                if mesh.material_name == "default_mat" {
                    mesh.material_name = format!("Material_{index}");
                }
            }
            let n = mesh.positions.len();
            let composite = mesh.texture_name.ends_with("_composite.png");
            let s1 = if colour_ops.len() > 1 { scales[1] } else { 1.0 };
            if reads_vertex_rgb && mesh.colors.len() == n && !composite {
                let pre = if stage0_reads { scales[0] } else { 1.0 };
                mesh.vertex_rgb = if light.is_some() {
                    mesh.colors.iter().map(|c| [clamp01(c[0]), clamp01(c[1]), clamp01(c[2])]).collect()
                } else {
                    mesh.colors.iter().map(|c| [clamp01(c[0] * pre), clamp01(c[1] * pre), clamp01(c[2] * pre)]).collect()
                };
                mesh.color_scale = s1;
                mesh.frag_light = light;
            } else if light.is_some() && n > 0 && !composite {
                mesh.vertex_rgb = vec![[1.0; 3]; n];
                mesh.color_scale = s1;
                mesh.frag_light = light;
            }
            let tint = match arr(entry, "tev_const").first().and_then(Value::as_array) {
                Some(c) if edge && c.len() >= 3 => Some([0, 1, 2].map(|k| f(&c[k]) / 255.0)),
                _ if tev => None,
                _ => const_tint(entry),
            };
            if let Some(t) = tint
                && n > 0 && !composite {
                    if !mesh.vertex_rgb.is_empty() {
                        for v in mesh.vertex_rgb.iter_mut() {
                            *v = [v[0] * t[0], v[1] * t[1], v[2] * t[2]];
                        }
                    } else {
                        mesh.vertex_rgb = vec![t; n];
                        mesh.color_scale = s1;
                    }
                }
            let reads_vertex_alpha = has_input(&strs(arr(entry, "tev_alpha_ops")), "PrimaryColor", "Alpha");
            let cn = mesh.colors.len() == n;
            if reads_vertex_alpha && mesh.blend != "opaque" && cn && mesh.colors.iter().any(|c| c[3] < 0.999) {
                mesh.vertex_alpha = mesh.colors.iter().map(|c| pmax(0.0, pmin(1.0, c[3]))).collect();
            } else if reads_vertex_alpha
                && mesh.blend == "alpha"
                && cn
                && mesh.colors.iter().all(|c| c[3] > 0.999 && (c[0] - c[1]).abs() < 0.01 && (c[1] - c[2]).abs() < 0.01)
                && !mesh.colors.is_empty()
            {
                let lo = mesh.colors.iter().map(|c| c[0]).reduce(pmin).unwrap();
                let hi = mesh.colors.iter().map(|c| c[0]).reduce(pmax).unwrap();
                if lo < 0.02 && 0.02 < hi {
                    mesh.vertex_alpha = mesh.colors.iter().map(|c| pmax(0.0, pmin(1.0, c[0]))).collect();
                }
            }
            if !mesh.vertex_rgb.is_empty() && mesh.material_name == "default_mat" {
                mesh.material_name = format!("Material_{index}");
            }
            mesh.node_name = s(entry, "node").to_string();
            let visible = entry.get("visible").map(|v| truthy(Some(v))).unwrap_or(true);
            mesh.hidden = !visible || is_alternate_variant(&mesh.node_name);
            let test = s(entry, "alpha_test");
            let (func, refv) = test.split_once(',').unwrap_or((test, ""));
            if matches!(func, "Greater" | "GreaterOrEqual") && !refv.is_empty() && refv.chars().all(|c| c.is_ascii_digit()) {
                mesh.alpha_cutoff = refv.parse::<f64>().unwrap() / 255.0;
            }
            mesh.priority = entry.get("priority").filter(|v| truthy(Some(v))).map(|v| v.as_i64().unwrap_or(f(v) as i64)).unwrap_or(0);
        }
        Ok(())
    }

    /// `_bake_layered_faces`: multi-texture face materials baked into one composite per material.
    fn bake_layered_faces(&self, meshes: &mut [Mesh], textures: &[(String, Image)], entries: &[Value]) -> Result<Vec<(String, Image)>, String> {
        let images: HashMap<&str, &Image> = textures.iter().map(|(n, i)| (n.as_str(), i)).collect();
        let aligned = align_draws(entries, meshes);
        struct Group {
            key: String,
            tev: Vec<String>,
            textures: [String; 3],
            base: usize,
            coords: Vec<Value>,
            wraps: [(String, String); 3],
            members: Vec<usize>,
        }
        let mut groups: Vec<Group> = Vec::new();
        for (mi, (mesh, entry)) in meshes.iter().zip(aligned).enumerate() {
            let Some(entry) = entry.filter(|e| truthy(Some(e))) else { continue };
            let tev_all = strs(arr(entry, "tev"));
            if entry.get("texcoord_config").and_then(Value::as_str) != Some("Config0120") || tev_all.len() < 2 {
                continue;
            }
            if !is_face(entry) {
                continue;
            }
            let Some(base) = face_base_unit(entry) else { continue };
            let mut used: Vec<String> = Vec::new();
            for stage in &tev_all[..2] {
                for src in split_stage(stage).1 {
                    if src.starts_with("Texture") && !used.iter().any(|u| u == src) {
                        used.push(src.to_string());
                    }
                }
            }
            if !used.iter().any(|u| *u == format!("Texture{base}")) || used.len() < 2 {
                continue;
            }
            let texs = [0, 1, 2].map(|u| s(entry, &format!("tex{u}")).to_string());
            let uv_sets = [&mesh.uvs, &mesh.uvs1, &mesh.uvs2];
            let mut skip = false;
            for t in &used {
                let u = last_digit(t)?;
                let name = texs.get(u).ok_or_else(|| "tuple index out of range".to_string())?;
                if name.to_lowercase().contains("env") {
                    continue;
                }
                if !images.contains_key(name.as_str()) || uv_sets[u].len() != mesh.uvs.len() {
                    skip = true;
                }
            }
            if skip {
                continue;
            }
            let coords = arr(entry, "uv_coords").to_vec();
            let wraps = [0, 1, 2].map(|u| unit_wrap(entry, u));
            let tev: Vec<String> = tev_all[..2].to_vec();
            let key = serde_json::to_string(&serde_json::json!([tev, texs, base, coords, wraps])).unwrap();
            match groups.iter_mut().find(|g| g.key == key) {
                Some(g) => g.members.push(mi),
                None => groups.push(Group { key, tev, textures: texs, base, coords, wraps, members: vec![mi] }),
            }
        }

        // composites are independent: bake them in parallel, apply in group order
        use rayon::prelude::*;
        static U8_F32: std::sync::LazyLock<[f32; 256]> = std::sync::LazyLock::new(|| std::array::from_fn(|i| i as f32 / 255.0f32));
        let u8_f32: &[f32; 256] = &U8_F32;
        #[inline(always)]
        fn wrapc(x: f64, mode: u8) -> f64 {
            match mode {
                1 => {
                    if (0.0..2.0).contains(&x) {
                        if x > 1.0 { 2.0 - x } else { x }
                    } else {
                        let m = np_mod(x, 2.0);
                        if m > 1.0 { 2.0 - m } else { m }
                    }
                }
                2 => x.clamp(0.0, 1.0),
                _ => {
                    if (0.0..1.0).contains(&x) {
                        x
                    } else {
                        np_mod(x, 1.0)
                    }
                }
            }
        }
        let ro: &[Mesh] = meshes;
        type Baked = (String, Image, Vec<(usize, Option<Vec<Option<V2>>>)>);
        let results: Vec<Result<Baked, String>> = groups.par_iter().map(|g| -> Result<Baked, String> {
            let meshes = ro;
            // the pose replaces the eye/mouth translations; everything else keeps the material's
            let matrices: [Option<[f64; 6]>; 3] = [0, 1, 2].map(|u| {
                let pose = self.face_pose.filter(|_| u < 2 && u != g.base).map(|p| p[u]);
                uv_matrix(g.coords.get(u), pose)
            });
            let tex_imgs: [Option<&Image>; 3] = [0, 1, 2].map(|u| images.get(g.textures[u].as_str()).copied());
            let is_env: [bool; 3] = [0, 1, 2].map(|u| g.textures[u].to_lowercase().contains("env"));
            let mut compiled_arr = [(Op::Replace, [Arg::One; 3]); 2];
            let mut n_stages = 0usize;
            for st in &g.tev {
                let (op_s, srcs) = split_stage(st);
                let op = match op_s {
                    "Modulate" => Op::Modulate,
                    "Add" => Op::Add,
                    "AddSigned" => Op::AddSigned,
                    "Subtract" => Op::Subtract,
                    "Interpolate" => Op::Interpolate,
                    "MultAdd" => Op::MultAdd,
                    "AddMult" => Op::AddMult,
                    _ => Op::Replace,
                };
                let arg = |k: usize| {
                    let src = srcs.get(k).copied().unwrap_or("Constant");
                    match last_digit(src) {
                        Ok(d) if src.starts_with("Texture") && d < 3 && tex_imgs[d].is_some() => Arg::Tex(d),
                        _ if src == "Previous" => Arg::Prev,
                        _ => Arg::One,
                    }
                };
                if n_stages < 2 {
                    compiled_arr[n_stages] = (op, [arg(0), arg(1), arg(2)]);
                    n_stages += 1;
                }
            }
            let compiled = &compiled_arr[..n_stages];
            let mut read_mask = [false; 3];
            for (_, a) in compiled {
                for x in a {
                    if let Arg::Tex(u) = x {
                        read_mask[*u] = true;
                    }
                }
            }
            let mode = |w: &str| match w {
                "mirror" => 1u8,
                "clamp" => 2,
                _ => 0,
            };
            let wrap_modes: [(u8, u8); 3] = [0, 1, 2].map(|u| (mode(&g.wraps[u].0), mode(&g.wraps[u].1)));
            let mut tris: Vec<(usize, usize)> = Vec::new();
            for &mi in &g.members {
                let n = meshes[mi].indices.len() as i64;
                let mut i = 0i64;
                while i < n - 2 {
                    tris.push((mi, i as usize));
                    i += 3;
                }
            }
            let mut tri_pos = Vec::with_capacity(tris.len());
            for &(mi, i) in &tris {
                let m = &meshes[mi];
                let mut t = [[0.0; 3]; 3];
                for k in 0..3 {
                    t[k] = *m.positions.get(m.indices[i + k] as usize).ok_or(IDX_ERR)?;
                }
                tri_pos.push(t);
            }
            let tp = std::time::Instant::now();
            let (size, placed) = pack_triangles(&tri_pos, 2048);
            if std::env::var_os("DQXI_PROFILE_BAKE").is_some() {
                eprintln!("    group tris {} size {size} pack {:.3}s", tri_pos.len(), tp.elapsed().as_secs_f64());
            }
            let base_img = tex_imgs[g.base].ok_or_else(|| format!("{}", g.base))?;
            let tq = std::time::Instant::now();
            let mut mean = [0.0f32; 3];
            for px in base_img.rgba.chunks_exact(4) {
                mean[0] += u8_f32[px[0] as usize];
                mean[1] += u8_f32[px[1] as usize];
                mean[2] += u8_f32[px[2] as usize];
            }
            let count = (base_img.w * base_img.h) as f32;
            let fill = mean.map(|m| (m / count * 255.0f32) as u8);
            let fill_px = [fill[0], fill[1], fill[2], 255u8];
            let mut rgba: Vec<u8> = vec![fill_px; size * size].into_flattened();
            let mut corner: HashMap<usize, Vec<Option<V2>>> = g.members.iter().map(|&mi| (mi, vec![None; meshes[mi].indices.len()])).collect();
            let sizef = size as f64;
            let mut n_hits = 0usize;
            for (&(mi, i), dest) in tris.iter().zip(&placed) {
                let mesh = &meshes[mi];
                let tri = [mesh.indices[i] as usize, mesh.indices[i + 1] as usize, mesh.indices[i + 2] as usize];
                let uv_sets = [&mesh.uvs, &mesh.uvs1, &mesh.uvs2];
                let px = [dest[0][0], dest[1][0], dest[2][0]];
                let py = [dest[0][1], dest[1][1], dest[2][1]];
                let cu = corner.get_mut(&mi).unwrap();
                for k in 0..3 {
                    cu[i + k] = Some([px[k] / sizef, 1.0 - py[k] / sizef]);
                }
                let mn = |a: [f64; 3]| a[0].min(a[1]).min(a[2]);
                let mx = |a: [f64; 3]| a[0].max(a[1]).max(a[2]);
                let x0 = pmax(mn(px) - 2.0, 0.0) as i64;
                let x1 = pmin(mx(px) + 2.0, (size - 1) as f64) as i64;
                let y0 = pmax(mn(py) - 2.0, 0.0) as i64;
                let y1 = pmin(mx(py) + 2.0, (size - 1) as f64) as i64;
                let d = (py[1] - py[2]) * (px[0] - px[2]) + (px[2] - px[1]) * (py[0] - py[2]);
                if d.abs() < 1e-9 {
                    continue;
                }
                let slack = 2.0 * 3.0f64.sqrt() / pmax(d.abs().sqrt(), 1e-6);
                let (a12, b21) = (py[1] - py[2], px[2] - px[1]);
                let (a20, b02) = (py[2] - py[0], px[0] - px[2]);

                // Collect active read units for this triangle into a small stack array
                struct ActiveUnit<'a> {
                    u: usize,
                    tw: usize,
                    twf: f64,
                    thf: f64,
                    twm1: i64,
                    thm1: i64,
                    img: &'a [u8],
                    r: [V2; 3],
                    mat: Option<[f64; 6]>,
                    wrap: (u8, u8),
                }
                let mut active: [Option<ActiveUnit<'_>>; 3] = [None, None, None];
                let mut n_active = 0usize;
                for u in 0..3 {
                    if !read_mask[u] || is_env[u] || uv_sets[u].len() != mesh.uvs.len() {
                        continue;
                    }
                    let Some(img) = tex_imgs[u] else { continue };
                    let r = [
                        *uv_sets[u].get(tri[0]).ok_or(IDX_ERR)?,
                        *uv_sets[u].get(tri[1]).ok_or(IDX_ERR)?,
                        *uv_sets[u].get(tri[2]).ok_or(IDX_ERR)?,
                    ];
                    active[n_active] = Some(ActiveUnit {
                        u,
                        tw: img.w,
                        twf: img.w as f64,
                        thf: img.h as f64,
                        twm1: img.w as i64 - 1,
                        thm1: img.h as i64 - 1,
                        img: &img.rgba,
                        r,
                        mat: matrices[u],
                        wrap: wrap_modes[u],
                    });
                    n_active += 1;
                }

                #[inline(always)]
                fn raster_body(
                    rgba: &mut [u8],
                    size: usize,
                    x0: i64,
                    x1: i64,
                    y0: i64,
                    y1: i64,
                    px2: f64,
                    py2: f64,
                    a12: f64,
                    b21: f64,
                    a20: f64,
                    b02: f64,
                    d: f64,
                    slack: f64,
                    active: &[Option<ActiveUnit<'_>>],
                    compiled: &[(Op, [Arg; 3])],
                    u8_f32: &[f32; 256],
                ) -> usize {
                    let ones = [1.0f32; 3];
                    let mut hits = 0usize;
                    for yy in y0..=y1 {
                        let gy = yy as f64 + 0.5;
                        let dy = gy - py2;
                        let w0_y = b21 * dy;
                        let w1_y = b02 * dy;
                        let row_off = (yy as usize) * size;
                        for xx in x0..=x1 {
                            let gx = xx as f64 + 0.5;
                            let dx = gx - px2;
                            let w0 = (a12 * dx + w0_y) / d;
                            let w1 = (a20 * dx + w1_y) / d;
                            let w2 = 1.0 - w0 - w1;
                            if w0 >= -slack && w1 >= -slack && w2 >= -slack {
                                hits += 1;
                                let mut w = [
                                    if w0 > 0.0 || w0.is_nan() { w0 } else { 0.0 },
                                    if w1 > 0.0 || w1.is_nan() { w1 } else { 0.0 },
                                    if w2 > 0.0 || w2.is_nan() { w2 } else { 0.0 },
                                ];
                                let sum = (w[0] + w[1]) + w[2];
                                if sum != 1.0 {
                                    w = [w[0] / sum, w[1] / sum, w[2] / sum];
                                }
                                let mut texel = [[1.0f32; 3]; 3];
                                for au in active.iter().flatten() {
                                    let mut uv0 = w[2].mul_add(au.r[2][0], w[1].mul_add(au.r[1][0], w[0] * au.r[0][0]));
                                    let mut uv1 = w[2].mul_add(au.r[2][1], w[1].mul_add(au.r[1][1], w[0] * au.r[0][1]));
                                    if let Some(m) = au.mat {
                                        let nu0 = uv0 * m[0] + uv1 * m[2] + m[4];
                                        let nu1 = uv0 * m[1] + uv1 * m[3] + m[5];
                                        uv0 = nu0;
                                        uv1 = nu1;
                                    }
                                    let xi = ((wrapc(uv0, au.wrap.0) * au.twf).floor() as i64).clamp(0, au.twm1) as usize;
                                    let yi = (((1.0 - wrapc(uv1, au.wrap.1)) * au.thf).floor() as i64).clamp(0, au.thm1) as usize;
                                    let o = (yi * au.tw + xi) * 4;
                                    texel[au.u] = [
                                        u8_f32[au.img[o] as usize],
                                        u8_f32[au.img[o + 1] as usize],
                                        u8_f32[au.img[o + 2] as usize],
                                    ];
                                }
                                let mut previous = ones;
                                for (op, srcs) in compiled {
                                    let a = match srcs[0] { Arg::Tex(u) => texel[u], Arg::Prev => previous, Arg::One => ones };
                                    let b = match srcs[1] { Arg::Tex(u) => texel[u], Arg::Prev => previous, Arg::One => ones };
                                    let cc = match srcs[2] { Arg::Tex(u) => texel[u], Arg::Prev => previous, Arg::One => ones };
                                    previous = match op {
                                        Op::Modulate => [
                                            (a[0] * b[0]).clamp(0.0, 1.0),
                                            (a[1] * b[1]).clamp(0.0, 1.0),
                                            (a[2] * b[2]).clamp(0.0, 1.0),
                                        ],
                                        Op::Add => [
                                            (a[0] + b[0]).clamp(0.0, 1.0),
                                            (a[1] + b[1]).clamp(0.0, 1.0),
                                            (a[2] + b[2]).clamp(0.0, 1.0),
                                        ],
                                        Op::AddSigned => [
                                            (a[0] + b[0] - 0.5).clamp(0.0, 1.0),
                                            (a[1] + b[1] - 0.5).clamp(0.0, 1.0),
                                            (a[2] + b[2] - 0.5).clamp(0.0, 1.0),
                                        ],
                                        Op::Subtract => [
                                            (a[0] - b[0]).clamp(0.0, 1.0),
                                            (a[1] - b[1]).clamp(0.0, 1.0),
                                            (a[2] - b[2]).clamp(0.0, 1.0),
                                        ],
                                        Op::Interpolate => [
                                            (a[0] * cc[0] + b[0] * (1.0 - cc[0])).clamp(0.0, 1.0),
                                            (a[1] * cc[1] + b[1] * (1.0 - cc[1])).clamp(0.0, 1.0),
                                            (a[2] * cc[2] + b[2] * (1.0 - cc[2])).clamp(0.0, 1.0),
                                        ],
                                        Op::MultAdd => [
                                            (a[0] * b[0] + cc[0]).clamp(0.0, 1.0),
                                            (a[1] * b[1] + cc[1]).clamp(0.0, 1.0),
                                            (a[2] * b[2] + cc[2]).clamp(0.0, 1.0),
                                        ],
                                        Op::AddMult => [
                                            ((a[0] + b[0]) * cc[0]).clamp(0.0, 1.0),
                                            ((a[1] + b[1]) * cc[1]).clamp(0.0, 1.0),
                                            ((a[2] + b[2]) * cc[2]).clamp(0.0, 1.0),
                                        ],
                                        Op::Replace => [
                                            a[0].clamp(0.0, 1.0),
                                            a[1].clamp(0.0, 1.0),
                                            a[2].clamp(0.0, 1.0),
                                        ],
                                    };
                                }
                                let o = (row_off + xx as usize) * 4;
                                rgba[o] = (previous[0] * 255.0f32) as u8;
                                rgba[o + 1] = (previous[1] * 255.0f32) as u8;
                                rgba[o + 2] = (previous[2] * 255.0f32) as u8;
                            }
                        }
                    }
                    hits
                }

                #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                #[target_feature(enable = "avx,fma,sse4.1")]
                unsafe fn raster_fma(
                    rgba: &mut [u8],
                    size: usize,
                    x0: i64,
                    x1: i64,
                    y0: i64,
                    y1: i64,
                    px2: f64,
                    py2: f64,
                    a12: f64,
                    b21: f64,
                    a20: f64,
                    b02: f64,
                    d: f64,
                    slack: f64,
                    active: &[Option<ActiveUnit<'_>>],
                    compiled: &[(Op, [Arg; 3])],
                    u8_f32: &[f32; 256],
                ) -> usize {
                    raster_body(rgba, size, x0, x1, y0, y1, px2, py2, a12, b21, a20, b02, d, slack, active, compiled, u8_f32)
                }

                #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                let tri_hits = if std::arch::is_x86_feature_detected!("avx")
                    && std::arch::is_x86_feature_detected!("fma")
                    && std::arch::is_x86_feature_detected!("sse4.1")
                {
                    unsafe { raster_fma(&mut rgba, size, x0, x1, y0, y1, px[2], py[2], a12, b21, a20, b02, d, slack, &active[..n_active], compiled, u8_f32) }
                } else {
                    raster_body(&mut rgba, size, x0, x1, y0, y1, px[2], py[2], a12, b21, a20, b02, d, slack, &active[..n_active], compiled, u8_f32)
                };
                #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
                let tri_hits = raster_body(&mut rgba, size, x0, x1, y0, y1, px[2], py[2], a12, b21, a20, b02, d, slack, &active[..n_active], compiled, u8_f32);
                n_hits += tri_hits;
            }
            let name = format!("{}_composite", g.textures[g.base]);
            if std::env::var_os("DQXI_PROFILE_BAKE").is_some() {
                eprintln!("    group total {:.3}s hits {n_hits}", tq.elapsed().as_secs_f64());
            }
            let updates = g.members.iter().map(|&mi| (mi, corner.remove(&mi))).collect();
            Ok((name, Image { w: size, h: size, rgba }, updates))
        }).collect();
        let mut baked = Vec::new();
        for r in results {
            let (name, img, updates) = r?;
            for (mi, cu) in updates {
                meshes[mi].corner_uvs = cu;
                meshes[mi].texture_name = format!("{name}.png");
            }
            baked.push((name, img));
        }
        Ok(baked)
    }
}

fn match_material_texture(mat_name: &str, texture_names: &[String]) -> String {
    let low_name = mat_name.to_lowercase();
    if mat_name.is_empty() || low_name.starts_with("lambert") || low_name.starts_with("default") {
        return String::new();
    }
    let mut norms: Vec<String> = vec![low_name.clone()];
    if let Some((_, rest)) = low_name.split_once('_')
        && !norms.contains(&rest.to_string()) {
            norms.push(rest.to_string());
        }
    let mut cleaned: Vec<String> = Vec::new();
    for n in norms {
        let mut n = n;
        for token in ["_mt", "-mt"] {
            if n.ends_with(token) {
                n.truncate(n.len() - token.len());
            }
        }
        let n = n.replace("_high", "").replace("_low", "");
        let n = n.trim_matches(|c| c == '_' || c == ' ').to_string();
        if !n.is_empty() && !cleaned.contains(&n) {
            cleaned.push(n);
        }
    }
    let norms: Vec<String> = cleaned.into_iter().filter(|n| !matches!(n.as_str(), "high" | "low" | "mt" | "")).collect();
    if norms.is_empty() {
        return String::new();
    }
    let any_norm = |t: &str| norms.iter().any(|n| n.contains(t));
    let shortest = |c: Vec<&String>| c.into_iter().min_by_key(|t| t.chars().count()).cloned();
    if any_norm("body")
        && let Some(t) = shortest(texture_names.iter().filter(|t| t.to_lowercase().contains("body")).collect()) {
            return t;
        }
    if any_norm("hair")
        && let Some(t) = shortest(texture_names.iter().filter(|t| { let l = t.to_lowercase(); l.contains("hair") && !l.contains("env") }).collect()) {
            return t;
        }
    if any_norm("face") {
        let c = texture_names.iter().filter(|t| {
            let l = t.to_lowercase();
            l.ends_with("_high") && !l.contains("body") && !l.contains("hair") && !l.contains("runway") && !l.contains("env")
        }).collect();
        if let Some(t) = shortest(c) {
            return t;
        }
    }
    let mut bad: &[&str] = &["env", "cubemap", "silhouette", "nuki", "runway"];
    if norms.iter().any(|n| bad.iter().any(|t| n.contains(t))) {
        bad = &[];
    }
    let mut ranked: Vec<(i32, usize, &String)> = Vec::new();
    for tex in texture_names {
        let low = tex.to_lowercase();
        let mut best = 99;
        for norm in &norms {
            let rank = if low == *norm {
                0
            } else if low.ends_with(&format!("_{norm}")) || low.ends_with(norm.as_str()) {
                1
            } else if low.contains(&format!("_{norm}")) {
                2
            } else {
                continue;
            };
            best = best.min(rank);
        }
        if best == 99 {
            continue;
        }
        if bad.iter().any(|t| low.contains(t)) {
            best += 10;
        }
        ranked.push((best, low.chars().count(), tex));
    }
    ranked.sort();
    ranked.first().map(|r| r.2.clone()).unwrap_or_default()
}

/// Pairs each draw with its manifest entry by its buffer offsets (`_align_draws`).
fn align_draws<'e>(entries: &'e [Value], meshes: &[Mesh]) -> Vec<Option<&'e Value>> {
    if entries.is_empty() {
        return vec![None; meshes.len()];
    }
    if entries.iter().all(|e| e.is_null() || e.get("ibo").is_some()) {
        let mut by_key: HashMap<(u64, u64), &Value> = HashMap::new();
        for e in entries.iter().filter(|e| !e.is_null()) {
            let k = |n: &str| e.get(n).and_then(Value::as_f64).map(f64::to_bits).unwrap_or(u64::MAX);
            by_key.insert((k("vbo"), k("ibo")), e);
        }
        return meshes.iter().map(|m| by_key.get(&((m.vbo_abs as f64).to_bits(), (m.ibo_abs as f64).to_bits())).copied()).collect();
    }
    if entries.len() != meshes.len() {
        return vec![None; meshes.len()];
    }
    entries.iter().map(|e| if e.is_null() { None } else { Some(e) }).collect()
}

/// Colour (0..1) of the texel at `uv`, when it is opaque.
fn opaque_texel(img: &Image, uv: V2, wrap: &(String, String)) -> Option<V3> {
    let wrapped = |x: f64, mode: &str| {
        match mode {
            "mirror" => {
                let m = x.rem_euclid(2.0);
                if m > 1.0 { 2.0 - m } else { m }
            }
            "clamp" => x.clamp(0.0, 1.0),
            _ => x.rem_euclid(1.0),
        }
    };
    let (x, y, w, h) = (wrapped(uv[0], &wrap.0), wrapped(uv[1], &wrap.1), img.w, img.h);
    let (px, py) = (((x * w as f64) as usize).min(w - 1), (((1.0 - y) * h as f64) as usize).min(h - 1));
    let p = img.rgba.get((py * w + px) * 4..)?.first_chunk::<4>()?;
    (p[3] == 255).then(|| [p[0], p[1], p[2]].map(|c| c as f64 / 255.0))
}

/// `_tev_material`: a monster draw's combiner as `dqxi_tev_*` lines; false keeps the plain export.
fn tev_material(
    key: &str,
    mesh: &mut Mesh,
    entry: &Value,
    unit_uvs: &dyn Fn(&Mesh, usize) -> Option<Vec<V2>>,
    textures: &[(String, Image)],
) -> Result<bool, String> {
    let stages = arr(entry, "tev_full");
    if stages.is_empty() || !(is_monster_key(key) || adds_textures(key, entry) || is_gold(entry) || is_red_hot(key)) || mesh.has_corner_uvs() || mesh.texture_name.ends_with("_composite.png") {
        return Ok(false);
    }
    let coords = arr(entry, "uv_coords");
    let tex = |u: usize| s(entry, &format!("tex{u}"));
    let is_env = |u: usize| coords.get(u).and_then(|c| c.get("mapping")).and_then(Value::as_str) == Some("CameraSphereEnvMap");
    // a unit that reads one constant point becomes a constant colour, so it needs no UV set
    let mut constant: [Option<V3>; 3] = [None; 3];
    for (u, c) in constant.iter_mut().enumerate() {
        if tex(u).is_empty() || is_env(u) {
            continue;
        }
        if let Some(uvs) = unit_uvs(mesh, u)
            && uvs.len() > 1
            && uvs.iter().all(|p| *p == uvs[0])
            && let Some((_, img)) = textures.iter().find(|(n, _)| n == tex(u))
        {
            *c = opaque_texel(img, uvs[0], &unit_wrap(entry, u));
        }
    }
    let mut lines = Vec::new();
    let mut used: Vec<usize> = Vec::new();
    for stage in stages {
        let op = s(stage, "op");
        let src = strs(arr(stage, "src"));
        let argv = strs(arr(stage, "arg"));
        let args: Vec<(String, String)> = src.into_iter().zip(argv).take(tev_args(op)).collect();
        let scale_name = s(stage, "scale");
        if op == "Replace" {
            let a0 = args.first().ok_or(IDX_ERR)?;
            if a0.0 == "Previous" && a0.1 == "Color" && scale_name == "One" {
                continue;
            }
        }
        let mut const_rgb = [0.0; 3];
        for (o, c) in const_rgb.iter_mut().zip(arr(stage, "const")) {
            *o = f(c) / 255.0;
        }
        let mut folded: Option<V3> = None;
        let uses_const = args.iter().any(|(src, _)| src == "Constant");
        let mut tokens = Vec::new();
        for (src, arg) in &args {
            let (Some(a), Some(b)) = (tev_source(src), tev_operand(arg)) else { return Ok(false) };
            if src.starts_with("Texture") {
                let u = last_digit(src)?;
                if let Some(c) = constant.get(u).copied().flatten() {
                    if folded.is_some_and(|x| x != c) || (uses_const && c != const_rgb) {
                        return Ok(false); // two different constants in one stage
                    }
                    folded = Some(c);
                    tokens.push(format!("const{b}"));
                    continue;
                }
                if !used.contains(&u) {
                    used.push(u);
                }
            }
            tokens.push(format!("{a}{b}"));
        }
        while tokens.len() < 3 {
            tokens.push("prev".into());
        }
        let scale = match scale_name {
            "Two" => 2,
            "Four" => 4,
            _ => 1,
        };
        let consts: Vec<String> = folded.unwrap_or(const_rgb).iter().map(|&c| crate::pyrepr::fixed(c, 4)).collect();
        lines.push(format!("dqxi_tev_stage {op} {scale} {} {}", tokens.join(" "), consts.join(" ")));
    }
    used.sort();
    let sets: Vec<(usize, Vec<V2>)> = used.iter().filter(|&&u| !is_env(u)).filter_map(|&u| Some((u, unit_uvs(mesh, u)?))).collect();
    let show = |mesh: &mut Mesh, (u, uvs): &(usize, Vec<V2>)| {
        mesh.uvs = uvs.clone();
        mesh.texture_name = format!("{}.png", tex(*u));
        mesh.wrap = unit_wrap(entry, *u);
    };
    // the main texture must not be one that became a constant
    if constant.iter().any(Option::is_some)
        && let Some(first) = sets.first()
        && mesh.uvs.iter().all(|p| *p == mesh.uvs[0])
    {
        if mesh.mask_uvs == mesh.uvs {
            mesh.mask_uvs = vec![];
            mesh.mask_texture = String::new();
        }
        show(mesh, first);
    }
    // There are two UV slots, and the mask uses the second. When it shares the main texture's UVs and another texture
    // reads a different set, that one becomes the main texture (cape of the Lord of Shadows, m135a).
    if !mesh.mask_uvs.is_empty()
        && mesh.mask_uvs == mesh.uvs
        && let Some(other) = sets.iter().find(|(_, uvs)| *uvs != mesh.uvs)
    {
        show(mesh, other);
    }
    for unit in used {
        let name = tex(unit);
        if name.is_empty() {
            return Ok(false);
        }
        let mode = if is_env(unit) {
            "env"
        } else {
            match sets.iter().find(|(u, _)| *u == unit) {
                Some((_, uvs)) if *uvs != mesh.uvs => {
                    if mesh.mask_uvs.is_empty() {
                        mesh.mask_uvs = uvs.clone();
                    }
                    if *uvs != mesh.mask_uvs {
                        return Ok(false); // a third set: the single texture is better than a wrong one
                    }
                    "uv2"
                }
                _ => "uv",
            }
        };
        let wrap = unit_wrap(entry, unit);
        lines.push(format!("dqxi_tev_unit {unit} {mode} {} {} {name}.png", wrap.0, wrap.1));
    }
    let (light_amb, light_dif, direction) = CHARA_LIGHT;
    let col = |k: &str, d: [f64; 3]| -> Vec<f64> {
        if truthy(entry.get(k)) { arr(entry, k).iter().map(f).collect() } else { d.to_vec() }
    };
    let (mat_amb, mat_dif, emission) = (col("mat_ambient", [255.0; 3]), col("mat_diffuse", [255.0; 3]), col("mat_emission", [0.0; 3]));
    if mat_amb.len() < 3 || mat_dif.len() < 3 || emission.len() < 3 {
        return Err(IDX_ERR.into());
    }
    let ambient = [0, 1, 2].map(|k| pmin((emission[k] + mat_amb[k] * light_amb[k] / 255.0) / 255.0, 1.0));
    let diffuse = [0, 1, 2].map(|k| mat_dif[k] * light_dif[k] / 255.0 / 255.0);
    let vals: Vec<String> = ambient.iter().chain(&diffuse).chain(&direction).map(|&x| crate::pyrepr::fixed(x, 4)).collect();
    lines.push(format!("dqxi_tev_light {}", vals.join(" ")));
    if s(entry, "cull") == "BackFace" {
        lines.push("dqxi_cull back".into());
    }
    let n = mesh.positions.len();
    mesh.tev_rgb = if mesh.colors.len() == n {
        mesh.colors.iter().map(|c| [clamp01(c[0]), clamp01(c[1]), clamp01(c[2])]).collect()
    } else {
        let fc: Vec<f64> = if truthy(entry.get("fixed_color")) { arr(entry, "fixed_color").iter().map(f).collect() } else { vec![1.0; 3] };
        if fc.len() < 3 {
            return Err(IDX_ERR.into());
        }
        vec![[clamp01(fc[0]), clamp01(fc[1]), clamp01(fc[2])]; n]
    };
    mesh.tev = lines;
    Ok(true)
}

#[derive(Clone, Copy)]
enum Op {
    Modulate,
    Add,
    AddSigned,
    Subtract,
    Interpolate,
    MultAdd,
    AddMult,
    Replace,
}
#[derive(Clone, Copy)]
enum Arg {
    Tex(usize),
    Prev,
    One,
}

/// `_pack_triangles`: triangles laid out flat and shelf-packed into a square canvas.
fn pack_triangles(tris: &[[V3; 3]], max_size: usize) -> (usize, Vec<[V2; 3]>) {
    let sub = |a: V3, b: V3| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let mut flat: Vec<[V2; 3]> = Vec::with_capacity(tris.len());
    for p in tris {
        let (e1, e2) = (sub(p[1], p[0]), sub(p[2], p[0]));
        let l1 = dot3(e1, e1).sqrt();
        if l1 < 1e-12 {
            flat.push([[0.0; 2]; 3]);
            continue;
        }
        let x2 = dot3(e2, e1) / l1;
        let cross = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
        let y2 = dot3(cross, cross).sqrt() / l1;
        let mut pts = [[0.0, 0.0], [l1, 0.0], [x2, y2]];
        let mn = pts[0][0].min(pts[1][0]).min(pts[2][0]);
        for q in pts.iter_mut() {
            q[0] -= mn;
        }
        flat.push(pts);
    }
    let colmax = |f: &[V2; 3], c: usize| f[0][c].max(f[1][c]).max(f[2][c]);
    let mut total = 0.0f64;
    for fl in &flat {
        total += pmax(colmax(fl, 0), 1e-9) * pmax(colmax(fl, 1), 1e-9);
    }
    if total == 0.0 {
        total = 1.0;
    }
    let size = if tris.len() > 64 { max_size } else { 1024 };
    let sizef = size as f64;
    let pad = 5.0;
    let mut scale = (0.45 * sizef * sizef / total).sqrt();
    let mut order: Vec<usize> = (0..flat.len()).collect();
    order.sort_by(|&a, &b| (-colmax(&flat[a], 1)).partial_cmp(&-colmax(&flat[b], 1)).unwrap_or(std::cmp::Ordering::Equal));
    loop {
        let (mut x, mut y, mut row) = (pad, pad, 0.0f64);
        let mut ok = true;
        let mut result = vec![[[0.0; 2]; 3]; flat.len()];
        for &k in &order {
            let fk = flat[k].map(|q| [q[0] * scale, q[1] * scale]);
            let w = pmax(colmax(&fk, 0), 1.0);
            let h = pmax(colmax(&fk, 1), 1.0);
            if x + w + pad > sizef {
                x = pad;
                y = y + row + pad;
                row = 0.0;
            }
            if y + h + pad > sizef {
                ok = false;
                break;
            }
            result[k] = fk.map(|q| [q[0] + x, q[1] + y]);
            x += w + pad;
            row = pmax(row, h);
        }
        if ok {
            return (size, result);
        }
        scale *= 0.9;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variant_regex() {
        assert!(is_alternate_variant("L_Hand03_MS"));
        assert!(!is_alternate_variant("L_Hand01_MS"));
        assert!(is_alternate_variant("m104_Hand_R_02_MS_Outline"));
        assert!(!is_alternate_variant("Body"));
        assert!(is_monster_key("game_data/packs/x/3d/model/m104_a.bch"));
        assert!(!is_monster_key("game_data/packs/x/3d/model/mx04.bch"));
    }

    #[test]
    fn np_mod_like_numpy() {
        // python: np.mod([-0.25, 1.25, -2.0, 0.0], 1.0), np.mod(-0.5, 2.0)
        assert_eq!(np_mod(-0.25, 1.0), 0.75);
        assert_eq!(np_mod(1.25, 1.0), 0.25);
        assert_eq!(np_mod(-2.0, 1.0).to_bits(), 0.0f64.to_bits());
        assert_eq!(np_mod(-0.5, 2.0), 1.5);
        for &x in &[-3.75, -1e-17, 0.9999999999999999, 12345.678, -2.0000000000000004, 7.0, -0.0, 3.5e15] {
            for b in [1.0, 2.0] {
                let mut m = x % b;
                if m != 0.0 { if (b < 0.0) != (m < 0.0) { m += b; } } else { m = 0.0f64.copysign(b); }
                assert_eq!(np_mod(x, b).to_bits(), m.to_bits(), "{x} {b}");
            }
        }
    }
}

#[cfg(test)]
mod added_texture_tests {
    /// Hoodlum (m048a_h): the colour texture reads the second UV set. Three zeros mean the setting is unused.
    #[test]
    fn units_read_the_uv_set_the_material_names() {
        let uv = serde_json::json!({"mapping": "UvCoordinateMap"});
        let env = serde_json::json!({"mapping": "CameraSphereEnvMap"});
        let mut e = serde_json::json!({"tex0": "a", "tex1": "b", "tex2": "c", "tex_sources": [1, 0, 4], "uv_coords": [uv, uv, env]});
        assert_eq!(super::uv_sources("game_data/packs/3d/model/m048a_h/m048a_h.bch", &e), Some(vec![1, 0, 4]));
        assert_eq!(super::uv_sources("game_data/packs/3d/bg/b001_101a/b001_101a.bch", &e), None);
        e["tex_sources"] = serde_json::json!([0, 0, 0]);
        assert_eq!(super::uv_sources("game_data/packs/3d/model/m048a_h/m048a_h.bch", &e), None);
    }

    #[test]
    fn constant_uvs_read_one_opaque_texel() {
        // 2 x 2: the top row is red, green; the bottom row blue, clear
        let img = super::Image { w: 2, h: 2, rgba: vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 9, 9, 9, 0] };
        let at = |u, v, m: &str| super::opaque_texel(&img, [u, v], &(m.into(), m.into()));
        assert_eq!(at(0.1, 0.9, "repeat"), Some([1.0, 0.0, 0.0]));
        assert_eq!(at(1.1, 0.9, "mirror"), Some([0.0, 1.0, 0.0]));
        assert_eq!(at(-3.0, 0.1, "clamp"), Some([0.0, 0.0, 1.0]));
        assert_eq!(at(0.9, 0.1, "repeat"), None);
    }

    /// The fish's entry as setup writes it: there is no `tex_sources` in it.
    #[test]
    fn fish_is_found_in_the_data_setup_writes() {
        let e = serde_json::json!({"tev": ["Add(Texture0,Texture1,Constant)", "Modulate(Previous,PrimaryColor,Texture0)"], "texcoord_config": "Config0120"});
        assert!(super::adds_textures("game_data/packs/3d/model/ani21000a_h/ani21000a_h.bch", &e));
        assert!(!super::adds_textures("game_data/packs/3d/model/cha01010a_h/cha01010a_h.bch", &e));
    }
}
