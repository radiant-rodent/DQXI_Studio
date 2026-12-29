//! The Level Editor features `asset_replace --family map` writes besides placements and collision moves
//! (ports of the Python tools the editor's Save to mod used to reach only through Python):
//! * `bch_light_patch.patch_lights` / `bch_mat_patch.patch_materials`: same-size BCH edits of the 3D background
//! * `map2d.apply_sheet_tiles`: tiles drawn into free slots of a 2D map's tile sheets
//! * the 24h colour tables (`editor_projects/day_cycle.json` -> gamecmn level_3dBGTime / level_3dCharaTime)
//! * `effect2d`: custom 2D effect sheets (new 2d/model packs): `new`, `stage`, `list`, sprites2d.json refresh

use std::path::Path;

use crate::bch::BchParser;
use crate::json::Py;

type R<T> = Result<T, String>;

fn u16_at(d: &[u8], o: usize) -> R<u16> {
    d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or_else(|| format!("read past the end at {o:#x}"))
}
fn u32_at(d: &[u8], o: usize) -> R<u32> {
    d.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| format!("read past the end at {o:#x}"))
}
fn f32_at(d: &[u8], o: usize) -> R<f32> {
    Ok(f32::from_bits(u32_at(d, o)?))
}
fn put_f32(d: &mut [u8], o: usize, v: f64) {
    d[o..o + 4].copy_from_slice(&(v as f32).to_le_bytes());
}

/// Python `float(v)` of a JSON value.
fn num(v: &Py) -> Option<f64> {
    match v {
        Py::Int(i) => Some(*i as f64),
        Py::Float(f) => Some(*f),
        Py::Bool(b) => Some(*b as i64 as f64),
        Py::Str(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn nums(v: Option<&Py>) -> Option<Vec<f64>> {
    v?.as_list()?.iter().map(num).collect()
}

/// Python truthiness.
fn truthy(v: &Py) -> bool {
    match v {
        Py::Null => false,
        Py::Bool(b) => *b,
        Py::Int(i) => *i != 0,
        Py::Float(f) => *f != 0.0,
        Py::Str(s) => !s.is_empty(),
        Py::List(l) => !l.is_empty(),
        Py::Dict(d) => !d.is_empty(),
    }
}

fn cstr(buf: &[u8], off: usize) -> String {
    if off == 0 || off >= buf.len() {
        return String::new();
    }
    match buf[off..].iter().position(|&b| b == 0) {
        Some(n) => buf[off..off + n].iter().map(|&c| c as char).collect(),
        None => String::new(),
    }
}

/// The edit's target: by name when it names a known record, else by index.
fn pick<'a, T>(ed: &Py, list: &'a [T], name_of: impl Fn(&T) -> &str) -> Option<&'a T> {
    if let Some(n) = ed.get("name").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
        && let Some(t) = list.iter().find(|t| name_of(t) == n)
    {
        return Some(t);
    }
    if ed.get("name").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty()) && !ed.contains("index") {
        return None;
    }
    let idx = ed.get("index").and_then(crate::text::py_int)?;
    usize::try_from(idx).ok().and_then(|i| list.get(i))
}

// ---------------------------------------------------------------------------------------------- lights

#[derive(Clone, Debug)]
pub struct BchLight {
    pub index: usize,
    pub offset: usize,
    pub name: String,
    pub kind: u8,
    pub is_fragment: bool,
}

/// `bch_light_patch.read_lights` (the fields the patcher needs).
pub fn read_lights(bch: &[u8]) -> R<Vec<BchLight>> {
    let p = BchParser::new(bch, None)?;
    let rel = p.relocated_bytes();
    let dict_off = p.header_offset() + 5 * 12;
    if dict_off + 12 > rel.len() {
        return Ok(vec![]);
    }
    let (ptr, count) = (u32_at(rel, dict_off)? as usize, u32_at(rel, dict_off + 4)? as usize);
    if count == 0 || count > 256 || ptr + count * 4 > rel.len() {
        return Ok(vec![]);
    }
    let mut out = vec![];
    for i in 0..count {
        let lp = u32_at(rel, ptr + 4 * i)? as usize;
        if lp + 0x4C > rel.len() {
            continue;
        }
        let kind = rel[lp + 0x28];
        out.push(BchLight { index: i, offset: lp, name: cstr(rel, u32_at(rel, lp)? as usize), kind, is_fragment: kind & 0x08 != 0 });
    }
    Ok(out)
}

fn clamp_u8(v: f64) -> u8 {
    v.round_ties_even().clamp(0.0, 255.0) as u8
}

/// `bch_light_patch.patch_lights`: enabled / ambient / diffuse / direction / position of fragment lights, same size.
pub fn patch_lights(bch: &[u8], edits: &[Py]) -> R<Vec<u8>> {
    let lights = read_lights(bch)?;
    if lights.is_empty() || edits.is_empty() {
        return Ok(bch.to_vec());
    }
    let mut out = bch.to_vec();
    for ed in edits {
        let Some(t) = pick(ed, &lights, |l| l.name.as_str()) else { continue };
        if !t.is_fragment {
            continue;
        }
        let lp = t.offset;
        if let Some(v) = ed.get("enabled") {
            out[lp + 0x29] = truthy(v) as u8;
        }
        for (key, at) in [("ambient", 0x30), ("diffuse", 0x34)] {
            if let Some(c) = nums(ed.get(key)).filter(|c| c.len() >= 3) {
                for k in 0..3 {
                    out[lp + at + k] = clamp_u8(c[k]);
                }
            }
        }
        if let Some(d) = nums(ed.get("direction")).filter(|d| d.len() == 3)
            && d.iter().all(|x| x.is_finite())
        {
            let mag = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if mag > 1e-5 {
                for k in 0..3 {
                    put_f32(&mut out, lp + 0x40 + 4 * k, d[k] / mag);
                }
            }
        }
        if let Some(pos) = nums(ed.get("position")).filter(|d| d.len() == 3)
            && pos.iter().all(|x| x.is_finite())
        {
            for k in 0..3 {
                put_f32(&mut out, lp + 0x1C + 4 * k, pos[k]);
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------- materials

#[derive(Clone, Debug)]
pub struct BchMaterial {
    pub index: usize,
    pub mp_offset: usize,
    pub name: String,
}

const MAT_STRIDE: usize = 0x2C;

/// `bch_mat_patch.read_materials`.
pub fn read_materials(bch: &[u8]) -> R<Vec<BchMaterial>> {
    let p = BchParser::new(bch, None)?;
    let rel = p.relocated_bytes();
    let h = p.header_offset();
    let (mptr, mcnt) = (u32_at(rel, h)? as usize, u32_at(rel, h + 4)?);
    if mcnt == 0 || mptr + 4 > rel.len() {
        return Ok(vec![]);
    }
    let mod0 = u32_at(rel, mptr)? as usize;
    if mod0 + 0x40 > rel.len() {
        return Ok(vec![]);
    }
    let (mat_ptr, mat_cnt) = (u32_at(rel, mod0 + 0x34)? as usize, u32_at(rel, mod0 + 0x38)? as usize);
    if mat_cnt == 0 || mat_cnt > 1024 || mat_ptr + mat_cnt * MAT_STRIDE > rel.len() {
        return Ok(vec![]);
    }
    let mut out = vec![];
    for i in 0..mat_cnt {
        let base = mat_ptr + i * MAT_STRIDE;
        let mp = u32_at(rel, base)? as usize;
        if mp + 0x90 > rel.len() {
            continue;
        }
        out.push(BchMaterial { index: i, mp_offset: mp, name: cstr(rel, u32_at(rel, base + 0x28)? as usize) });
    }
    Ok(out)
}

/// `bch_mat_patch.patch_materials`: UV transform, light set, vertex colour tint / brightness / alpha and per-vertex
/// UV moves of the background's materials, all in place (same size).
pub fn patch_materials(bch: &[u8], edits: &[Py]) -> R<Vec<u8>> {
    let mats = read_materials(bch)?;
    if mats.is_empty() || edits.is_empty() {
        return Ok(bch.to_vec());
    }
    let mut out = bch.to_vec();
    let mut tints: Vec<(i64, [f64; 4])> = vec![];
    let mut uv_edits: Vec<(i64, Vec<[f64; 4]>)> = vec![];
    let put_map = |list: &mut Vec<(i64, [f64; 4])>, k: i64, v: [f64; 4]| match list.iter_mut().find(|(i, _)| *i == k) {
        Some(e) => e.1 = v,
        None => list.push((k, v)),
    };
    for ed in edits {
        let Some(t) = pick(ed, &mats, |m| m.name.as_str()) else { continue };
        let mp = t.mp_offset;
        if let Some(s) = nums(ed.get("uv_scale")).filter(|s| s.len() == 2)
            && s.iter().all(|x| x.is_finite())
        {
            put_f32(&mut out, mp + 0x10, s[0]);
            put_f32(&mut out, mp + 0x14, s[1]);
        }
        if let Some(r) = ed.get("uv_rot").and_then(num)
            && r.is_finite()
        {
            put_f32(&mut out, mp + 0x18, r);
        }
        if let Some(s) = nums(ed.get("uv_offset")).filter(|s| s.len() == 2)
            && s.iter().all(|x| x.is_finite())
        {
            put_f32(&mut out, mp + 0x1C, s[0]);
            put_f32(&mut out, mp + 0x20, s[1]);
        }
        if let Some(ls) = ed.get("light_set").and_then(crate::text::py_int) {
            out[mp + 0x54..mp + 0x56].copy_from_slice(&(ls.clamp(0, 15) as u16).to_le_bytes());
        }
        let bright = ed.get("brightness").and_then(num).unwrap_or(1.0);
        let alpha = ed.get("alpha").and_then(num).unwrap_or(1.0);
        let tint = nums(ed.get("tint")).filter(|t| t.len() >= 3);
        if let Some(tint) = tint {
            put_map(&mut tints, t.index as i64, [tint[0] / 255.0 * bright, tint[1] / 255.0 * bright, tint[2] / 255.0 * bright, alpha]);
        } else if (bright - 1.0).abs() > 1e-4 || (alpha - 1.0).abs() > 1e-4 {
            put_map(&mut tints, t.index as i64, [bright, bright, bright, alpha]);
        }
        let mut parsed = vec![];
        for item in ed.get("uv_verts").and_then(|v| v.as_list()).unwrap_or(&[]) {
            let (Some(o), Some(d)) = (nums(item.get("orig")), nums(item.get("delta"))) else { continue };
            if o.len() != 2 || d.len() != 2 {
                continue;
            }
            let q = [o[0], o[1], d[0], d[1]];
            if q.iter().all(|x| x.is_finite()) && (d[0].abs() > 1e-5 || d[1].abs() > 1e-5) {
                parsed.push(q);
            }
        }
        if !parsed.is_empty() {
            match uv_edits.iter_mut().find(|(i, _)| *i == t.index as i64) {
                Some(e) => e.1 = parsed,
                None => uv_edits.push((t.index as i64, parsed)),
            }
        }
    }
    if tints.is_empty() && uv_edits.is_empty() {
        return Ok(out);
    }
    let parser = BchParser::new(bch, None)?;
    let meshes = crate::bch_edit::draw_meshes(bch, None, &crate::bch::Maps::default(), "mat_patch", false).map_err(|e| format!("{e:?}"))?;
    let mesh_mats = parser.mesh_material_indices()?;
    let mat_of = |mi: usize| mesh_mats.get(mi).copied().unwrap_or(-1);
    // vertex colours (attribute 3)
    let mut seen = std::collections::HashSet::new();
    for (mi, mesh) in meshes.iter().enumerate() {
        let Some((_, m)) = tints.iter().find(|(i, _)| *i == mat_of(mi)) else { continue };
        if m.iter().all(|v| (v - 1.0).abs() < 1e-4) {
            continue;
        }
        let Some(col) = mesh.layout.iter().find(|a| a.name == 3) else { continue };
        if mesh.vbo_abs == 0 || mesh.stride == 0 || !seen.insert((mesh.vbo_abs, mesh.vertex_count)) {
            continue;
        }
        let (c_off, c_fmt, c_el) = (col.offset as usize, col.format, col.elements as usize);
        for vi in 0..mesh.vertex_count as usize {
            let base = mesh.vbo_abs as usize + vi * mesh.stride as usize + c_off;
            match c_fmt {
                1 => {
                    if base + c_el > out.len() {
                        break;
                    }
                    for c in 0..c_el.min(4) {
                        out[base + c] = (out[base + c] as f64 * m[c]).round_ties_even().clamp(0.0, 255.0) as u8;
                    }
                }
                0 => {
                    if base + c_el > out.len() {
                        break;
                    }
                    for c in 0..c_el.min(4) {
                        out[base + c] = ((out[base + c] as i8) as f64 * m[c]).round_ties_even().clamp(-128.0, 127.0) as i8 as u8;
                    }
                }
                3 => {
                    if base + c_el * 4 > out.len() {
                        break;
                    }
                    for c in 0..c_el.min(4) {
                        let v = f32_at(&out, base + 4 * c)? as f64 * m[c];
                        put_f32(&mut out, base + 4 * c, v.clamp(0.0, 1.0));
                    }
                }
                _ => {}
            }
        }
    }
    // per-vertex UV moves (attribute 4)
    let mut seen = std::collections::HashSet::new();
    for (mi, mesh) in meshes.iter().enumerate() {
        let Some((_, list)) = uv_edits.iter().find(|(i, _)| *i == mat_of(mi)) else { continue };
        let Some(uv) = mesh.layout.iter().find(|a| a.name == 4) else { continue };
        if mesh.vbo_abs == 0 || mesh.stride == 0 || !seen.insert((mesh.vbo_abs, mesh.vertex_count)) {
            continue;
        }
        let (u_off, u_fmt) = (uv.offset as usize, uv.format);
        let scale = if uv.scale == 0.0 { 1.0 } else { uv.scale };
        for vi in 0..(mesh.vertex_count as usize).min(mesh.uvs.len()) {
            let [ou, ov] = mesh.uvs[vi];
            let Some(e) = list.iter().find(|e| (e[0] - ou).abs() < 1e-3 && (e[1] - ov).abs() < 1e-3) else { continue };
            let (nu, nv) = (ou + e[2], ov + e[3]);
            let base = mesh.vbo_abs as usize + vi * mesh.stride as usize + u_off;
            let q = |v: f64, lo: f64, hi: f64| (v / scale).round_ties_even().clamp(lo, hi);
            match u_fmt {
                2 => {
                    if base + 4 > out.len() {
                        break;
                    }
                    out[base..base + 2].copy_from_slice(&(q(nu, -32768.0, 32767.0) as i16).to_le_bytes());
                    out[base + 2..base + 4].copy_from_slice(&(q(nv, -32768.0, 32767.0) as i16).to_le_bytes());
                }
                3 => {
                    if base + 8 > out.len() {
                        break;
                    }
                    put_f32(&mut out, base, nu);
                    put_f32(&mut out, base + 4, nv);
                }
                1 => {
                    if base + 2 > out.len() {
                        break;
                    }
                    out[base] = q(nu, 0.0, 255.0) as u8;
                    out[base + 1] = q(nv, 0.0, 255.0) as u8;
                }
                0 => {
                    if base + 2 > out.len() {
                        break;
                    }
                    out[base] = q(nu, -128.0, 127.0) as i8 as u8;
                    out[base + 1] = q(nv, -128.0, 127.0) as i8 as u8;
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------- 2D sheet tiles

/// `map2d.apply_sheet_tiles`: tiles ({"kind": rgb|rgba, "col", "row", "size", "rgba": hex}) drawn into every
/// time-of-day sheet of that kind in the map's .bch, re-encoded in place. Returns the bytes and the sheet names.
pub fn apply_sheet_tiles(raw: &[u8], bg: &str, tiles: &[Py]) -> R<(Vec<u8>, Vec<String>)> {
    let images = BchParser::new(raw, None)?.extract_textures()?;
    let mut out = raw.to_vec();
    let mut done = vec![];
    for info in crate::bch_edit::texture_infos(raw).map_err(|e| format!("{e:?}"))? {
        let lname = info.name.to_lowercase();
        let Some(kind) = ["rgba", "rgb"].into_iter().find(|k| lname.starts_with(&format!("{bg}_{k}_").to_lowercase())) else { continue };
        let mine: Vec<&Py> = tiles.iter().filter(|t| t.get("kind").and_then(|v| v.as_str()) == Some(kind)).collect();
        if mine.is_empty() || info.width <= 16 {
            continue;
        }
        let img = &images.iter().find(|(n, _)| *n == info.name).ok_or_else(|| format!("KeyError: '{}'", info.name))?.1;
        let mut px = img.rgba.clone();
        let (iw, ih) = (img.w, img.h);
        let want = if kind == "rgb" { 16 } else { 8 };
        for t in mine {
            let int = |k: &str| t.get(k).and_then(crate::text::py_int).ok_or_else(|| format!("KeyError: '{k}'"));
            let size = int("size")?;
            if size != want {
                return Err(format!("{kind} tiles are {want} px, not {size}"));
            }
            let (col, row) = (int("col")?, int("row")?);
            let hex = t.get("rgba").and_then(|v| v.as_str()).ok_or("KeyError: 'rgba'")?;
            let bytes: Vec<u8> = (0..hex.len() / 2).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)).collect::<Result<_, _>>().map_err(|_| "non-hexadecimal number found in fromhex() arg".to_string())?;
            let s = size as usize;
            if bytes.len() != s * s * 4 {
                return Err(format!("tile ({col}, {row}): {} bytes of pixels, expected {}", bytes.len(), s * s * 4));
            }
            let (x, y) = (col * size, row * size);
            if x < 0 || y < 0 || x as usize + s > iw || y as usize + s > ih {
                return Err(format!("tile ({col}, {row}) lies outside the {iw}x{ih} sheet {}", info.name));
            }
            for r in 0..s {
                let d = ((y as usize + r) * iw + x as usize) * 4;
                px[d..d + s * 4].copy_from_slice(&bytes[r * s * 4..(r + 1) * s * 4]);
            }
        }
        let encoded = crate::bch_edit::encode_for_info(&info, iw, ih, &px).map_err(|e| format!("{e:?}"))?;
        if encoded.len() as u64 > info.available {
            return Err(format!("{}: encoded sheet is {} bytes, only {} available", info.name, encoded.len(), info.available));
        }
        let o = info.offset as usize;
        out[o..o + encoded.len()].copy_from_slice(&encoded);
        done.push(info.name.clone());
    }
    if done.is_empty() {
        return Err(format!("no tile sheet of {bg} takes these tiles"));
    }
    Ok((out, done))
}

// ---------------------------------------------------------------------------------------------- day cycle

/// The 24h colour edits of `editor_projects/day_cycle.json` into level_3dBGTime / level_3dCharaTime
/// (preset 0..6 and its +7 twin; preset 2 also writes 3 and 10). None when the file has no entries.
pub fn apply_day_cycle(doc: &Py, bg: &[u8], chara: &[u8]) -> Option<(Vec<u8>, Vec<u8>, usize)> {
    let entries = doc.get("entries").and_then(|e| e.as_list()).filter(|e| !e.is_empty())?;
    let (mut bg_buf, mut ch_buf) = (bg.to_vec(), chara.to_vec());
    for e in entries {
        let p = e.get("preset").and_then(crate::text::py_int).unwrap_or(-1);
        let ph = e.get("phase").and_then(crate::text::py_int).unwrap_or(-1);
        if !((0..7).contains(&p) && (0..4).contains(&ph)) {
            continue;
        }
        let mut targets = vec![p, p + 7];
        if p == 2 {
            targets.extend([3, 10]);
        }
        let put3 = |buf: &mut Vec<u8>, at: usize, key: &str| {
            if let Some(v) = nums(e.get(key)).filter(|v| v.len() >= 3) {
                for k in 0..3 {
                    put_f32(buf, at + 4 * k, v[k]);
                }
            }
        };
        for tp in targets {
            let b_off = 0x2C + ((tp * 72 + ph * 18) * 4) as usize;
            if b_off + 48 <= bg_buf.len() {
                for (key, f) in [("bg_main_amb", 0), ("bg_main_dif", 3), ("bg_area_amb", 6), ("bg_area_dif", 9)] {
                    put3(&mut bg_buf, b_off + 4 * f, key);
                }
            }
            let c_off = 0x2C + ((tp * 24 + ph * 6) * 4) as usize;
            if c_off + 24 <= ch_buf.len() {
                for (key, f) in [("chara_amb", 0), ("chara_dif", 3)] {
                    put3(&mut ch_buf, c_off + 4 * f, key);
                }
            }
        }
    }
    Some((bg_buf, ch_buf, entries.len()))
}

// ---------------------------------------------------------------------------------------------- effect2d

fn retail_models(root: &Path) -> std::path::PathBuf {
    root.join("game_data").join("romfs").join("2d").join("model")
}
pub(crate) fn effect_out(root: &Path) -> std::path::PathBuf {
    root.join("editor_projects").join("effects2d")
}
fn registry_path(root: &Path) -> std::path::PathBuf {
    root.join("editor_projects").join("effects2d.json")
}

/// `effect2d.registry()`: sheet -> {stem, base, png, speed, alpha, bspa_custom}.
pub fn registry(root: &Path) -> Py {
    crate::json::load_file(&registry_path(root)).ok().filter(|d| matches!(d, Py::Dict(_))).unwrap_or_else(Py::dict)
}

/// `effect2d.stage`: copy the registered sheets (all, or `only`) into `mod_dir/romfs/2d/model/`.
pub fn stage_effects(root: &Path, mod_dir: &Path, only: Option<&[String]>) -> R<Vec<std::path::PathBuf>> {
    let mut out = vec![];
    for (name, _) in registry(root).items() {
        if only.is_some_and(|o| !o.contains(name)) {
            continue;
        }
        let src = effect_out(root).join(format!("{name}.pack"));
        if src.is_file() {
            let dst = mod_dir.join("romfs").join("2d").join("model").join(format!("{name}.pack"));
            std::fs::create_dir_all(dst.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::copy(&src, &dst).map_err(|e| e.to_string())?;
            out.push(dst);
        }
    }
    Ok(out)
}

fn bspa_arr(d: &[u8], at: usize) -> R<(usize, usize)> {
    let n = u32_at(d, at)? as usize;
    let rel = u32_at(d, at + 4)? as usize;
    Ok((n, if n > 0 { at + 4 + rel } else { 0 }))
}

/// `effect2d.retime`: key times and loop lengths / speed, alpha keys * alpha.
pub fn retime(bspa: &[u8], speed: f64, alpha: f64) -> R<Vec<u8>> {
    let mut d = bspa.to_vec();
    let t = |v: u32| ((v as f64) / speed).round_ties_even().max(0.0) as u32;
    let put = |d: &mut Vec<u8>, o: usize, v: u32| d[o..o + 4].copy_from_slice(&v.to_le_bytes());
    let (n, a) = bspa_arr(&d, 0x2C)?;
    for i in 0..n {
        let an = a + 28 * i;
        for off in [8, 0x10] {
            let v = t(u32_at(&d, an + off)?).max(1);
            put(&mut d, an + off, v);
        }
        let (nl, la) = bspa_arr(&d, an)?;
        for j in 0..nl {
            let l = la + 68 * j;
            for (off, size) in [(0x00, 24), (0x08, 12), (0x10, 12), (0x18, 8), (0x20, 12)] {
                let (k, at) = bspa_arr(&d, l + off)?;
                for e in 0..k {
                    let v = t(u32_at(&d, at + size * e)?);
                    put(&mut d, at + size * e, v);
                    if off == 0x20 {
                        let f = f32_at(&d, at + size * e + 8)? as f64;
                        put_f32(&mut d, at + size * e + 8, (f * alpha).clamp(0.0, 1.0));
                    }
                }
            }
        }
    }
    Ok(d)
}

/// `map2d.parse_bspa` as JSON (what sprites2d.json "anims" holds).
pub fn parse_bspa(d: &[u8]) -> R<Py> {
    let r3 = |v: f32| Py::Float(crate::level_tools::py_round(v as f64, 3));
    let mut anims = vec![];
    let (n, a) = bspa_arr(d, 0x2C)?;
    for i in 0..n {
        let an = a + 28 * i;
        let (nl, la) = bspa_arr(d, an)?;
        let length = u32_at(d, an + 8)?;
        let mut layers = vec![];
        for j in 0..nl {
            let l = la + 68 * j;
            let mut frames = vec![];
            let (k, at) = bspa_arr(d, l)?;
            for e in 0..k {
                let o = at + 24 * e;
                let tm = u32_at(d, o)? as i64;
                let h: Vec<i64> = (0..6).map(|q| u16_at(d, o + 4 + 2 * q).map(|v| v as i64)).collect::<R<_>>()?;
                let (fx, fy, rot) = (d[o + 16] as i64, d[o + 17] as i64, d[o + 20] as i64);
                let mut f: Vec<Py> = std::iter::once(tm).chain(h).map(Py::Int).collect();
                if rot != 0 || fx != 0 || fy != 0 {
                    f.push(Py::Int((rot & 3) | ((fx & 1) << 2) | ((fy & 1) << 3)));
                }
                frames.push(Py::List(f));
            }
            let pairs = |off: usize| -> R<Vec<Py>> {
                let (k, at) = bspa_arr(d, l + off)?;
                (0..k).map(|e| Ok(Py::List(vec![Py::Int(u32_at(d, at + 12 * e)? as i64), r3(f32_at(d, at + 12 * e + 4)?), r3(f32_at(d, at + 12 * e + 8)?)]))).collect()
            };
            let offset = pairs(0x08)?;
            let scale = pairs(0x10)?;
            let (k, at) = bspa_arr(d, l + 0x18)?;
            let order: Vec<Py> = (0..k).map(|e| Ok(Py::List(vec![Py::Int(u32_at(d, at + 8 * e)? as i64), Py::Int(d[at + 8 * e + 5] as i64)]))).collect::<R<_>>()?;
            let (k, at) = bspa_arr(d, l + 0x20)?;
            let mut akeys = vec![];
            for e in 0..k {
                akeys.push((u32_at(d, at + 12 * e)? as i64, d[at + 12 * e + 4], f32_at(d, at + 12 * e + 8)?));
            }
            let alpha: Vec<Py> = akeys.iter().map(|(t, _, v)| Py::List(vec![Py::Int(*t), Py::Int(1), r3(*v)])).collect();
            let blend = akeys.iter().find(|(_, _, v)| *v > 0.0).map(|k| k.1).or(akeys.first().map(|k| k.1)).unwrap_or(0);
            let parent = u16_at(d, l + 0x38)? as usize;
            let mut layer = Py::dict();
            layer.set("frames", Py::List(frames)).set("add", blend == 2);
            if parent != 0xFFFF && parent < nl {
                layer.set("parent", parent);
            }
            for (name, v) in [("offset", offset), ("scale", scale), ("order", order), ("alpha", alpha)] {
                if !v.is_empty() {
                    layer.set(name, Py::List(v));
                }
            }
            layers.push(layer);
        }
        let mut anim = Py::dict();
        anim.set("len", length).set("layers", Py::List(layers));
        anims.push(anim);
    }
    Ok(Py::List(anims))
}

/// `effect2d.refresh_sprites2d`: sprites2d.json "anims" with the custom sheets' own (retimed) animations.
pub fn refresh_sprites2d(root: &Path) -> R<()> {
    let path = root.join("game_assets").join("maps").join("sprites2d.json");
    let mut doc = crate::json::load_file(&path).unwrap_or_else(|_| {
        let mut d = Py::dict();
        d.set("format", "DQXI_SPRITES2D");
        d
    });
    let Some(anims) = doc.get("anims").filter(|a| truthy(a)).cloned() else {
        // the stems' animations come from the full map2d export; nothing to add them to
        return Ok(());
    };
    let retail = retail_models(root);
    let mut stems = Py::dict();
    for (k, v) in anims.items() {
        let custom = k.chars().last().is_some_and(|c| c.is_alphabetic())
            && anims.contains(&k[..k.len() - 1])
            && !retail.join(format!("{k}.pack")).is_file();
        if !custom {
            stems.set(k, v.clone());
        }
    }
    let models = root.join("game_data").join("packs").join("2d").join("model");
    for (name, entry) in registry(root).items() {
        if !entry.get("bspa_custom").is_some_and(truthy) {
            continue;
        }
        let Some(bspa) = std::fs::read_dir(models.join(name)).ok().and_then(|rd| {
            let mut v: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bspa"))).collect();
            v.sort();
            v.into_iter().next()
        }) else {
            continue;
        };
        let mut parsed = parse_bspa(&std::fs::read(&bspa).map_err(|e| e.to_string())?)?;
        let stem = entry.get("stem").and_then(|s| s.as_str()).unwrap_or("");
        if let (Some(base), Py::List(list)) = (stems.get(stem).and_then(|b| b.as_list()).map(|b| b.to_vec()), &mut parsed) {
            for (a, b) in list.iter_mut().zip(base.iter()) {
                let blayers = b.get("layers").and_then(|l| l.as_list()).map(|l| l.to_vec()).unwrap_or_default();
                if let Some(Py::List(la)) = a.get_mut("layers") {
                    for (x, y) in la.iter_mut().zip(blayers.iter()) {
                        if let Some(add) = y.get("add") {
                            x.set("add", add.clone());
                        }
                    }
                }
            }
        }
        stems.set(name, parsed);
    }
    doc.set("anims", stems);
    crate::extract::write_text(&path, &crate::json::dumps_compact(&doc, true)).map_err(|e| e.to_string())
}

/// `effect2d.build_pack`: the base pack's layout with these members (names, hashes, CRC at +0x14 recomputed).
fn build_pack(base: &[u8], members: &[(String, Vec<u8>)]) -> R<Vec<u8>> {
    let p = crate::pack::Pack::parse(base)?;
    if p.entries.len() != members.len() {
        return Err("member count differs from the base pack".into());
    }
    let mut headers = vec![];
    let mut hashes = vec![];
    for (e, (name, _)) in p.entries.iter().zip(members) {
        let mut raw = p.raw[e.payload_offset - e.header_size as usize..e.payload_offset].to_vec();
        let field = raw.len() - 8;
        if name.len() >= field {
            return Err(format!("member name {name} too long for the entry header"));
        }
        raw.truncate(8);
        raw.extend_from_slice(name.as_bytes());
        raw.resize(8 + field, 0);
        headers.push(raw);
        hashes.extend_from_slice(&crate::pack::fnv1_64(name).to_le_bytes());
    }
    let datas: Vec<Vec<u8>> = members.iter().map(|(_, d)| d.clone()).collect();
    let mut out = p.relayout_with(&datas, Some(&headers), Some(&hashes));
    let mut crc = flate2::Crc::new();
    crc.update(&out[0x18..]);
    let sum = crc.sum();
    out[0x14..0x18].copy_from_slice(&sum.to_le_bytes());
    if p.compressed { crate::pack::compress_paca(&out) } else { Ok(out) }
}

/// `effect2d.new_sheet`: a new sheet letter of `stem` with the PNG as its picture (re-encoded to the base
/// texture's size and format), optionally retimed / dimmed; writes the pack, the member mirrors, the preview
/// picture and the registry, then refreshes sprites2d.json. Returns {sheet, variant, pack, texture}.
pub fn new_sheet(root: &Path, stem: &str, png: &Path, base: Option<&str>, speed: f64, alpha: f64) -> R<Py> {
    let base = base.map(str::to_string).unwrap_or_else(|| format!("{stem}a"));
    let base_pack = retail_models(root).join(format!("{base}.pack"));
    if !base_pack.is_file() {
        return Err(format!("no retail sheet {base}"));
    }
    let reg = registry(root);
    let name = "abcdefghijklmnopqrstuvwxyz"
        .chars()
        .map(|c| format!("{stem}{c}"))
        .find(|n| !retail_models(root).join(format!("{n}.pack")).is_file() && !reg.contains(n))
        .ok_or_else(|| format!("no free sheet letter left for {stem}"))?;
    let base_bytes = std::fs::read(&base_pack).map_err(|e| e.to_string())?;
    let p = crate::pack::Pack::parse(&base_bytes)?;
    let bch_i = p.entries.iter().position(|e| e.name.ends_with(".bch")).ok_or("StopIteration: no .bch member")?;
    let bspa_i = p.entries.iter().position(|e| e.name.ends_with(".bspa")).ok_or("StopIteration: no .bspa member")?;
    let bch0 = p.data(&p.entries[bch_i]).to_vec();
    let mut old = base.as_bytes().to_vec();
    if !bch0.windows(old.len()).any(|w| w == old.as_slice()) {
        return Err(format!("{base}.bch does not name itself"));
    }
    old.push(0);
    let mut new = name.as_bytes().to_vec();
    new.push(0);
    if old.len() != new.len() {
        return Err("the new sheet name must have the base name's length".into());
    }
    let mut bch = bch0.clone();
    let mut i = 0;
    while i + old.len() <= bch.len() {
        if bch[i..i + old.len()] == old[..] {
            bch[i..i + old.len()].copy_from_slice(&new);
            i += old.len();
        } else {
            i += 1;
        }
    }
    let infos = crate::bch_edit::texture_infos(&bch).map_err(|e| format!("{e:?}"))?;
    let info = infos.iter().find(|t| t.name == name).ok_or_else(|| format!("StopIteration: texture {name}"))?.clone();
    let (w, h, px) = crate::texture_write::read_png_rgba(png)?;
    let img = crate::pil::resize_nearest(&crate::pil::Img::rgba(w, h, px), info.width as usize, info.height as usize);
    let out_dir = effect_out(root);
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let fitted = out_dir.join(format!("{name}.png"));
    crate::png_out::write_rgba(&fitted, img.w as u32, img.h as u32, &img.px, &[])?;
    let bch = crate::bch_edit::replace_texture(&bch, &name, &fitted, false).map_err(|e| format!("{e:?}"))?;
    let bspa0 = p.data(&p.entries[bspa_i]).to_vec();
    let bspa = if speed == 1.0 && alpha == 1.0 { bspa0.clone() } else { retime(&bspa0, speed, alpha)? };
    let members: Vec<(String, Vec<u8>)> = p
        .entries
        .iter()
        .enumerate()
        .map(|(k, e)| if k == bch_i { (format!("{name}.bch"), bch.clone()) } else { (e.name.clone(), bspa.clone()) })
        .collect();
    let built = build_pack(&base_bytes, &members)?;
    let pack_out = out_dir.join(format!("{name}.pack"));
    std::fs::write(&pack_out, &built).map_err(|e| e.to_string())?;
    let folder = root.join("game_data").join("packs").join("2d").join("model").join(&name);
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    std::fs::write(folder.join(format!("{name}.bch")), &bch).map_err(|e| e.to_string())?;
    std::fs::write(folder.join(&p.entries[bspa_i].name), &bspa).map_err(|e| e.to_string())?;
    let sprites = root.join("game_assets").join("textures").join("2d_sprites");
    std::fs::create_dir_all(&sprites).map_err(|e| e.to_string())?;
    crate::png_out::write_rgba(&sprites.join(format!("{name}.png")), img.w as u32, img.h as u32, &img.px, &[])?;
    let mut reg = reg;
    let mut e = Py::dict();
    e.set("stem", stem)
        .set("base", base.as_str())
        .set("png", png.to_string_lossy().as_ref())
        .set("speed", speed)
        .set("alpha", alpha)
        .set("bspa_custom", bspa != bspa0);
    reg.set(&name, e);
    crate::extract::write_text(&registry_path(root), &crate::json::dumps_indent1(&reg)).map_err(|e| e.to_string())?;
    refresh_sprites2d(root)?;
    let mut r = Py::dict();
    r.set("sheet", name.as_str())
        .set("variant", (name.as_bytes()[name.len() - 1] - b'a') as i64)
        .set("pack", pack_out.to_string_lossy().as_ref())
        .set("texture", info.format.name());
    Ok(r)
}

/// `python -m tools.effect2d new|stage|list` in process.
pub fn run_cli(root: &Path, args: &[String]) -> crate::tools::ToolOut {
    let fail = |m: String| crate::tools::ToolOut { code: 1, stdout: String::new(), stderr: format!("{m}\n") };
    let ok = |s: String| crate::tools::ToolOut { code: 0, stdout: format!("{s}\n"), stderr: String::new() };
    let flag = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    match args.first().map(String::as_str) {
        Some("new") => {
            let (Some(stem), Some(png)) = (flag("--stem"), flag("--png")) else { return fail("usage: effect2d new --stem S --png P [--from B] [--speed X] [--alpha A]".into()) };
            let speed = flag("--speed").and_then(|v| v.parse().ok()).unwrap_or(1.0);
            let alpha = flag("--alpha").and_then(|v| v.parse().ok()).unwrap_or(1.0);
            let png = std::path::absolute(root.join(&png)).unwrap_or_else(|_| png.clone().into());
            match new_sheet(root, &stem, &png, flag("--from").as_deref(), speed, alpha) {
                Ok(r) => ok(crate::json::dumps_compact(&r, true)),
                Err(e) => fail(e),
            }
        }
        Some("stage") => {
            let m = flag("--mod").map(|m| root.join(m)).unwrap_or_else(|| root.join("mod"));
            match stage_effects(root, &m, None) {
                Ok(v) => ok(crate::json::dumps_compact(&Py::List(v.iter().map(|p| Py::Str(p.to_string_lossy().into_owned())).collect()), true)),
                Err(e) => fail(e),
            }
        }
        Some("list") => ok(crate::json::dumps_indent1(&registry(root))),
        _ => fail("usage: effect2d new|stage|list".into()),
    }
}
