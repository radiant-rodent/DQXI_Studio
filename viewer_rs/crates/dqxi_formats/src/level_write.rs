//! Level writers used by the Level Editor's Save to mod (RP3d part 1): collision shapes (`tools/rcb_tool.py`:
//! translate / drop / add mesh / add box, `collision_gen.base_rcb`), encounter groups (`encounters.apply_overrides`)
//! and the 2D writers of `tools/map2d.py` (`apply_level2d`, `apply_dmap`, `add_chips`, `apply_chp`).

use crate::paths::Shown;
use std::path::Path;

use crate::bxon::py_int16;
use crate::json::Py;
use crate::level_records::Level;
use crate::text::py_int;

type R<T> = Result<T, String>;

fn u16_at(d: &[u8], o: usize) -> R<u16> {
    d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or_else(|| format!("unpack_from requires a buffer of at least {} bytes", o + 2))
}
fn u32_at(d: &[u8], o: usize) -> R<u32> {
    d.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| format!("unpack_from requires a buffer of at least {} bytes", o + 4))
}
fn f32_at(d: &[u8], o: usize) -> R<f32> {
    Ok(f32::from_bits(u32_at(d, o)?))
}
fn put_u16(d: &mut [u8], o: usize, v: u16) {
    d[o..o + 2].copy_from_slice(&v.to_le_bytes());
}
fn put_u32(d: &mut [u8], o: usize, v: u32) {
    d[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_f32(d: &mut [u8], o: usize, v: f64) {
    d[o..o + 4].copy_from_slice(&(v as f32).to_le_bytes());
}

// ---------------------------------------------------------------------------------------------- collision (rcb)

fn read_level_map_bytes(root: &Path) -> Option<Vec<u8>> {
    let mod_pack = root.join("mod").join("romfs").join("syscmn.pack");
    if mod_pack.is_file()
        && let Ok(bytes) = std::fs::read(&mod_pack)
        && let Ok(pk) = crate::pack::Pack::parse(&bytes)
        && let Some(e) = pk.entries.iter().find(|e| e.name == "level_map.bxon")
    {
        return Some(pk.data(e).to_vec());
    }
    std::fs::read(root.join("game_data").join("packs").join("syscmn").join("level_map.bxon")).ok()
}

pub(crate) fn level_map_row_name(lm: &[u8], row: usize) -> Option<String> {
    let b = 0x2C + row * 28;
    if b + 4 > lm.len() {
        return None;
    }
    let rel = u32::from_le_bytes(lm[b..b + 4].try_into().ok()?);
    let at = (b as u32).wrapping_add(rel) as usize;
    if at >= lm.len() {
        return None;
    }
    let end = (at + 32).min(lm.len());
    let sl = &lm[at..end];
    let nul = sl.iter().position(|&c| c == 0).unwrap_or(sl.len());
    let s = String::from_utf8_lossy(&sl[..nul]).into_owned();
    (!s.is_empty()).then_some(s)
}

fn bg_exists(root: &Path, bg: &str) -> bool {
    root.join("game_data").join("packs").join("3d").join("bg").join(bg).is_dir()
        || root.join("mod").join("romfs").join("3d").join("bg").join(format!("{bg}.pack")).is_file()
}

/// What `syscmn/level_map` says about rooms, the mod's table first. A row names two other levels: +0x0E the one whose 2D
/// map a level shows, +0x10 the one whose 3D room it shows (emulator, 2026-12-29: m045_002a has +0x0E only and is black in
/// 3D; with +0x10 set the game loads that room and its collision).
pub struct Rooms {
    root: std::path::PathBuf,
    lm: Vec<u8>,
    names: Vec<Option<String>>,
}

impl Rooms {
    pub fn read(root: &Path) -> Rooms {
        let lm = read_level_map_bytes(root).filter(|d| d.len() >= 0x28 && &d[..4] == b"BXON").unwrap_or_default();
        let count = if lm.is_empty() { 0 } else { u32::from_le_bytes(lm[0x20..0x24].try_into().unwrap()) as usize };
        let names = (0..count.min(lm.len() / 28)).map(|i| level_map_row_name(&lm, i)).collect();
        Rooms { root: root.to_path_buf(), lm, names }
    }

    fn row(&self, level: &str) -> Option<usize> {
        self.names.iter().position(|n| n.as_deref() == Some(level))
    }

    fn other(&self, level: &str, field: usize) -> Option<String> {
        let at = 0x2C + self.row(level)? * 28 + field;
        let row = u16::from_le_bytes([*self.lm.get(at)?, *self.lm.get(at + 1)?]) as usize;
        self.names.get(row)?.clone()
    }

    /// The level whose 3D room (model and collision) `level` shows, often itself. `None`: it has no 3D room.
    pub fn of(&self, level: &str) -> Option<String> {
        if let Some(r) = self.other(level, 0x10).filter(|r| bg_exists(&self.root, r)) {
            return Some(r);
        }
        if bg_exists(&self.root, level) {
            return Some(level.to_string());
        }
        if self.row(level).is_some() {
            return None;
        }
        // a level the table does not know (only in the editor): the `a` variant
        let a = format!("{}a", level.get(..level.len().checked_sub(1)?)?);
        bg_exists(&self.root, &a).then_some(a)
    }

    /// The level whose 2D map `level` borrows, when that one has a 3D room.
    pub fn of_2d_map(&self, level: &str) -> Option<String> {
        self.other(level, 0x0E).and_then(|d| self.of(&d))
    }
}

/// The 3D background pack a level uses; its own name when it has none.
pub fn bg_name(root: &Path, level: &str) -> String {
    Rooms::read(root).of(level).unwrap_or_else(|| level.to_string())
}

/// `collision_gen.base_rcb`: the generated collision file when present, else retail.
pub fn base_rcb(root: &Path, bg: &str, kind: &str) -> R<Vec<u8>> {
    let g = root.join("game_assets").join("maps").join(bg).join(format!("{bg}_{kind}.generated.rcb"));
    if g.is_file() {
        return std::fs::read(&g).map_err(|e| e.to_string());
    }
    let p = root.join("game_data").join("packs").join("3d").join("bg").join(bg).join(format!("{bg}_{kind}.rcb"));
    std::fs::read(&p).map_err(|e| format!("{}: {e}", p.shown()))
}

/// (header offset, vertex count) of shape `index` (`sections(d)[index]`).
fn shape(d: &[u8], index: usize) -> R<(usize, usize)> {
    let count = u32_at(d, 0x30)? as usize;
    if index >= count {
        return Err("list index out of range".into());
    }
    let o = 0x54 + 96 * index;
    let b = u32_at(d, o + 4)?;
    Ok((o, (b >> 16) as usize))
}

/// `translate_shape`: move a shape's vertices and its stored bounds.
pub fn translate_shape(data: &mut [u8], index: usize, delta: [f64; 3]) -> R<()> {
    let (header, nv) = shape(data, index)?;
    let va = u32_at(data, header + 8)? as usize;
    for k in 0..nv {
        for (axis, d) in delta.iter().enumerate() {
            let o = va + 12 * k + 4 * axis;
            let v = f32_at(data, o)? as f64 + d;
            put_f32(data, o, v);
        }
    }
    let base = header + 16;
    for first in [0, 4, 7, 14] {
        for (axis, d) in delta.iter().enumerate() {
            let o = base + 4 * (first + axis);
            let v = f32_at(data, o)? as f64 + d;
            put_f32(data, o, v);
        }
    }
    // the file header box grows so a shape moved outside the old bounds is not culled
    let mut lo = [0f64; 3];
    let mut hi = [0f64; 3];
    for i in 0..3 {
        lo[i] = f32_at(data, base + 4 * (4 + i))? as f64;
        hi[i] = f32_at(data, base + 4 * (7 + i))? as f64;
    }
    expand_header_box(data, lo, hi)
}

/// `min(box, lo)` / `max(box, hi)` into the file header AABB at 0x18.
fn expand_header_box(data: &mut [u8], lo: [f64; 3], hi: [f64; 3]) -> R<()> {
    for i in 0..3 {
        let a = f32_at(data, 0x18 + 4 * i)? as f64;
        let b = f32_at(data, 0x18 + 4 * (3 + i))? as f64;
        put_f32(data, 0x18 + 4 * i, if lo[i] < a { lo[i] } else { a });
        put_f32(data, 0x18 + 4 * (3 + i), if hi[i] > b { hi[i] } else { b });
    }
    Ok(())
}

/// `recompute_shape_bounds`: a shape's 80 culling bytes from its current vertices, and the header box.
pub fn recompute_shape_bounds(data: &mut [u8], index: usize) -> R<()> {
    let (header, nv) = shape(data, index)?;
    if nv == 0 {
        return Ok(());
    }
    let va = u32_at(data, header + 8)? as usize;
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for k in 0..nv {
        for i in 0..3 {
            let v = f32_at(data, va + 12 * k + 4 * i)? as f64;
            if v < lo[i] {
                lo[i] = v;
            }
            if v > hi[i] {
                hi[i] = v;
            }
        }
    }
    let centre: Vec<f64> = (0..3).map(|i| (lo[i] + hi[i]) / 2.0).collect();
    let half: Vec<f64> = (0..3).map(|i| (hi[i] - lo[i]) / 2.0).collect();
    let radius = crate::level_tools::py_sum(half.iter().map(|h| h * h)).powf(0.5);
    let floats: Vec<f64> = [&centre[..], &[radius], &lo[..], &hi[..], &[0.0, 0.0, 0.0, 1.0], &centre[..], &half[..]].concat();
    for (n, f) in floats.iter().enumerate() {
        put_f32(data, header + 16 + 4 * n, *f);
    }
    expand_header_box(data, lo, hi)
}

/// `apply_vertex_deltas`: per-vertex (dx, dy, dz) offsets of one shape (out-of-range / zero deltas skipped), then
/// its culling bounds are recomputed.
pub fn apply_vertex_deltas(data: &mut [u8], index: usize, deltas: &[(i64, [f64; 3])]) -> R<()> {
    let (header, nv) = shape(data, index)?;
    let va = u32_at(data, header + 8)? as usize;
    let mut touched = false;
    for (k, d) in deltas {
        if !(0..nv as i64).contains(k) || !d.iter().any(|v| v.abs() > 1e-6) {
            continue;
        }
        for (axis, dv) in d.iter().enumerate() {
            let o = va + 12 * *k as usize + 4 * axis;
            let v = f32_at(data, o)? as f64 + dv;
            put_f32(data, o, v);
        }
        touched = true;
    }
    if touched {
        recompute_shape_bounds(data, index)?;
    }
    Ok(())
}

/// `drop_shape`: triangle count 0.
pub fn drop_shape(data: &mut [u8], index: usize) -> R<()> {
    let (header, _) = shape(data, index)?;
    let v = u32_at(data, header + 4)?;
    put_u32(data, header + 4, v & 0xFFFF_0000);
    Ok(())
}

/// `add_mesh`: a new file with one more shape (header records shift by 96, the data block and string table move).
pub fn add_mesh(data: &[u8], verts: &[[f64; 3]], tris: &[[u16; 3]], name_index: u32, attribute: u16) -> R<Vec<u8>> {
    let count = u32_at(data, 0x30)? as usize;
    let names_n = u16_at(data, 0x36)? as usize;
    let table = u32_at(data, 0x48)? as usize;
    let first_data = 0x54 + 96 * count;
    let mut new_data = vec![];
    for v in verts {
        for c in v {
            new_data.extend_from_slice(&(*c as f32).to_le_bytes());
        }
    }
    let tri_off_rel = new_data.len();
    for t in tris {
        for c in t {
            new_data.extend_from_slice(&c.to_le_bytes());
        }
        new_data.extend_from_slice(&attribute.to_le_bytes());
    }
    while new_data.len() % 4 != 0 {
        new_data.push(0);
    }
    let added = 96 + new_data.len();
    let mut out = data[..0x54].to_vec();
    for i in 0..count {
        let mut rec = data[0x54 + 96 * i..0x54 + 96 * (i + 1)].to_vec();
        let (va, ia) = (u32_at(&rec, 8)?, u32_at(&rec, 12)?);
        put_u32(&mut rec, 8, va.wrapping_add(96));
        put_u32(&mut rec, 12, ia.wrapping_add(96));
        out.extend_from_slice(&rec);
    }
    let mut lo = [0f64; 3];
    let mut hi = [0f64; 3];
    for i in 0..3 {
        lo[i] = verts.iter().map(|v| v[i]).fold(f64::INFINITY, |a, b| if b < a { b } else { a });
        hi[i] = verts.iter().map(|v| v[i]).fold(f64::NEG_INFINITY, |a, b| if b > a { b } else { a });
    }
    let centre: Vec<f64> = (0..3).map(|i| (lo[i] + hi[i]) / 2.0).collect();
    let half: Vec<f64> = (0..3).map(|i| (hi[i] - lo[i]) / 2.0).collect();
    // Python 3.12 sum() is compensated (Neumaier)
    let radius = crate::level_tools::py_sum(half.iter().map(|h| h * h)).powf(0.5);
    let new_va = (table + 96) as u32;
    let mut rec = vec![];
    for v in [0xFFFF_0000 | name_index, ((verts.len() as u32) << 16) | tris.len() as u32, new_va, new_va + tri_off_rel as u32] {
        rec.extend_from_slice(&v.to_le_bytes());
    }
    let floats: Vec<f64> = [&centre[..], &[radius], &lo[..], &hi[..], &[0.0, 0.0, 0.0, 1.0], &centre[..], &half[..]].concat();
    for f in floats {
        rec.extend_from_slice(&(f as f32).to_le_bytes());
    }
    out.extend_from_slice(&rec);
    out.extend_from_slice(&data[first_data..table]);
    out.extend_from_slice(&new_data);
    let mut tail = data[table..].to_vec();
    for n in 0..names_n {
        let v = u32_at(&tail, 4 * n)?;
        put_u32(&mut tail, 4 * n, v.wrapping_add(added as u32));
    }
    out.extend_from_slice(&tail);
    let len = out.len() as u32;
    put_u32(&mut out, 0x04, len);
    put_u32(&mut out, 0x30, count as u32 + 1);
    put_u32(&mut out, 0x48, (table + added) as u32);
    put_u32(&mut out, 0x4C, (table + added) as u32);
    for i in 0..3 {
        let a = f32_at(&out, 0x18 + 4 * i)? as f64;
        let b = f32_at(&out, 0x18 + 4 * (3 + i))? as f64;
        put_f32(&mut out, 0x18 + 4 * i, if lo[i] < a { lo[i] } else { a });
        put_f32(&mut out, 0x18 + 4 * (3 + i), if hi[i] > b { hi[i] } else { b });
    }
    Ok(out)
}

/// `add_box`: an axis-aligned box of 12 triangles.
pub fn add_box(data: &[u8], lo: [f64; 3], hi: [f64; 3]) -> R<Vec<u8>> {
    let mut verts = vec![];
    for x in [lo[0], hi[0]] {
        for y in [lo[1], hi[1]] {
            for z in [lo[2], hi[2]] {
                verts.push([x, y, z]);
            }
        }
    }
    let tris = [[0, 1, 2], [1, 3, 2], [4, 6, 5], [5, 6, 7], [0, 4, 1], [1, 4, 5], [2, 3, 6], [3, 7, 6], [0, 2, 4], [2, 6, 4], [1, 5, 3], [3, 5, 7]];
    add_mesh(data, &verts, &tris, 0, 0)
}

// ---------------------------------------------------------------------------------------------- encounters

const ENC_BASE: usize = 0x2C;
const ENC_ROW: usize = 96;
const EMPTY_SLOT: [u8; 10] = [0xFF, 0xFF, 1, 1, 0, 0, 0, 0, 0, 0x40];
const EMPTY_COMPANION: [u8; 6] = [0xFF, 0xFF, 1, 1, 0, 0x40];

fn int_of(v: Option<&Py>, what: &str) -> R<i64> {
    v.and_then(py_int).ok_or_else(|| format!("KeyError: '{what}'"))
}

/// `encounters.apply_overrides`: Level Editor group edits into encount_table bytes.
pub fn apply_overrides(raw: &[u8], overrides: &Py) -> R<Vec<u8>> {
    let mut blob = raw.to_vec();
    let count = u32_at(&blob, 0x20)? as usize;
    let mut by_id = std::collections::HashMap::new();
    for i in 0..count {
        by_id.insert(u32_at(&blob, ENC_BASE + i * ENC_ROW + 0x5C)? as i64, i);
    }
    let rows = overrides.get("rows").map(|r| r.items().to_vec()).unwrap_or_default();
    for (key, entry) in rows {
        let id = py_int(&Py::Str(key.clone())).ok_or_else(|| format!("invalid literal for int() with base 10: '{key}'"))?;
        let row = *by_id.get(&id).ok_or_else(|| format!("encounter group {key} is not in encount_table"))?;
        let (slots, companions) = match &entry {
            Py::List(l) => (Some(l.clone()), None),
            Py::Dict(_) => (
                entry.get("slots").filter(|v| !matches!(v, Py::Null)).map(|v| v.as_list().unwrap_or(&[]).to_vec()),
                entry.get("companions").filter(|v| !matches!(v, Py::Null)).map(|v| v.as_list().unwrap_or(&[]).to_vec()),
            ),
            _ => return Err(format!("encounter group {key}: expected list or object")),
        };
        let b = ENC_BASE + row * ENC_ROW;
        if let Some(slots) = slots {
            if slots.len() > 6 {
                return Err(format!("encounter group {key}: {} slots, the row holds 6", slots.len()));
            }
            for s in 0..6 {
                let o = b + s * 10;
                if s >= slots.len() {
                    blob[o..o + 10].copy_from_slice(&EMPTY_SLOT);
                    continue;
                }
                let sl = &slots[s];
                let (lo, hi, weight) = (int_of(sl.get("min"), "min")?, int_of(sl.get("max"), "max")?, int_of(sl.get("weight"), "weight")?);
                let cond_src: Vec<Py> = match sl.get("cond") {
                    Some(Py::List(l)) if !l.is_empty() => l.clone(),
                    _ => vec![Py::Int(1), Py::Int(0), Py::Int(0), Py::Int(0)],
                };
                let mut cond: Vec<i64> = cond_src.iter().map(|c| py_int(c).map(|v| v & 0xFF)).collect::<Option<Vec<_>>>().ok_or("cond: not a number")?;
                cond.truncate(4);
                while cond.len() < 4 {
                    cond.push(0);
                }
                if !(0 < lo && lo <= hi && hi <= 255) || !(0..=255).contains(&weight) || !cond.iter().any(|&c| c != 0) {
                    return Err(format!("encounter group {key} slot {s}: the game skips it (needs 0 < min <= max, a group-count weight)"));
                }
                put_u16(&mut blob, o, (int_of(sl.get("monster"), "monster")? & 0xFFFF) as u16);
                let bytes = [lo as u8, hi as u8, cond[0] as u8, cond[1] as u8, cond[2] as u8, cond[3] as u8, weight as u8, 0x40];
                blob[o + 2..o + 10].copy_from_slice(&bytes);
            }
        }
        if let Some(companions) = companions {
            if companions.len() > 5 {
                return Err(format!("encounter group {key}: {} companions, the row holds 5", companions.len()));
            }
            for s in 0..5 {
                let o = b + 0x3C + s * 6;
                if s >= companions.len() {
                    blob[o..o + 6].copy_from_slice(&EMPTY_COMPANION);
                    continue;
                }
                let c = &companions[s];
                let rb: Vec<i64> = c.get("bytes").and_then(|b| b.as_list()).map(|l| l.iter().filter_map(py_int).collect()).unwrap_or_default();
                let lo = match c.get("min") { Some(v) => py_int(v).ok_or("min")?, None => rb.first().copied().unwrap_or(1) };
                let hi = match c.get("max") { Some(v) => py_int(v).ok_or("max")?, None => if rb.len() > 1 { rb[1] } else { lo } };
                let weight = match c.get("weight") { Some(v) => py_int(v).ok_or("weight")?, None => if rb.len() > 2 { rb[2] } else { 1 } };
                if !(0 < lo && lo <= hi && hi <= 255) || !(0..=255).contains(&weight) {
                    return Err(format!("encounter group {key} companion {s}: invalid min..max ({lo}..{hi}) or weight ({weight})"));
                }
                put_u16(&mut blob, o, (int_of(c.get("monster"), "monster")? & 0xFFFF) as u16);
                blob[o + 2..o + 6].copy_from_slice(&[lo as u8, hi as u8, weight as u8, 0x40]);
            }
        }
    }
    Ok(blob)
}

// ---------------------------------------------------------------------------------------------- 2D

/// A JSON value that is present and not null.
fn present<'a>(v: &'a Py, k: &str) -> Option<&'a Py> {
    v.get(k).filter(|x| !matches!(x, Py::Null))
}

fn hex_bytes(s: &str) -> R<Vec<u8>> {
    let t: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if t.len() % 2 != 0 {
        return Err("non-hexadecimal number found in fromhex() arg".into());
    }
    (0..t.len()).step_by(2).map(|i| u8::from_str_radix(&t[i..i + 2], 16).map_err(|_| "non-hexadecimal number found in fromhex() arg".to_string())).collect()
}

fn align4_26(buf: &mut Vec<u8>) {
    while buf.len() % 4 != 0 {
        buf.push(0x26);
    }
}

fn f3(d: &[u8], o: usize) -> R<[f64; 3]> {
    Ok([f32_at(d, o)? as f64, f32_at(d, o + 4)? as f64, f32_at(d, o + 8)? as f64])
}

/// `_dmap_grid0_transform`: (cell x, cell y) -> 3D position, from the first grid with a full vertex lattice.
fn dmap_grid0_transform(data: &[u8], base: usize, count: usize) -> R<(i64, i64, [f64; 3], [f64; 3], [f64; 3])> {
    for e in 0..count {
        let at = base + 60 * e;
        let n = u32_at(data, at)?;
        let vcnt = u32_at(data, at + 8)? as usize;
        let (x, y, w, h) = (u16_at(data, at + 0x30)? as usize, u16_at(data, at + 0x32)? as usize, u16_at(data, at + 0x34)? as usize, u16_at(data, at + 0x36)? as usize);
        if n > 1 && w >= 2 && h >= 2 && vcnt == (w + 1) * (h + 1) {
            let voff = at + 12 + u32_at(data, at + 12)? as usize;
            if voff + 12 * vcnt <= data.len() {
                let v00 = f3(data, voff)?;
                let v10 = f3(data, voff + 12)?;
                let v01 = f3(data, voff + 12 * (w + 1))?;
                let dx = [v10[0] - v00[0], v10[1] - v00[1], v10[2] - v00[2]];
                let dy = [v01[0] - v00[0], v01[1] - v00[1], v01[2] - v00[2]];
                return Ok((x as i64, y as i64, v00, dx, dy));
            }
        }
    }
    Ok((0, 0, [0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]))
}

/// `apply_dmap`: 2D collision edits of leveldmap.bxon: `cells` (flag bytes), `grid_edits` (depth, position, type,
/// floor links of existing grids) and `new_grids` (ladders, stairs, ropes, ledges: the grid table is rebuilt).
pub fn apply_dmap(raw: &[u8], cells: &[Py], grid_edits: &[Py], new_grids: &[Py]) -> R<Vec<u8>> {
    let mut d = raw.to_vec();
    for c in cells {
        let (off, value) = (int_of(c.get("offset"), "offset")?, int_of(c.get("value"), "value")?);
        if !(0..d.len() as i64).contains(&off) || !(0..=255).contains(&value) {
            return Err(format!("collision edit {} is outside leveldmap.bxon", crate::json::dumps_compact(c, false)));
        }
        d[off as usize] = value as u8;
    }
    let count = u32_at(&d, 0x3C)? as usize;
    let base = 0x40 + u32_at(&d, 0x40)? as usize;
    for ge in grid_edits {
        let idx = int_of(ge.get("index"), "index")?;
        if !(0..count as i64).contains(&idx) {
            return Err(format!("grid_edit index {idx} out of range (0..{count})"));
        }
        let at = base + 60 * idx as usize;
        for (key, off) in [("depth", 0x2E), ("x", 0x30), ("y", 0x32), ("grid_type", 0x38), ("sub", 0x3A)] {
            if let Some(v) = present(ge, key) {
                put_u16(&mut d, at + off, (py_int(v).ok_or_else(|| format!("{key}: not a number"))? & 0xFFFF) as u16);
            }
        }
        let lcnt = u32_at(&d, at + 0x18)?;
        if lcnt > 0 && (ge.contains("from_depth") || ge.contains("to_depth")) {
            let lp = at + 0x1C + u32_at(&d, at + 0x1C)? as usize;
            if lp + 4 <= d.len() {
                if let Some(v) = present(ge, "from_depth") {
                    put_u16(&mut d, lp, (py_int(v).ok_or("from_depth: not a number")? & 0xFFFF) as u16);
                }
                if let Some(v) = present(ge, "to_depth") {
                    put_u16(&mut d, lp + 2, (py_int(v).ok_or("to_depth: not a number")? & 0xFFFF) as u16);
                }
            }
        }
    }
    if new_grids.is_empty() {
        return Ok(d);
    }
    // rebuild: the existing grids verbatim, the new ones appended
    let (ox, oy, v00, dx, dy) = dmap_grid0_transform(&d, base, count)?;
    let slice = |a: usize, n: usize| -> R<Vec<u8>> { d.get(a..a + n).map(|s| s.to_vec()).ok_or_else(|| "grid data outside leveldmap.bxon".to_string()) };
    let mut entries: Vec<(Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>)> = vec![];
    for e in 0..count {
        let at = base + 60 * e;
        let hdr = slice(at, 60)?;
        let w = |i: usize| u32_at(&hdr, 4 * i).map(|v| v as usize);
        let (c0, p0, c1, p1, c3, p3) = (w(0)?, w(1)?, w(2)?, w(3)?, w(6)?, w(7)?);
        let b_cells = if c0 > 0 { slice(at + 4 + p0, 2 * c0)? } else { vec![] };
        let b_verts = if c1 > 0 { slice(at + 12 + p1, 12 * c1)? } else { vec![] };
        let b_link = if c3 > 0 { slice(at + 28 + p3, 8 * c3)? } else { vec![] };
        entries.push((hdr, b_cells, b_verts, b_link));
    }
    for ng in new_grids {
        let gx = int_of(ng.get("x"), "x")?;
        let gy = int_of(ng.get("y"), "y")?;
        let gw = int_of(ng.get("w"), "w")?;
        let gh = int_of(ng.get("h"), "h")?;
        let n = (gw * gh).max(0) as usize;
        let fl = hex_bytes(ng.get("flags").and_then(|v| v.as_str()).ok_or("KeyError: 'flags'")?)?;
        let zn = match ng.get("zones").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            Some(s) => hex_bytes(s)?,
            None => vec![0xFF; n],
        };
        if fl.len() != n || zn.len() != n {
            return Err(format!("new_grid cell data mismatch: expected {n}, got {}/{}", fl.len(), zn.len()));
        }
        let mut b_cells = vec![0u8; 2 * n];
        for i in 0..n {
            b_cells[2 * i] = fl[i];
            b_cells[2 * i + 1] = zn[i];
        }
        let vcnt = ((gw + 1) * (gh + 1)) as u32;
        let mut b_verts = vec![];
        for row in 0..=gh {
            for col in 0..=gw {
                let rx = ((gx + col) - ox) as f64;
                let ry = ((gy + row) - oy) as f64;
                for k in 0..3 {
                    b_verts.extend_from_slice(&((v00[k] + dx[k] * rx + dy[k] * ry) as f32).to_le_bytes());
                }
            }
        }
        let fd = present(ng, "from_depth");
        let td = present(ng, "to_depth");
        let mut b_link = vec![];
        if let (Some(fd), Some(td)) = (fd, td) {
            for v in [py_int(fd).ok_or("from_depth")? & 0xFFFF, py_int(td).ok_or("to_depth")? & 0xFFFF, 0, 0x4040] {
                b_link.extend_from_slice(&(v as u16).to_le_bytes());
            }
        }
        let mut hdr = vec![0u8; 60];
        put_u32(&mut hdr, 0x00, n as u32);
        put_u32(&mut hdr, 0x08, vcnt);
        put_u32(&mut hdr, 0x18, if b_link.is_empty() { 0 } else { 1 });
        put_u16(&mut hdr, 0x28, 2);
        put_u16(&mut hdr, 0x2A, 0x4000);
        let gid = match ng.get("gid") {
            Some(v) => py_int(v).ok_or("gid: not a number")?,
            None => entries.len() as i64,
        };
        let opt = |k: &str, dflt: i64| -> R<i64> { match ng.get(k) { Some(v) => py_int(v).ok_or_else(|| format!("{k}: not a number")), None => Ok(dflt) } };
        let words = [gid, opt("depth", 0)?, gx, gy, gw, gh, opt("grid_type", 0)?, opt("sub", 0x4000)?];
        for (i, v) in words.iter().enumerate() {
            put_u16(&mut hdr, 0x2C + 2 * i, (v & 0xFFFF) as u16);
        }
        entries.push((hdr, b_cells, b_verts, b_link));
    }
    let mut out = d[..base].to_vec();
    put_u32(&mut out, 0x3C, entries.len() as u32);
    put_u32(&mut out, 0x40, (base - 0x40) as u32);
    let table_start = out.len();
    out.extend(std::iter::repeat_n(0u8, 60 * entries.len()));
    for (i, (mut hdr, b_cells, b_verts, b_link)) in entries.into_iter().enumerate() {
        let at = table_start + 60 * i;
        if !b_cells.is_empty() {
            align4_26(&mut out);
            put_u32(&mut hdr, 0x04, (out.len() - (at + 0x04)) as u32);
            out.extend_from_slice(&b_cells);
        } else {
            put_u32(&mut hdr, 0x04, 0);
        }
        if !b_verts.is_empty() {
            align4_26(&mut out);
            put_u32(&mut hdr, 0x0C, (out.len() - (at + 0x0C)) as u32);
            out.extend_from_slice(&b_verts);
        } else {
            put_u32(&mut hdr, 0x0C, 0);
        }
        put_u32(&mut hdr, 0x10, 0);
        put_u32(&mut hdr, 0x14, 0);
        if !b_link.is_empty() {
            align4_26(&mut out);
            put_u32(&mut hdr, 0x1C, (out.len() - (at + 0x1C)) as u32);
            out.extend_from_slice(&b_link);
            out.extend_from_slice(b"&&&&");
        } else {
            put_u32(&mut hdr, 0x1C, 0);
        }
        out[at..at + 60].copy_from_slice(&hdr);
    }
    align4_26(&mut out);
    Ok(out)
}

fn sec_name(d: &[u8], at: usize) -> String {
    let b = d.get(at + 8..at + 0x28).unwrap_or(&[]);
    crate::pack::ascii_replace(&b[..b.iter().position(|&x| x == 0).unwrap_or(b.len())])
}

/// `chp_sections`: name -> (payload offset, payload size); BlockData children as "BlockData00/<name>" (last wins).
fn chp_sections(d: &[u8]) -> R<Vec<(String, (usize, usize))>> {
    let mut out: Vec<(String, (usize, usize))> = vec![];
    let mut put = |k: String, v: (usize, usize)| match out.iter_mut().find(|(n, _)| *n == k) {
        Some(e) => e.1 = v,
        None => out.push((k, v)),
    };
    let count = u16_at(d, 0xC)? as usize;
    for i in 0..count {
        let at = u32_at(d, 0x18 + 4 * i)? as usize;
        let (hs, ps) = (u16_at(d, at)? as usize, u32_at(d, at + 4)? as usize);
        let name = sec_name(d, at);
        put(name.clone(), (at + hs, ps));
        if name.starts_with("BlockData") {
            let base = at + hs;
            let sub = u16_at(d, base + 0xC)? as usize;
            for k in 0..sub {
                let rel = u32_at(d, base + 0x18 + 4 * k)? as usize;
                let (h2, p2) = (u16_at(d, base + rel)? as usize, u32_at(d, base + rel + 4)? as usize);
                put(format!("{name}/{}", sec_name(d, base + rel)), (base + rel + h2, p2));
            }
        }
    }
    Ok(out)
}

/// `add_chips`: append chips ([column, row, attribute, animation, flags]) to the map's ChipInfos.
pub fn add_chips(raw: &[u8], chips: &[Vec<i64>]) -> R<Vec<u8>> {
    if chips.is_empty() {
        return Ok(raw.to_vec());
    }
    let mut d = raw.to_vec();
    let count = u16_at(&d, 0xC)? as usize;
    let outer: Vec<usize> = (0..count).map(|i| u32_at(&d, 0x18 + 4 * i).map(|v| v as usize)).collect::<R<_>>()?;
    let block_at = outer.iter().copied().filter(|&at| sec_name(&d, at) == "BlockData00").next_back().ok_or("no BlockData section")?;
    let bhs = u16_at(&d, block_at)? as usize;
    let base = block_at + bhs;
    let ncount = u16_at(&d, base + 0xC)? as usize;
    let nested: Vec<usize> = (0..ncount).map(|k| u32_at(&d, base + 0x18 + 4 * k).map(|v| v as usize)).collect::<R<_>>()?;
    let target = (0..ncount).filter(|&k| sec_name(&d, base + nested[k]) == "ChipInfos").next_back().ok_or("no ChipInfos section")?;
    let at = base + nested[target];
    let (hs, pad, size) = (u16_at(&d, at)? as usize, u16_at(&d, at + 2)? as usize, u32_at(&d, at + 4)? as usize);
    let mut add = vec![];
    for c in chips {
        let g = |i: usize| c.get(i).copied().unwrap_or(0) as u8;
        add.extend_from_slice(&[g(0), g(1), 0, g(2), g(3), g(4)]);
    }
    let new_size = size + add.len();
    let new_pad = (4 - new_size % 4) % 4;
    let delta = (new_size + new_pad) as i64 - (size + pad) as i64;
    let end = at + hs + size;
    let mut ins = add.clone();
    ins.extend(std::iter::repeat_n(0u8, new_pad));
    d.splice(end..(end + pad).min(d.len()), ins);
    put_u16(&mut d, at, hs as u16);
    put_u16(&mut d, at + 2, new_pad as u16);
    put_u32(&mut d, at + 4, new_size as u32);
    let shift = |v: u32| (v as i64 + delta) as u32;
    for (k, &rel) in nested.iter().enumerate() {
        if rel > nested[target] {
            put_u32(&mut d, base + 0x18 + 4 * k, shift(rel as u32));
        }
    }
    let v = u32_at(&d, base + 4)?;
    put_u32(&mut d, base + 4, shift(v));
    let v = u32_at(&d, block_at + 4)?;
    put_u32(&mut d, block_at + 4, shift(v));
    for (i, &o) in outer.iter().enumerate() {
        if o > block_at {
            put_u32(&mut d, 0x18 + 4 * i, shift(o as u32));
        }
    }
    let v = u32_at(&d, 4)?;
    put_u32(&mut d, 4, shift(v));
    Ok(d)
}

/// `grow_section`: bytes appended to the payload of a top-level .chp section; later sections and the file size follow.
pub fn grow_section(raw: &[u8], name: &str, add: &[u8]) -> R<Vec<u8>> {
    if add.is_empty() {
        return Ok(raw.to_vec());
    }
    let mut d = raw.to_vec();
    let count = u16_at(&d, 0xC)? as usize;
    let outer: Vec<usize> = (0..count).map(|i| u32_at(&d, 0x18 + 4 * i).map(|v| v as usize)).collect::<R<_>>()?;
    let at = outer.iter().copied().find(|&o| sec_name(&d, o) == name).ok_or_else(|| format!("no {name} section"))?;
    let (hs, pad, size) = (u16_at(&d, at)? as usize, u16_at(&d, at + 2)? as usize, u32_at(&d, at + 4)? as usize);
    let new_size = size + add.len();
    let new_pad = (4 - new_size % 4) % 4;
    let delta = (new_size + new_pad) as i64 - (size + pad) as i64;
    let end = at + hs + size;
    let mut ins = add.to_vec();
    ins.extend(std::iter::repeat_n(0u8, new_pad));
    d.splice(end..(end + pad).min(d.len()), ins);
    put_u16(&mut d, at, hs as u16);
    put_u16(&mut d, at + 2, new_pad as u16);
    put_u32(&mut d, at + 4, new_size as u32);
    for (i, &o) in outer.iter().enumerate() {
        if o > at {
            put_u32(&mut d, 0x18 + 4 * i, (o as i64 + delta) as u32);
        }
    }
    let v = u32_at(&d, 4)?;
    put_u32(&mut d, 4, (v as i64 + delta) as u32);
    Ok(d)
}

/// `add_anims`: chip animations ({"len", "frames": [[x px, y px, duration], ...]}) appended to AnimRGBA / AnimData.
pub fn add_anims(raw: &[u8], anims: &[Py]) -> R<Vec<u8>> {
    if anims.is_empty() {
        return Ok(raw.to_vec());
    }
    let s = chp_sections(raw)?;
    let get = |k: &str| s.iter().find(|(n, _)| n == k).map(|(_, v)| *v);
    let (Some(data_sec), Some(_)) = (get("AnimData"), get("AnimRGBA")) else {
        return Err("this map has no tile animation table (AnimRGBA / AnimData)".into());
    };
    let mut first = (data_sec.1 / 8) as i64;
    let (mut data_add, mut rgba_add) = (vec![], vec![]);
    for a in anims {
        let frames: Vec<Vec<i64>> = a
            .get("frames")
            .and_then(|f| f.as_list())
            .ok_or("KeyError: 'frames'")?
            .iter()
            .filter_map(|f| f.as_list())
            .filter(|f| f.len() >= 3)
            .map(|f| f.iter().take(3).map(|v| py_int(v).ok_or("frame: not a number".to_string())).collect::<R<Vec<i64>>>())
            .collect::<R<_>>()?;
        if frames.is_empty() {
            return Err("an animation needs frames".into());
        }
        let length = match a.get("len").and_then(py_int).filter(|&v| v != 0) {
            Some(v) => v,
            None => frames.iter().map(|f| f[2]).sum(),
        };
        for v in [length & 0xFFFF, first, frames.len() as i64, 0] {
            rgba_add.extend_from_slice(&(v as u16).to_le_bytes());
        }
        for f in &frames {
            data_add.extend_from_slice(&(f[0] as u16).to_le_bytes());
            data_add.extend_from_slice(&(f[1] as u16).to_le_bytes());
            data_add.push(0);
            data_add.push(f[2].clamp(1, 255) as u8);
            data_add.extend_from_slice(&0u16.to_le_bytes());
        }
        first += frames.len() as i64;
    }
    grow_section(&grow_section(raw, "AnimData", &data_add)?, "AnimRGBA", &rgba_add)
}

/// `apply_chp`: new animations and new chips first, then same-size chip id writes into BlockData00/Indices.
pub fn apply_chp(raw: &[u8], tiles: &[Py], new_chips: &[Vec<i64>], new_anims: &[Py]) -> R<Vec<u8>> {
    let raw = add_anims(raw, new_anims)?;
    let raw = add_chips(&raw, new_chips)?;
    let s = chp_sections(&raw)?;
    let get = |k: &str| s.iter().find(|(n, _)| n == k).map(|(_, v)| *v).ok_or_else(|| format!("KeyError: '{k}'"));
    let (io, isz) = get("BlockData00/Indices")?;
    let (co, csz) = get("BlockData00/ChipInfos")?;
    let chips = csz / 6;
    // an animated chip on a base layer: retail maps never do that (0 uses in 178 maps) and the probe that did it
    // crashed the game (rs_anim2d_74096), so refuse it instead of writing a mod that hangs
    let base = if tiles.is_empty() { Vec::new() } else { crate::map2d_export::base_layer_ranges(&raw).unwrap_or_default() };
    let mut d = raw.clone();
    for t in tiles {
        let (i, value) = (int_of(t.get("index"), "index")?, int_of(t.get("value"), "value")?);
        if !(0..(isz / 2) as i64).contains(&i) {
            return Err(format!("tile index {i} is outside the map ({} cells)", isz / 2));
        }
        if value != 0xFFFF && !(0..chips as i64).contains(&value) {
            return Err(format!("chip {value} does not exist ({chips} chips)"));
        }
        let animated = value != 0xFFFF && raw.get(co + 6 * value as usize + 4).copied().unwrap_or(0) != 0;
        if animated && base.iter().any(|&(a, e)| (a..e).contains(&(i as usize))) {
            return Err(format!(
                "tile {i}: chip {value} is animated, and animated tiles only work on overlay layers (the game crashes on a base-layer one); paint it on an overlay layer"
            ));
        }
        put_u16(&mut d, io + 2 * i as usize, value as u16);
    }
    Ok(d)
}

fn hex_of(v: &Py) -> R<usize> {
    let s = match v {
        Py::Str(s) => s.clone(),
        Py::Int(i) => i.to_string(),
        o => crate::json::dumps_compact(o, false),
    };
    py_int16(&s).filter(|&v| v >= 0).map(|v| v as usize).ok_or_else(|| format!("invalid literal for int() with base 16: {}", crate::bxon_grow::py_repr_str(&s)))
}

fn group(n: i64) -> String {
    let s = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

fn set_u16s(level: &mut Level, element: usize, set: Option<&Py>) -> R<()> {
    for (rel, value) in set.map(|s| s.items().to_vec()).unwrap_or_default() {
        let r = py_int(&Py::Str(rel.clone())).ok_or_else(|| format!("invalid literal for int() with base 10: '{rel}'"))?;
        let v = py_int(&value).ok_or("value: not a number")?;
        let at = (element as i64 + r) as usize;
        level.raw.get_mut(at..at + 2).ok_or("pack_into out of range")?.copy_from_slice(&((v & 0xFFFF) as u16).to_le_bytes());
    }
    Ok(())
}

/// `apply_level2d`: the editor's 2D changes (byte edits, then duplicate / import / delete through `Level`).
pub fn apply_level2d(root: &Path, raw: &[u8], section: &Py) -> R<(Vec<u8>, Vec<String>)> {
    let mut notes = vec![];
    let mut data = raw.to_vec();
    for e in section.get("edits").and_then(|e| e.as_list()).unwrap_or(&[]) {
        let off = hex_of(e.get("offset").ok_or("KeyError: 'offset'")?)?;
        let ty = e.get("type").and_then(|t| t.as_str()).filter(|t| !t.is_empty()).unwrap_or("u16");
        let (size, top): (usize, i64) = match ty {
            "u8" => (1, 0xFF),
            "u16" => (2, 0xFFFF),
            "u32" => (4, 0xFFFF_FFFF),
            other => return Err(format!("KeyError: '{other}'")),
        };
        if off + size > data.len() {
            return Err(format!("2D edit offset 0x{off:X} is outside the {}-byte level2d.bxon", data.len()));
        }
        let value = int_of(e.get("value"), "value")?;
        if !(0..=top).contains(&value) {
            return Err(format!("2D edit at 0x{off:X}: {value} does not fit a {ty}"));
        }
        data[off..off + size].copy_from_slice(&(value as u32).to_le_bytes()[..size]);
    }
    let ops = section.get("ops").and_then(|o| o.as_list()).unwrap_or(&[]);
    if ops.is_empty() {
        return Ok((data, notes));
    }
    let mut level = Level::new(&data)?;
    for op in ops {
        let off = hex_of(op.get("offset").ok_or("KeyError: 'offset'")?)?;
        match op.get("op").and_then(|o| o.as_str()).unwrap_or("") {
            "duplicate" => {
                let element = level.duplicate(off)?;
                set_u16s(&mut level, element, op.get("set"))?;
                level.finish()?;
                if op.get("path").is_some() {
                    crate::npc_path::write(&mut level, element, crate::npc_path::path_of(op)?.as_ref(), crate::npc_path::Dim::D2)?;
                }
            }
            "npc_path" => {
                crate::npc_path::write(&mut level, off, crate::npc_path::path_of(op)?.as_ref(), crate::npc_path::Dim::D2)?;
                notes.push(format!("walk path of the character at 0x{off:X} rewritten (format read from the retail files; not emulator-tested)"));
            }
            "import" => {
                let donor_id = op.get("donor").and_then(|d| d.as_str()).ok_or("KeyError: 'donor'")?.to_string();
                let p = root.join("game_data").join("packs").join("level2d").join(&donor_id).join("level2d.bxon");
                if !p.is_file() {
                    return Err(format!("2D donor level {donor_id} not found"));
                }
                let donor = Level::new(&std::fs::read(&p).map_err(|e| e.to_string())?)?;
                let anchor = match op.get("anchor") {
                    Some(a) if !matches!(a, Py::Null) && a != &Py::Str(String::new()) => Some(hex_of(a)?),
                    _ => None,
                };
                let element = level.import_record(&donor, off, anchor)?;
                set_u16s(&mut level, element, op.get("set"))?;
                level.finish()?;
                if op.get("path").is_some() {
                    crate::npc_path::write(&mut level, element, crate::npc_path::path_of(op)?.as_ref(), crate::npc_path::Dim::D2)?;
                }
                notes.push(format!("added a copy of {donor_id} 0x{off:X} (2D Add menu; not emulator-tested)"));
            }
            "delete" => {
                let (ak, _) = level.unit_for(off)?;
                let a = level.arrays[ak].clone();
                if a.count <= 1 {
                    level.raw[a.desc..a.desc + 4].copy_from_slice(&0u32.to_le_bytes());
                    notes.push(format!("0x{off:X} was the only record of its array: the array count was set to 0 (emulator-proven)"));
                    level.finish()?;
                } else {
                    level.delete(off)?;
                }
            }
            other => return Err(format!("unknown 2D operation {}", crate::bxon_grow::py_repr_str(other))),
        }
    }
    let out = level.finish()?;
    notes.push(format!("{} 2D record operation(s); level2d.bxon grew by {} bytes", ops.len(), group(out.len() as i64 - raw.len() as i64)));
    Ok((out, notes))
}
