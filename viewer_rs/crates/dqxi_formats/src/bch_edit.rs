//! In-place BCH edits (RP3f part 3b): ports of `tools/bch_writer.py` (grow one draw call), `tools/model_import.py`
//! (an OBJ replaces a draw's geometry), `tools/model_patch.py` (same-size position / index patches) and
//! `tools/bch_texture_patch.py` (re-encode one embedded texture in place). `asset_replace.rs` uses them for the
//! `model` / `model-texture` families; `cmd_*` are the Python `main`s (see `tools.rs`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::bch::{BchParser, LayoutAttr, Maps, Mesh};
use crate::json::{self, Py};
use crate::level_tools::{abs, pstr, py_float, py_int, py_round, py_splitlines, write_text, Args, Exit, R};
use crate::pica_tex::Fmt;
use crate::pyrepr;

/// A Python exception (`"ValueError: text"`) or a `SystemExit("text")`.
#[derive(Debug, Clone)]
pub enum PErr {
    Exc(String),
    Sys(String),
}

pub type PR<T> = Result<T, PErr>;

fn exc(class: &str, msg: impl std::fmt::Display) -> PErr {
    PErr::Exc(format!("{class}: {msg}"))
}

fn value_err(msg: impl std::fmt::Display) -> PErr {
    exc("ValueError", msg)
}

impl PErr {
    /// What `asset_replace.main` catches (`except (OSError, ValueError, KeyError)`) and reports as the error text.
    pub fn caught(&self) -> Option<&str> {
        match self {
            PErr::Exc(m) => {
                let class = m.split(':').next().unwrap_or("");
                matches!(class, "ValueError" | "KeyError" | "OSError" | "FileNotFoundError" | "PermissionError" | "UnidentifiedImageError").then_some(m.as_str())
            }
            PErr::Sys(_) => None,
        }
    }
}

impl From<PErr> for Exit {
    fn from(e: PErr) -> Exit {
        match e {
            PErr::Exc(m) => Exit::Err(m),
            PErr::Sys(m) => Exit::Sys(m),
        }
    }
}

fn idx_err() -> PErr {
    exc("IndexError", "list index out of range")
}

/// Python `seq[i]` (negative indices count from the end).
fn py_get<T>(v: &[T], i: i64) -> PR<&T> {
    let j = if i < 0 { i + v.len() as i64 } else { i };
    if j < 0 || j as usize >= v.len() {
        return Err(idx_err());
    }
    Ok(&v[j as usize])
}

fn u32_at(b: &[u8], off: u64) -> PR<u32> {
    let o = off as usize;
    if off + 4 > b.len() as u64 {
        return Err(exc("error", format!("unpack_from requires a buffer of at least {} bytes for unpacking 4 bytes at offset {off} (actual buffer size is {})", off + 4, b.len())));
    }
    Ok(u32::from_le_bytes(b[o..o + 4].try_into().unwrap()))
}

fn put_u32(b: &mut [u8], off: u64, v: u32) -> PR<()> {
    let o = off as usize;
    if off + 4 > b.len() as u64 {
        return Err(exc("error", format!("pack_into requires a buffer of at least {} bytes for packing 4 bytes at offset {off} (actual buffer size is {})", off + 4, b.len())));
    }
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    Ok(())
}

/// `struct.pack_into("<f", ...)`: OverflowError for a finite value past the f32 range.
fn put_f32(b: &mut [u8], off: u64, v: f64) -> PR<()> {
    let f = v as f32;
    if f.is_infinite() && v.is_finite() {
        return Err(exc("OverflowError", "float too large to pack with f format"));
    }
    let o = off as usize;
    if off + 4 > b.len() as u64 {
        return Err(exc("error", format!("pack_into requires a buffer of at least {} bytes for packing 4 bytes at offset {off} (actual buffer size is {})", off + 4, b.len())));
    }
    b[o..o + 4].copy_from_slice(&f.to_le_bytes());
    Ok(())
}

fn put_3f(b: &mut [u8], off: u64, v: [f64; 3]) -> PR<()> {
    if off + 12 > b.len() as u64 {
        return Err(exc("error", format!("pack_into requires a buffer of at least {} bytes for packing 12 bytes at offset {off} (actual buffer size is {})", off + 12, b.len())));
    }
    for (k, c) in v.iter().enumerate() {
        put_f32(b, off + 4 * k as u64, *c)?;
    }
    Ok(())
}

/// The BCH header (`struct.unpack_from("<4sBBH6I6I", data, 0)`).
#[derive(Clone, Copy, Debug)]
struct Hdr {
    hdr_off: u64,
    str_off: u64,
    cmd_off: u64,
    data_off: u64,
    data_ext_off: u64,
    reloc_off: u64,
    str_len: u64,
    cmd_len: u64,
    data_len: u64,
    reloc_len: u64,
}

fn header(b: &[u8]) -> PR<Hdr> {
    if b.len() < 0x44 || &b[..4] != b"BCH\0" {
        return Err(value_err("Invalid BCH binary model header"));
    }
    let w = |k: u64| u32_at(b, 8 + 4 * k).map(|v| v as u64);
    Ok(Hdr {
        hdr_off: w(0)?,
        str_off: w(1)?,
        cmd_off: w(2)?,
        data_off: w(3)?,
        data_ext_off: w(4)?,
        reloc_off: w(5)?,
        str_len: w(7)?,
        cmd_len: w(8)?,
        data_len: w(9)?,
        reloc_len: w(11)?,
    })
}

impl Hdr {
    fn section_base(&self, section: u32) -> Option<u64> {
        Some(match section {
            0 => self.hdr_off,
            1 => self.str_off,
            2 | 3 => self.cmd_off,
            4..=8 => self.data_off | if section == 7 { 1 << 31 } else { 0 },
            9..=13 => self.data_ext_off | if section == 12 { 1 << 31 } else { 0 },
            _ => return None,
        })
    }
}

/// `project-relative posix key` of a source path (the manifests' key), as `BchParser._source_key`.
pub fn source_key(root: &Path, p: &Path) -> Option<String> {
    let a = normalize(&abs(root, &p.to_string_lossy()));
    a.strip_prefix(root).ok().map(|r| r.to_string_lossy().replace('\\', "/"))
}

fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// The SPICA manifests the parser places bone-attached draws with.
pub fn load_maps(root: &Path) -> Maps {
    Maps::load(&root.join("game_assets").join("models")).unwrap_or_default()
}

/// Only the skin map: what geometry edits need (bone placement); the material map only names textures and blending.
pub fn load_skin_map(root: &Path) -> Maps {
    Maps::load_parts(&root.join("game_assets").join("models"), false).unwrap_or_default()
}

/// `BchParser(data, source_path).parse_models(name, dedupe)` meshes that have positions and indices.
pub fn draw_meshes(bch: &[u8], key: Option<String>, maps: &Maps, name: &str, dedupe: bool) -> PR<Vec<Mesh>> {
    header(bch)?;
    let p = BchParser::new(bch, key).map_err(value_err)?;
    let model = p.parse_model_opts(name, maps, dedupe).map_err(|e| exc("Error", e))?;
    Ok(model.map(|m| m.meshes).unwrap_or_default().into_iter().filter(|m| !m.positions.is_empty() && !m.indices.is_empty()).collect())
}

// ---------------------------------------------------------------------------------------------- bch_writer

/// One draw in command order: the file offsets of its address / count words.
#[derive(Clone, Debug)]
pub struct DrawCall {
    pub vbo_word: u64,
    pub ibo_word: u64,
    pub count_word: u64,
    pub stride: u32,
    pub indices: u32,
}

pub fn draw_calls(bch: &[u8]) -> PR<Vec<DrawCall>> {
    let h = header(bch)?;
    let n = (h.cmd_len / 4) as usize;
    let words: Vec<u32> = (0..n).map(|k| u32_at(bch, h.cmd_off + 4 * k as u64)).collect::<PR<_>>()?;
    let mut out = vec![];
    let (mut s203, mut s227, mut s228, mut stride): (Option<usize>, Option<usize>, Option<usize>, Option<u32>) = (None, None, None, None);
    let mut i = 0usize;
    while i + 1 < n {
        let command = words[i + 1];
        let pos = i;
        i += 2;
        let reg = command & 0xFFFF;
        let extra = ((command >> 20) & 0x7FF) as usize;
        let consecutive = command >> 31 != 0;
        let mut entries = vec![(reg, pos)];
        if consecutive {
            for k in 0..extra {
                if i < n {
                    entries.push((reg + 1 + k as u32, i));
                    i += 1;
                }
            }
        } else {
            i += extra;
        }
        for (r, w) in entries {
            match r {
                0x203 => s203 = Some(w),
                0x227 => s227 = Some(w),
                0x228 => s228 = Some(w),
                0x205 => stride = Some((words[w] >> 16) & 0xFF),
                0x22F => {
                    if let (Some(c), Some(ib), Some(vb)) = (s228, s227, s203)
                        && words[c] > 0 {
                            out.push(DrawCall {
                                vbo_word: h.cmd_off + 4 * vb as u64,
                                ibo_word: h.cmd_off + 4 * ib as u64,
                                count_word: h.cmd_off + 4 * c as u64,
                                stride: stride.unwrap_or(0),
                                indices: words[c],
                            });
                        }
                }
                _ => {}
            }
        }
        if i % 2 == 1 {
            i += 1;
        }
    }
    Ok(out)
}

/// Location (file offset) -> (relocation entry offset, target section id).
fn reloc_entries(bch: &[u8], h: &Hdr) -> PR<HashMap<u64, (u64, u32)>> {
    let mut out = HashMap::new();
    let mut off = 0;
    while off < h.reloc_len {
        let e = h.reloc_off + off;
        off += 4;
        let v = u32_at(bch, e)?;
        let ptr = (v & 0x1FFFFFF) as u64;
        let target = (v >> 25) & 0xF;
        let Some(base) = h.section_base(v >> 29) else { continue };
        let loc = (base & 0x7FFFFFFF) + if target != 1 { ptr << 2 } else { ptr };
        out.insert(loc, (e, target));
    }
    Ok(out)
}

/// `grow_draw`: replace draw `draw`'s vertex buffer and index list (any size); the buffers go to the end of the
/// raw-data section and everything behind it moves.
pub fn grow_draw(bch: &[u8], draw: i64, vbo: &[u8], indices: &[u32]) -> PR<Vec<u8>> {
    let h = header(bch)?;
    let draws = draw_calls(bch)?;
    let d = py_get(&draws, draw)?.clone();
    let rel = reloc_entries(bch, &h)?;
    let pad4 = |n: u64| (4 - n % 4) % 4;
    let pad = pad4(h.data_len);
    let base = h.data_len + pad;
    let new_vbo_off = base;
    let new_ibo_off = base + vbo.len() as u64 + pad4(vbo.len() as u64);
    let ibo_rel = *rel.get(&d.ibo_word).ok_or_else(|| exc("KeyError", d.ibo_word))?;
    let use16 = indices.iter().copied().max().unwrap_or(0) > 255 || ibo_rel.1 == 7;
    let mut ibo: Vec<u8> = if use16 { indices.iter().flat_map(|&v| (v as u16).to_le_bytes()).collect() } else { indices.iter().map(|&v| v as u8).collect() };
    ibo.resize(ibo.len() + pad4(ibo.len() as u64) as usize, 0);
    let mut blob = vec![0u8; pad as usize];
    blob.extend_from_slice(vbo);
    blob.resize(blob.len() + pad4(vbo.len() as u64) as usize, 0);
    blob.extend_from_slice(&ibo);
    let added = blob.len() as u64;
    let insert_at = ((h.data_off + h.data_len) as usize).min(bch.len());
    let mut out = Vec::with_capacity(bch.len() + blob.len());
    out.extend_from_slice(&bch[..insert_at]);
    out.extend_from_slice(&blob);
    out.extend_from_slice(&bch[insert_at..]);
    // header: the data length grows, the sections behind it move (u32 fields)
    let bump = |out: &mut Vec<u8>, k: u64| -> PR<()> {
        let v = u32_at(out, 8 + 4 * k)? as u64 + added;
        put_u32(out, 8 + 4 * k, u32::try_from(v).map_err(|_| exc("error", "argument out of range"))?)
    };
    bump(&mut out, 9)?;
    bump(&mut out, 4)?;
    bump(&mut out, 5)?;
    let u32v = |v: u64| u32::try_from(v).map_err(|_| exc("error", "argument out of range"));
    put_u32(&mut out, d.vbo_word, u32v(new_vbo_off)?)?;
    put_u32(&mut out, d.ibo_word, u32v(new_ibo_off)?)?;
    put_u32(&mut out, d.count_word, u32v(indices.len() as u64)?)?;
    if use16 && ibo_rel.1 != 7 {
        let e = ibo_rel.0 + added;
        let v = u32_at(&out, e)?;
        put_u32(&mut out, e, (v & !(0xF << 25)) | (7 << 25))?;
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------- model_import

type Corner = (i64, i64, i64);

pub struct ObjData {
    pub verts: Vec<[f64; 3]>,
    pub uvs: Vec<[f64; 2]>,
    pub normals: Vec<[f64; 3]>,
    pub tris: Vec<[Corner; 3]>,
}

fn pfloat(t: &str) -> PR<f64> {
    py_float(t).ok_or_else(|| value_err(format!("could not convert string to float: {}", pyrepr::str_repr(t))))
}

fn pint(t: &str) -> PR<i64> {
    py_int(t).ok_or_else(|| value_err(format!("invalid literal for int() with base 10: {}", pyrepr::str_repr(t))))
}

/// `Path.read_text(encoding="utf-8", errors="replace")` with universal newlines.
fn read_text(p: &Path) -> PR<String> {
    let b = std::fs::read(p).map_err(|e| PErr::Exc(os_err(&e, p)))?;
    Ok(String::from_utf8_lossy(&b).replace("\r\n", "\n").replace('\r', "\n"))
}

fn os_err(e: &std::io::Error, p: &Path) -> String {
    let m = crate::level_tools::os_error(e, p);
    let class = if m.starts_with("[Errno 2]") { "FileNotFoundError" } else if m.starts_with("[Errno 13]") { "PermissionError" } else { "OSError" };
    format!("{class}: {m}")
}

/// `read_obj(path, group)`
pub fn read_obj(text: &str, group: Option<&str>) -> PR<ObjData> {
    let mut o = ObjData { verts: vec![], uvs: vec![], normals: vec![], tris: vec![] };
    let mut current = String::new();
    for line in py_splitlines(text) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        match parts[0] {
            "v" if parts.len() >= 4 => o.verts.push([pfloat(parts[1])?, pfloat(parts[2])?, pfloat(parts[3])?]),
            "vt" if parts.len() >= 3 => o.uvs.push([pfloat(parts[1])?, pfloat(parts[2])?]),
            "vn" if parts.len() >= 4 => o.normals.push([pfloat(parts[1])?, pfloat(parts[2])?, pfloat(parts[3])?]),
            "o" | "g" if parts.len() >= 2 => current = parts[1].to_string(),
            "f" if parts.len() >= 4 && group.is_none_or(|g| g == current) => {
                let mut corners = vec![];
                for tok in &parts[1..] {
                    let f: Vec<&str> = tok.split('/').collect();
                    let idx = |text: &str, count: usize| -> PR<i64> {
                        if text.is_empty() {
                            return Ok(-1);
                        }
                        let i = pint(text)?;
                        Ok(if i > 0 { i - 1 } else { count as i64 + i })
                    };
                    corners.push((idx(f[0], o.verts.len())?, idx(f.get(1).copied().unwrap_or(""), o.uvs.len())?, idx(f.get(2).copied().unwrap_or(""), o.normals.len())?));
                }
                for k in 1..corners.len() - 1 {
                    o.tris.push([corners[0], corners[k], corners[k + 1]]);
                }
            }
            _ => {}
        }
    }
    Ok(o)
}

/// Python `round(v)` to an int, clamped to `lo..=hi`.
fn round_clamp(v: f64, lo: i64, hi: i64) -> PR<i64> {
    if v.is_nan() {
        return Err(value_err("cannot convert float NaN to integer"));
    }
    if v.is_infinite() {
        return Err(exc("OverflowError", "cannot convert float infinity to integer"));
    }
    Ok((v.round_ties_even().clamp(lo as f64, hi as f64)) as i64)
}

/// `encode`: one attribute into a vertex record (floats, or scaled shorts / bytes).
fn encode(rec: &mut [u8], a: &LayoutAttr, values: &[f64]) -> PR<()> {
    let scale = if a.scale == 0.0 { 1.0 } else { a.scale };
    let off = a.offset;
    for e in 0..a.elements {
        let v = values.get(e as usize).copied().unwrap_or(0.0);
        match a.format {
            3 => put_f32(rec, off + 4 * e, v)?,
            2 => {
                let o = off + 2 * e;
                let x = round_clamp(v / scale, -32768, 32767)? as i16;
                if o + 2 > rec.len() as u64 {
                    return Err(exc("error", format!("pack_into requires a buffer of at least {} bytes for packing 2 bytes at offset {o} (actual buffer size is {})", o + 2, rec.len())));
                }
                rec[o as usize..o as usize + 2].copy_from_slice(&x.to_le_bytes());
            }
            f => {
                let o = (off + e) as usize;
                let x = if f == 1 { round_clamp(v / scale, 0, 255)? as u8 } else { round_clamp(v / scale, -128, 127)? as i8 as u8 };
                if o >= rec.len() {
                    return Err(if f == 1 { exc("IndexError", "bytearray index out of range") } else { exc("error", format!("pack_into requires a buffer of at least {} bytes for packing 1 bytes at offset {o} (actual buffer size is {})", o + 1, rec.len())) });
                }
                rec[o] = x;
            }
        }
    }
    Ok(())
}

/// What `import_obj` reports.
#[derive(Clone, Debug)]
pub struct ImportInfo {
    pub vertices: usize,
    pub triangles: usize,
    pub stride: u64,
    pub uv: bool,
    pub normals: bool,
    pub draw_group: Option<(i64, String)>,
}

impl ImportInfo {
    /// the dict's Python repr
    pub fn repr(&self) -> String {
        let b = |v: bool| if v { "True" } else { "False" };
        let mut s = format!("{{'vertices': {}, 'triangles': {}, 'stride': {}, 'uv': {}, 'normals': {}", self.vertices, self.triangles, self.stride, b(self.uv), b(self.normals));
        if let Some((d, g)) = &self.draw_group {
            s += &format!(", 'draw': {d}, 'group': {}", pyrepr::str_repr(g));
        }
        s + "}"
    }
}

pub fn import_obj(bch: &[u8], draw: i64, obj: &ObjData, key: Option<String>, maps: &Maps) -> PR<(Vec<u8>, ImportInfo)> {
    if obj.verts.is_empty() || obj.tris.is_empty() {
        return Err(value_err("the OBJ has no vertices or faces"));
    }
    let meshes = draw_meshes(bch, key, maps, "import", false)?;
    let mesh = py_get(&meshes, draw)?;
    let stride = mesh.stride;
    let rec_at = |i: u64| {
        let a = ((mesh.vbo_abs + i * stride) as usize).min(bch.len());
        let b = ((mesh.vbo_abs + (i + 1) * stride) as usize).min(bch.len());
        &bch[a..b.max(a)]
    };
    let mut layout: HashMap<u64, &LayoutAttr> = HashMap::new();
    for a in &mesh.layout {
        layout.insert(a.name, a);
    }
    let mut table: HashMap<Corner, u32> = HashMap::new();
    let mut out = Vec::new();
    let mut indices = Vec::new();
    for tri in &obj.tris {
        for corner in tri {
            if let Some(&k) = table.get(corner) {
                indices.push(k);
                continue;
            }
            let [x, y, z] = *py_get(&obj.verts, corner.0)?;
            let (mut best, mut best_d) = (0usize, 1e30f64);
            for (j, &[ox, oy, oz]) in mesh.positions.iter().enumerate() {
                let sq = |v: f64| crate::bch::py_pow(v, 2.0); // Python `** 2`: the C runtime pow
                let d = sq(ox - x) + sq(oy - y) + sq(oz - z);
                if d < best_d {
                    best = j;
                    best_d = d;
                }
            }
            if best as u64 >= mesh.vertex_count {
                return Err(idx_err());
            }
            let mut rec = rec_at(best as u64).to_vec();
            put_3f(&mut rec, 0, [x, y, z])?;
            if corner.1 >= 0
                && let Some(a) = layout.get(&4) {
                    encode(&mut rec, a, py_get(&obj.uvs, corner.1)?)?;
                }
            if corner.2 >= 0
                && let Some(nl) = layout.get(&1) {
                    let nv = *py_get(&obj.normals, corner.2)?;
                    // signed-byte normals store a unit vector as n * 127
                    let vals: Vec<f64> = if nl.format == 0 && nl.scale == 1.0 { nv.iter().map(|c| c * 127.0).collect() } else { nv.to_vec() };
                    encode(&mut rec, nl, &vals)?;
                }
            let k = table.len() as u32;
            table.insert(*corner, k);
            out.extend_from_slice(&rec);
            indices.push(k);
        }
    }
    if table.len() > 65535 {
        return Err(value_err("a draw can address at most 65,535 vertices (16-bit indices)"));
    }
    let info = ImportInfo {
        vertices: table.len(),
        triangles: obj.tris.len(),
        stride,
        uv: layout.contains_key(&4) && !obj.uvs.is_empty(),
        normals: layout.contains_key(&1) && !obj.normals.is_empty(),
        draw_group: None,
    };
    Ok((grow_draw(bch, draw, &out, &indices)?, info))
}

/// `groups(obj)`: the `o` / `g` names in order.
pub fn obj_groups(text: &str) -> Vec<String> {
    let mut names: Vec<String> = vec![];
    for line in py_splitlines(text) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 2 && (parts[0] == "o" || parts[0] == "g") && !names.iter().any(|n| n == parts[1]) {
            names.push(parts[1].to_string());
        }
    }
    names
}

/// `re.match(r"(?:draw)?(\d+)", name)`
fn draw_number(name: &str) -> Option<i64> {
    let digits = |s: &str| -> Option<i64> {
        let d: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
        if d.is_empty() { None } else { d.parse().ok() }
    };
    name.strip_prefix("draw").and_then(digits).or_else(|| digits(name))
}

/// `import_scene`: every `o draw<N>` / `o <N>_name` group replaces draw N.
pub fn import_scene(bch: &[u8], text: &str, key: Option<String>, maps: &Maps) -> PR<(Vec<u8>, Vec<ImportInfo>)> {
    let mut out = bch.to_vec();
    let mut infos = vec![];
    for name in obj_groups(text) {
        let Some(n) = draw_number(&name) else { continue };
        let obj = read_obj(text, Some(&name))?;
        let (o, mut info) = import_obj(&out, n, &obj, key.clone(), maps)?;
        out = o;
        info.draw_group = Some((n, name));
        infos.push(info);
    }
    if infos.is_empty() {
        return Err(value_err("no object group named draw<N> / <N>_name in the OBJ"));
    }
    Ok((out, infos))
}

fn path_arg(root: &Path, text: &str) -> (String, PathBuf) {
    (pstr(Path::new(text)), abs(root, text))
}

fn read_bytes(p: &Path) -> PR<Vec<u8>> {
    std::fs::read(p).map_err(|e| PErr::Exc(os_err(&e, p)))
}

fn write_bytes(p: &Path, data: &[u8]) -> PR<()> {
    std::fs::write(p, data).map_err(|e| PErr::Exc(os_err(&e, p)))
}

/// `python -m tools.model_import BCH OBJ [--draw N] --out OUT`
pub fn cmd_model_import(root: &Path, args: &[String]) -> R<String> {
    let a = Args::parse(args, &[("--draw", 1), ("--out", 1)], &[])?;
    let mut missing: Vec<&str> = ["bch", "obj"].into_iter().skip(a.pos.len().min(2)).collect();
    if a.opt("--out").is_none() {
        missing.push("--out");
    }
    if !missing.is_empty() {
        return Err(Exit::Usage(format!("the following arguments are required: {}", missing.join(", "))));
    }
    if a.pos.len() > 2 {
        return Err(Exit::Usage(format!("unrecognized arguments: {}", a.pos[2..].join(" "))));
    }
    let draw = a.int("--draw")?;
    let (_, bch_path) = path_arg(root, &a.pos[0]);
    let (_, obj_path) = path_arg(root, &a.pos[1]);
    let (out_text, out_path) = path_arg(root, a.opt("--out").unwrap());
    let run = || -> PR<String> {
        let bch = read_bytes(&bch_path)?;
        let key = source_key(root, &bch_path);
        let maps = load_skin_map(root);
        let text = read_text(&obj_path)?;
        let (data, info) = match draw {
            None => {
                let (d, infos) = import_scene(&bch, &text, key, &maps)?;
                (d, format!("[{}]", infos.iter().map(|i| i.repr()).collect::<Vec<_>>().join(", ")))
            }
            Some(n) => {
                let obj = read_obj(&text, None)?;
                let (d, i) = import_obj(&bch, n, &obj, key, &maps)?;
                (d, i.repr())
            }
        };
        write_bytes(&out_path, &data)?;
        Ok(format!("wrote {out_text} ({} bytes): {info}\n", group3(data.len())))
    };
    run().map_err(Exit::from)
}

fn group3(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

// ---------------------------------------------------------------------------------------------- model_patch

/// `obj_positions`: every `v ` line.
pub fn obj_positions(text: &str) -> PR<Vec<[f64; 3]>> {
    let mut out = vec![];
    for line in py_splitlines(text) {
        if line.starts_with("v ") {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 4 {
                out.push([pfloat(parts[1])?, pfloat(parts[2])?, pfloat(parts[3])?]);
            }
        }
    }
    Ok(out)
}

/// `obj_indices`: one triangle list per `o` / `g` group, indices relative to the group's first vertex.
pub fn obj_indices(text: &str) -> PR<Vec<Vec<i64>>> {
    let mut groups: Vec<Vec<i64>> = vec![];
    let mut current: Option<usize> = None;
    let (mut v_count, mut v_start) = (0i64, 0i64);
    for line in py_splitlines(text) {
        if line.starts_with("v ") {
            v_count += 1;
        } else if line.starts_with("o ") || line.starts_with("g ") {
            groups.push(vec![]);
            current = Some(groups.len() - 1);
            v_start = v_count;
        } else if line.starts_with("f ") {
            let g = match current {
                Some(g) => g,
                None => {
                    groups.push(vec![]);
                    v_start = 0;
                    current = Some(groups.len() - 1);
                    groups.len() - 1
                }
            };
            let mut idx = vec![];
            for token in line.split_whitespace().skip(1) {
                let first = token.split('/').next().unwrap_or("");
                if first.is_empty() {
                    continue;
                }
                let i = pint(first)?;
                idx.push(if i > 0 { i - 1 - v_start } else { v_count + i - v_start });
            }
            for k in 1..idx.len().saturating_sub(1) {
                groups[g].extend([idx[0], idx[k], idx[k + 1]]);
            }
        }
    }
    Ok(groups)
}

/// `(round(c, 4) for every position, indices)`; None when a NaN makes the key unequal to every other one.
fn geometry_key(m: &Mesh) -> Option<(Vec<u64>, Vec<u32>)> {
    let mut nan = false;
    let pos = m
        .positions
        .iter()
        .flatten()
        .map(|&c| {
            nan |= c.is_nan();
            let r = py_round(c, 4);
            if r == 0.0 { 0 } else { r.to_bits() }
        })
        .collect();
    if nan { None } else { Some((pos, m.indices.clone())) }
}

/// Meshes grouped by geometry key, in first-seen order.
fn geometry_groups(meshes: &[Mesh]) -> Vec<Vec<usize>> {
    let mut seen: HashMap<(Vec<u64>, Vec<u32>), usize> = HashMap::new();
    let mut groups: Vec<Vec<usize>> = vec![];
    for (i, m) in meshes.iter().enumerate() {
        match geometry_key(m) {
            Some(k) => match seen.get(&k) {
                Some(&g) => groups[g].push(i),
                None => {
                    seen.insert(k, groups.len());
                    groups.push(vec![i]);
                }
            },
            None => groups.push(vec![i]),
        }
    }
    groups
}

/// `unplace`: model-space point -> bone-local point (inverse of the row-vector bone matrix).
pub fn unplace(m: &[f64], p: [f64; 3]) -> PR<[f64; 3]> {
    let (a, b, c, d, e, f, g, h, i) = (m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7], m[8]);
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if det.abs() < 1e-12 {
        return Err(value_err("bone matrix is not invertible"));
    }
    let inv = [
        (e * i - f * h) / det,
        (c * h - b * i) / det,
        (b * f - c * e) / det,
        (f * g - d * i) / det,
        (a * i - c * g) / det,
        (c * d - a * f) / det,
        (d * h - e * g) / det,
        (b * g - a * h) / det,
        (a * e - b * d) / det,
    ];
    let (x, y, z) = (p[0] - m[9], p[1] - m[10], p[2] - m[11]);
    Ok([x * inv[0] + y * inv[3] + z * inv[6], x * inv[1] + y * inv[4] + z * inv[7], x * inv[2] + y * inv[5] + z * inv[8]])
}

/// `apply_positions`: edited model-space positions back into the BCH (same size). Returns (bytes, vertices, meshes).
pub fn apply_positions(bch: &[u8], positions: &[[f64; 3]], key: Option<String>, maps: &Maps) -> PR<(Vec<u8>, usize, usize)> {
    let meshes = draw_meshes(bch, key, maps, "patched", false)?;
    let groups = geometry_groups(&meshes);
    let total: usize = groups.iter().map(|g| meshes[g[0]].positions.len()).sum();
    if total != positions.len() {
        return Err(value_err(format!("vertex count mismatch: BCH has {total}, OBJ has {}", positions.len())));
    }
    let mut out = bch.to_vec();
    let mut cursor = 0;
    let mut patched = 0usize;
    for group in &groups {
        let source = &meshes[group[0]].positions;
        let count = source.len();
        let block = &positions[cursor..cursor + count];
        cursor += count;
        for &mi in group {
            let mesh = &meshes[mi];
            if mesh.vbo_abs == 0 || mesh.stride < 12 {
                return Err(value_err("model has no writable VBO metadata"));
            }
            for (i, &[x, y, z]) in block.iter().enumerate() {
                let [ox, oy, oz] = source[i];
                patched += 1;
                if x == ox && y == oy && z == oz {
                    continue;
                }
                let [mx, my, mz] = mesh.positions[i];
                let mut target = [mx + (x - ox), my + (y - oy), mz + (z - oz)];
                if let Some(pl) = &mesh.placement {
                    target = unplace(&pl[i], target)?;
                }
                let off = mesh.vbo_abs + i as u64 * mesh.stride;
                if off + 12 > out.len() as u64 {
                    return Err(value_err(format!("vertex {patched} lies outside the BCH")));
                }
                put_3f(&mut out, off, target)?;
            }
        }
    }
    Ok((out, patched, meshes.len()))
}

/// `apply_indices`: one triangle list per unique mesh (same index counts). Returns (bytes, indices, meshes).
pub fn apply_indices(bch: &[u8], groups_in: &[Vec<i64>], key: Option<String>, maps: &Maps) -> PR<(Vec<u8>, usize, usize)> {
    let meshes = draw_meshes(bch, key, maps, "patched", false)?;
    let groups = geometry_groups(&meshes);
    if groups_in.len() != groups.len() {
        return Err(value_err(format!("mesh count mismatch: BCH has {} unique meshes, OBJ has {}", groups.len(), groups_in.len())));
    }
    let mut out = bch.to_vec();
    let mut patched = 0usize;
    for (group, block) in groups.iter().zip(groups_in) {
        let source = &meshes[group[0]];
        if block.len() != source.indices.len() {
            return Err(value_err(format!("index count mismatch for {}: BCH {}, OBJ {}", source.name, source.indices.len(), block.len())));
        }
        for &mi in group {
            let mesh = &meshes[mi];
            if mesh.ibo_abs == 0 {
                return Err(value_err("model has no writable IBO metadata"));
            }
            let size = mesh.index_size;
            let limit = if size == 1 { 255 } else { 65535 };
            for (i, &value) in block.iter().enumerate() {
                if value < 0 || value > limit {
                    return Err(value_err(format!("index {value} does not fit in {} bits", size * 8)));
                }
                let off = (mesh.ibo_abs + i as u64 * size) as usize;
                if off + size as usize > out.len() {
                    return Err(value_err("index lies outside the BCH"));
                }
                if size == 1 {
                    out[off] = value as u8;
                } else {
                    out[off..off + 2].copy_from_slice(&(value as u16).to_le_bytes());
                }
                patched += 1;
            }
        }
    }
    Ok((out, patched, meshes.len()))
}

/// `python tools/model_patch.py BCH [OBJ] [--out OUT] [--dump-json J] [--indices]`
pub fn cmd_model_patch(root: &Path, args: &[String]) -> R<String> {
    let a = Args::parse(args, &[("--out", 1), ("--dump-json", 1)], &["--indices"])?;
    if a.pos.is_empty() {
        return Err(Exit::Usage("the following arguments are required: bch".into()));
    }
    if a.pos.len() > 2 {
        return Err(Exit::Usage(format!("unrecognized arguments: {}", a.pos[2..].join(" "))));
    }
    let (_, bch_path) = path_arg(root, &a.pos[0]);
    let run = || -> PR<String> {
        let raw = read_bytes(&bch_path)?;
        let key = source_key(root, &bch_path);
        if let Some(dj) = a.opt("--dump-json") {
            let (dj_text, dj_path) = path_arg(root, dj);
            let maps = load_maps(root);
            let stem = bch_path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            header(&raw)?;
            let p = BchParser::new(&raw, key).map_err(value_err)?;
            let meshes = p.parse_model(&stem, &maps).map_err(|e| exc("Error", e))?.map(|m| m.meshes).unwrap_or_default();
            let mut n = 0;
            let data: Vec<Py> = meshes
                .iter()
                .map(|m| {
                    n += m.positions.len();
                    let mut d = Py::dict();
                    d.set("mesh", m.name.as_str())
                        .set("vbo_abs", m.vbo_abs)
                        .set("stride", m.stride)
                        .set("positions", Py::List(m.positions.iter().map(|p| Py::List(p.iter().map(|&c| Py::Float(c)).collect())).collect()));
                    d
                })
                .collect();
            write_text(&dj_path, &json::dumps_with_indent(&Py::List(data), 2)).map_err(|e| match e {
                Exit::Err(m) => PErr::Exc(m),
                _ => exc("OSError", "write failed"),
            })?;
            return Ok(format!("Wrote {dj_text} ({n} vertices)\n"));
        }
        let (Some(obj), Some(out)) = (a.pos.get(1), a.opt("--out")) else {
            return Err(PErr::Sys("\u{0}usage".into()));
        };
        let (_, obj_path) = path_arg(root, obj);
        let (out_text, out_path) = path_arg(root, out);
        let maps = load_skin_map(root);
        let text = read_text(&obj_path)?;
        let (patched, detail) = if a.flag("--indices") {
            let (p, n, m) = apply_indices(&raw, &obj_indices(&text)?, key, &maps)?;
            (p, format!("{n} indices in {m} meshes"))
        } else {
            let (p, n, m) = apply_positions(&raw, &obj_positions(&text)?, key, &maps)?;
            (p, format!("{n} vertices in {m} meshes"))
        };
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| PErr::Exc(os_err(&e, parent)))?;
        }
        write_bytes(&out_path, &patched)?;
        Ok(format!("Wrote {out_text}: {detail} (same size)\n"))
    };
    match run() {
        Err(PErr::Sys(m)) if m == "\u{0}usage" => Err(Exit::Usage("OBJ and --out are required unless --dump-json is used".into())),
        r => r.map_err(Exit::from),
    }
}

// ---------------------------------------------------------------------------------------------- bch_texture_patch

/// One embedded texture (`texture_infos` entry).
#[derive(Clone, Debug)]
pub struct TexEntry {
    pub name: String,
    pub width: u64,
    pub height: u64,
    pub stored_width: u64,
    pub stored_height: u64,
    pub fmt: u32,
    pub format: Fmt,
    pub addr: u64,
    pub offset: u64,
    pub base_size: u64,
    pub available: u64,
    pub mip_levels: u64,
}

impl TexEntry {
    pub fn to_py(&self) -> Py {
        let mut d = Py::dict();
        d.set("name", self.name.as_str())
            .set("width", self.width)
            .set("height", self.height)
            .set("stored_width", self.stored_width)
            .set("stored_height", self.stored_height)
            .set("fmt", self.fmt)
            .set("format_name", self.format.name())
            .set("addr", self.addr)
            .set("offset", self.offset)
            .set("base_size", self.base_size)
            .set("available", self.available)
            .set("mip_levels", self.mip_levels);
        d
    }
}

fn get_string(b: &[u8], h: &Hdr, offset: u32) -> String {
    let offset = offset as u64;
    if offset >= h.str_len {
        return String::new();
    }
    let a = (h.str_off + offset) as usize;
    let end = if a < b.len() { b[a..].iter().position(|&c| c == 0).map(|p| a + p) } else { None };
    let end = end.unwrap_or((h.str_off + h.str_len) as usize);
    let (lo, hi) = (a.min(b.len()), end.min(b.len()));
    crate::pack::ascii_replace(&b[lo..hi.max(lo)])
}

fn p2(n: u64) -> u64 {
    let bits = 64 - (n.saturating_sub(1)).leading_zeros() as u64;
    (1u64 << bits).max(8)
}

pub fn texture_infos(data: &[u8]) -> PR<Vec<TexEntry>> {
    let h = header(data)?;
    let len = data.len() as u64;
    let tree = u32_at(data, h.hdr_off + 36)? as u64;
    let count = u32_at(data, h.hdr_off + 40)? as u64;
    if count == 0 || tree == 0 || h.hdr_off + tree + count * 4 > len {
        return Ok(vec![]);
    }
    let mut out: Vec<TexEntry> = vec![];
    for k in 0..count {
        let ptr = u32_at(data, h.hdr_off + tree + 4 * k)? as u64;
        if h.hdr_off + ptr + 32 > len {
            continue;
        }
        let words: Vec<u32> = (0..8).map(|j| u32_at(data, h.hdr_off + ptr + 4 * j)).collect::<PR<_>>()?;
        let mut name = get_string(data, &h, words[7]);
        if name.is_empty() {
            name = format!("texture_{}", out.len());
        }
        let cmd = words[0] as u64;
        if h.cmd_off + cmd + 4 > len {
            continue;
        }
        let dim = u32_at(data, h.cmd_off + cmd)?;
        let (width, height) = (((dim >> 16) & 0xFFFF) as u64, (dim & 0xFFFF) as u64);
        if !(0 < width && width <= 2048 && 0 < height && height <= 2048) {
            continue;
        }
        let mut fmt = words[6] & 0xFF;
        let mut addr = 0u64;
        if h.cmd_off + cmd + 40 > len {
            return Err(exc("error", format!("unpack_from requires a buffer of at least {} bytes for unpacking 40 bytes at offset {} (actual buffer size is {len})", h.cmd_off + cmd + 40, h.cmd_off + cmd)));
        }
        let block: Vec<u32> = (0..10).map(|j| u32_at(data, h.cmd_off + cmd + 4 * j)).collect::<PR<_>>()?;
        for (i, &cw) in block.iter().enumerate() {
            let reg = cw & 0xFFFF;
            if matches!(reg, 0x8E | 0x9E | 0xA6) && i > 0 {
                fmt = block[i - 1];
            } else if matches!(reg, 0x85 | 0x95 | 0x9D) && i > 0 {
                addr = block[i - 1] as u64;
            }
        }
        let Some(format) = Fmt::from_pica(fmt) else { continue };
        let (sw, sh) = (p2(width), p2(height));
        out.push(TexEntry {
            name,
            width,
            height,
            stored_width: sw,
            stored_height: sh,
            fmt,
            format,
            addr,
            offset: h.data_off + addr,
            base_size: sw * sh * format.bpp() as u64 / 8,
            available: 0,
            mip_levels: 1,
        });
    }
    // available space = distance to the next texture payload
    let mut order: Vec<usize> = (0..out.len()).collect();
    order.sort_by_key(|&i| out[i].addr);
    for (k, &i) in order.iter().enumerate() {
        let end = match order.get(k + 1) {
            Some(&j) => h.data_off + out[j].addr,
            None => h.data_off + h.data_len,
        };
        out[i].available = end.saturating_sub(out[i].offset);
        out[i].mip_levels = mip_levels(&out[i]);
    }
    Ok(out)
}

fn mip_levels(t: &TexEntry) -> u64 {
    let bpp = t.format.bpp() as i64;
    let mut remaining = t.available as i64 - t.base_size as i64;
    if remaining <= 0 {
        return 1;
    }
    let (mut w, mut h) = (t.stored_width as i64, t.stored_height as i64);
    let mut levels = 1;
    while remaining > 0 && (w > 8 || h > 8) {
        w = (w / 2).max(8);
        h = (h / 2).max(8);
        let size = w * h * bpp / 8;
        if size > remaining {
            break;
        }
        remaining -= size;
        levels += 1;
    }
    levels
}

/// The warnings `encode_for_info` adds (they depend only on the texture).
pub fn encode_warnings(t: &TexEntry) -> Vec<String> {
    let mut w = vec![];
    let name = t.format.name();
    match t.format {
        Fmt::Etc1 | Fmt::Etc1A4 => w.push(format!("{name} is lossy; the replacement is re-encoded at 4 bits per pixel")),
        Fmt::L4 | Fmt::A4 | Fmt::La4 | Fmt::Rgba4 | Fmt::Rgba5551 | Fmt::Rgb565 => w.push(format!("{name} stores fewer bits than the PNG; colours are quantised")),
        _ => {}
    }
    if t.mip_levels > 1 {
        w.push(format!(
            "{} mip levels share this payload; only the base level is replaced and the retail mip chain stays (distant views may show the old image)",
            t.mip_levels
        ));
    }
    w
}

/// `encode_for_info`: RGBA (w x h) to the texture's PICA format, padded to the stored size.
pub fn encode_for_info(t: &TexEntry, w: usize, h: usize, rgba: &[u8]) -> PR<Vec<u8>> {
    let (sw, sh) = (t.stored_width as usize, t.stored_height as usize);
    let (pw, ph) = if w < sw || h < sh { (sw.max(w), sh.max(h)) } else { (w, h) };
    let mut px = vec![0u8; pw * ph * 4];
    for y in 0..h {
        px[y * pw * 4..y * pw * 4 + w * 4].copy_from_slice(&rgba[y * w * 4..(y + 1) * w * 4]);
    }
    match t.format {
        Fmt::Etc1 | Fmt::Etc1A4 => Ok(crate::texture_write::encode_etc1(&px, pw, ph, t.format == Fmt::Etc1A4)),
        f => crate::texture_write::encode_tiled(&px, pw, ph, sw, sh, f).map_err(value_err),
    }
}

/// `Image.open(png).convert("RGBA")`
pub fn open_png(p: &Path) -> PR<(usize, usize, Vec<u8>)> {
    let data = read_bytes(p)?;
    crate::texture_write::read_png_rgba_bytes(&data, &pstr(p))
        .map_err(|_| exc("UnidentifiedImageError", format!("cannot identify image file {}", pyrepr::str_repr(&pstr(p)))))
}

/// `replace_texture(data, texture, png, allow_resize)` (SystemExit for the refusals, as Python).
pub fn replace_texture(data: &[u8], texture: &str, png: &Path, allow_resize: bool) -> PR<Vec<u8>> {
    let infos = texture_infos(data)?;
    let Some(info) = infos.iter().find(|t| t.name.to_lowercase() == texture.to_lowercase()) else {
        let names: Vec<&str> = infos.iter().map(|t| t.name.as_str()).collect();
        return Err(PErr::Sys(format!("texture {} not found; available: {}", pyrepr::str_repr(texture), names.join(", "))));
    };
    let (mut w, mut h, mut px) = open_png(png)?;
    if (w as u64, h as u64) != (info.width, info.height) {
        if !allow_resize {
            let fname = png.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            return Err(PErr::Sys(format!(
                "{fname} is {w}x{h} but {texture} is {}x{}; export the texture, keep its size, or pass --resize to scale it (nearest-neighbour is safer for pixel art)",
                info.width, info.height
            )));
        }
        let im = crate::pil::resize_lanczos(&crate::pil::Img::rgba(w, h, px), info.width as usize, info.height as usize);
        (w, h, px) = (im.w, im.h, im.px);
    }
    let encoded = encode_for_info(info, w, h, &px)?;
    if encoded.len() as u64 > info.available {
        return Err(PErr::Sys(format!("encoded base level is {} bytes but only {} bytes are available before the next texture", encoded.len(), info.available)));
    }
    // bytearray slice assignment (it would grow at the end of the file)
    let mut out = data.to_vec();
    let a = (info.offset as usize).min(out.len());
    let b = (info.offset as usize + encoded.len()).min(out.len());
    out.splice(a..b, encoded);
    Ok(out)
}

/// `python tools/bch_texture_patch.py --bch B (--list | --texture T --png P [--out O] [--resize])`
pub fn cmd_bch_texture_patch(root: &Path, args: &[String]) -> R<String> {
    let a = Args::parse(args, &[("--bch", 1), ("--texture", 1), ("--png", 1), ("--out", 1)], &["--list", "--resize"])?;
    if !a.pos.is_empty() {
        return Err(Exit::Usage(format!("unrecognized arguments: {}", a.pos.join(" "))));
    }
    let bch = a.opt("--bch").map(|t| path_arg(root, t));
    if a.flag("--list") {
        let Some((_, bp)) = bch else { return Err(Exit::Usage("--list requires --bch".into())) };
        let data = read_bytes(&bp)?;
        let mut s = String::new();
        for t in texture_infos(&data)? {
            s += &format!("{:<32} {:>4}x{:<4} {:<8} offset=0x{:X} base={} available={}\n", t.name, t.width, t.height, t.format.name(), t.offset, t.base_size, t.available);
        }
        return Ok(s);
    }
    let (Some((bch_text, bp)), Some(texture), Some(png)) = (bch, a.opt("--texture"), a.opt("--png")) else {
        return Err(Exit::Usage("--bch, --texture and --png are required unless --list is used".into()));
    };
    let (_, png_path) = path_arg(root, png);
    let data = read_bytes(&bp)?;
    let infos = texture_infos(&data)?;
    let Some(info) = infos.iter().find(|t| t.name.to_lowercase() == texture.to_lowercase()) else {
        return Err(Exit::Usage(format!("texture {} not found; run --list", pyrepr::str_repr(texture))));
    };
    let (w, h, _) = open_png(&png_path)?;
    if (w as u64, h as u64) != (info.width, info.height) && !a.flag("--resize") {
        let fname = png_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        return Err(Exit::Usage(format!("{fname} is {w}x{h} but the texture is {}x{} (pass --resize to scale)", info.width, info.height)));
    }
    let out = replace_texture(&data, texture, &png_path, a.flag("--resize"))?;
    let (dest_text, dest) = match a.opt("--out") {
        Some(o) => path_arg(root, o),
        None => {
            let p = Path::new(&bch_text).with_extension("patched.bch");
            (pstr(&p), abs(root, &p.to_string_lossy()))
        }
    };
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| Exit::Err(os_err(&e, parent)))?;
    }
    write_bytes(&dest, &out)?;
    let mut s = format!("wrote {dest_text} ({} bytes, unchanged={}, {})\n", out.len(), if out.len() == data.len() { "True" } else { "False" }, info.format.name());
    for w in encode_warnings(info) {
        s += &format!("  warning: {w}\n");
    }
    Ok(s)
}
