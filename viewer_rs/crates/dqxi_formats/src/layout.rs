//! NW4C BFLYT / BFLAN to JSON. Port of `parse_bflyt` / `parse_bflan` in `tools/layout_tool.py`
//! and the writer side (pane edits, add pane, rebuild; RP3c) at the end.

use crate::json::Py;
use crate::pack::ascii_replace;

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// Little-endian reads that fail like `struct.unpack_from` (out of range -> error).
struct Rd<'a>(&'a [u8]);

impl Rd<'_> {
    fn bytes(&self, o: usize, n: usize) -> Result<&[u8], String> {
        self.0.get(o..o + n).ok_or_else(|| format!("unpack requires a buffer of {} bytes at offset {o}", n))
    }
    fn u8(&self, o: usize) -> Result<u8, String> {
        Ok(self.bytes(o, 1)?[0])
    }
    fn u16(&self, o: usize) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.bytes(o, 2)?.try_into().unwrap()))
    }
    fn u32(&self, o: usize) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.bytes(o, 4)?.try_into().unwrap()))
    }
    fn f32(&self, o: usize) -> Result<f32, String> {
        Ok(f32::from_le_bytes(self.bytes(o, 4)?.try_into().unwrap()))
    }
}

/// Python `data[a:b]` with clamping (b may be "len - 1" from a failed `find`).
fn py_slice(d: &[u8], a: usize, b: isize) -> &[u8] {
    let len = d.len() as isize;
    let b = if b < 0 { (len + b).max(0) } else { b.min(len) } as usize;
    let a = a.min(d.len());
    if a >= b { &[] } else { &d[a..b] }
}

/// `sec.find(b"\0", start)` as Python returns it (-1 when absent).
fn find_nul(d: &[u8], start: usize) -> isize {
    if start >= d.len() {
        return -1;
    }
    d[start..].iter().position(|&b| b == 0).map_or(-1, |p| (start + p) as isize)
}

/// `bytes.decode("utf-16-le", "replace")`.
fn utf16_replace(b: &[u8]) -> String {
    let units: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let mut s = String::from_utf16_lossy(&units);
    if b.len() % 2 == 1 {
        s.push('\u{FFFD}');
    }
    s
}

fn sections(data: &[u8], magic: &[u8; 4], kind: &str) -> Result<(u32, Vec<([u8; 4], Vec<u8>)>), String> {
    if data.len() < 4 || &data[..4] != magic {
        return Err(format!("Invalid {kind} header (expected {})", String::from_utf8_lossy(magic)));
    }
    let r = Rd(data);
    let hsize = r.u16(6)? as usize;
    let version = r.u32(8)?;
    let nsec = r.u16(0x10)? as usize;
    let mut p = hsize;
    let mut out = Vec::with_capacity(nsec);
    for _ in 0..nsec {
        let m: [u8; 4] = r.bytes(p, 4)?.try_into().unwrap();
        let sz = r.u32(p + 4)? as usize;
        out.push((m, py_slice(data, p, (p + sz) as isize).to_vec()));
        p += sz;
    }
    Ok((version, out))
}

fn raw_sections(secs: &[([u8; 4], Vec<u8>)]) -> Py {
    Py::List(
        secs.iter()
            .map(|(m, s)| {
                let mut d = Py::dict();
                d.set("magic", ascii_replace(m));
                d.set("size", s.len());
                d.set("payload_hex", hex(s.get(8..).unwrap_or(&[])));
                d
            })
            .collect(),
    )
}

fn name_list(sec: &[u8]) -> Result<Vec<Py>, String> {
    let r = Rd(sec);
    let cnt = r.u16(8)? as usize;
    let mut out = Vec::with_capacity(cnt);
    for i in 0..cnt {
        let o = r.u32(12 + i * 4)? as usize;
        let s_pos = 12 + o;
        let end = find_nul(sec, s_pos);
        out.push(Py::Str(ascii_replace(py_slice(sec, s_pos, end))));
    }
    Ok(out)
}

pub fn parse_bflyt(data: &[u8]) -> Result<Py, String> {
    let (version, secs) = sections(data, b"FLYT", "BFLYT")?;
    let mut layout = Py::dict();
    let mut textures = Vec::new();
    let mut fonts = Vec::new();
    let mut panes = Vec::new();
    for (m, sec) in &secs {
        let r = Rd(sec);
        match m {
            b"lyt1" => {
                layout = Py::dict();
                layout.set("origin", r.u8(8)?);
                layout.set("width", r.f32(12)?);
                layout.set("height", r.f32(16)?);
            }
            b"txl1" => textures = name_list(sec)?,
            b"fnl1" => fonts = name_list(sec)?,
            b"pan1" | b"pic1" | b"txt1" | b"wnd1" | b"bnd1" | b"prt1" => {
                let name_raw = py_slice(sec, 0x0C, 0x24);
                let name = ascii_replace(&name_raw[..name_raw.iter().position(|&b| b == 0).unwrap_or(name_raw.len())]);
                let ud = py_slice(sec, 0x24, 0x2C);
                let ud_end = ud.iter().rposition(|&b| b != 0).map_or(0, |p| p + 1);
                let f = |o: usize| r.f32(o);
                let mut pane = Py::dict();
                pane.set("type", ascii_replace(m));
                pane.set("name", name);
                pane.set("user_data", ascii_replace(&ud[..ud_end]));
                pane.set("translate", vec![f(0x2C)?, f(0x30)?, f(0x34)?]);
                pane.set("rotate", vec![f(0x38)?, f(0x3C)?, f(0x40)?]);
                pane.set("scale", vec![f(0x44)?, f(0x48)?]);
                pane.set("size", vec![f(0x4C)?, f(0x50)?]);
                pane.set("raw_header_hex", hex(py_slice(sec, 0, 0x54)));
                if m == b"txt1" {
                    let buf_bytes = r.u16(0x54)?;
                    let str_bytes = r.u16(0x56)? as usize;
                    let _mat = r.u16(0x58)?;
                    let font_idx = r.u16(0x5A)?;
                    let _align = r.u8(0x5C)?;
                    let _flags = r.u8(0x5D)?;
                    let _italic = r.f32(0x60)?;
                    let toff = r.u32(0x64)? as usize;
                    let (top, bot) = (r.u32(0x68)?, r.u32(0x6C)?);
                    let (fsx, fsy) = (r.f32(0x70)?, r.f32(0x74)?);
                    let (cspace, lspace) = (r.f32(0x78)?, r.f32(0x7C)?);
                    let tid_off = r.u32(0x80)? as usize;
                    let raw_text = py_slice(sec, toff, (toff + str_bytes.saturating_sub(2)) as isize);
                    let mut text_id = String::new();
                    if tid_off != 0 {
                        let e = find_nul(sec, tid_off);
                        text_id = ascii_replace(py_slice(sec, tid_off, e));
                    }
                    pane.set("text", utf16_replace(raw_text));
                    pane.set("text_id", text_id);
                    pane.set("buffer_bytes", buf_bytes);
                    pane.set("font_index", font_idx);
                    pane.set("font_size", vec![fsx, fsy]);
                    pane.set("char_space", cspace);
                    pane.set("line_space", lspace);
                    pane.set("colors", vec![format!("0x{top:08X}"), format!("0x{bot:08X}")]);
                }
                panes.push(pane);
            }
            _ => {}
        }
    }
    let mut out = Py::dict();
    out.set("format", "BFLYT");
    out.set("version", format!("0x{version:08X}"));
    out.set("raw_size", data.len());
    out.set("layout", layout);
    out.set("textures", Py::List(textures));
    out.set("fonts", Py::List(fonts));
    out.set("panes_count", panes.len());
    out.set("panes", Py::List(panes));
    out.set("raw_sections", raw_sections(&secs));
    Ok(out)
}

pub fn parse_bflan(data: &[u8]) -> Result<Py, String> {
    let (version, secs) = sections(data, b"FLAN", "BFLAN")?;
    let mut tags = Vec::new();
    let mut anim = Py::dict();
    for (m, sec) in &secs {
        let r = Rd(sec);
        match m {
            b"pat1" => {
                let count = r.u16(8)? as usize;
                let n = count.min(sec.len().saturating_sub(12) / 4);
                for i in 0..n {
                    let sp = r.u32(12 + i * 4)? as usize;
                    if sp < sec.len() {
                        let mut end = find_nul(sec, sp);
                        if end == -1 {
                            end = sec.len() as isize;
                        }
                        let (mut s_frame, mut e_frame) = (0u16, 0u16);
                        if 0x14 + 4 <= sec.len() {
                            s_frame = r.u16(0x14)?;
                            e_frame = r.u16(0x16)?;
                        }
                        let mut t = Py::dict();
                        t.set("name", ascii_replace(py_slice(sec, sp, end)));
                        t.set("start", s_frame);
                        t.set("end", e_frame);
                        tags.push(t);
                    }
                }
            }
            b"pai1" => {
                anim = Py::dict();
                anim.set("frames", r.u16(8)?);
                anim.set("flags", r.u8(10)?);
            }
            _ => {}
        }
    }
    let mut out = Py::dict();
    out.set("format", "BFLAN");
    out.set("version", format!("0x{version:08X}"));
    out.set("raw_size", data.len());
    out.set("anim", anim);
    out.set("tags", Py::List(tags));
    out.set("raw_sections", raw_sections(&secs));
    Ok(out)
}

// ---------------------------------------------------------------------------------------------- writer (RP3c)
// Port of `apply_pane_edits`, `complete`, `add_pane`, `build_bflyt`, `build_bflan` and `set_pane_fields` in
// tools/layout_tool.py. A layout is rebuilt from its raw section payloads; the readable pane list is laid over them.

pub const PANE_MAGICS: [&str; 6] = ["pan1", "pic1", "txt1", "wnd1", "bnd1", "prt1"];
/// Payload offsets (the 8-byte section header excluded).
const PANE_FIELDS: [(&str, usize); 4] = [("translate", 0x24), ("rotate", 0x30), ("scale", 0x3C), ("size", 0x44)];

/// Python `bytes.fromhex`.
pub fn from_hex(s: &str) -> Result<Vec<u8>, String> {
    let t: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    if t.len() % 2 != 0 {
        return Err("non-hexadecimal number found in fromhex() arg".into());
    }
    t.chunks(2)
        .map(|p| {
            let h = std::str::from_utf8(p).map_err(|_| "non-hexadecimal number found in fromhex() arg".to_string())?;
            u8::from_str_radix(h, 16).map_err(|_| "non-hexadecimal number found in fromhex() arg".to_string())
        })
        .collect()
}

fn is_pane(s: &Py) -> bool {
    s.get("magic").and_then(|m| m.as_str()).is_some_and(|m| PANE_MAGICS.contains(&m))
}

fn put_u16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}

fn put_u32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

fn put_f32s(b: &mut [u8], o: usize, vals: &[f64]) -> Result<(), String> {
    if o + 4 * vals.len() > b.len() {
        return Err(format!("pack_into requires a buffer of at least {} bytes", o + 4 * vals.len()));
    }
    for (i, v) in vals.iter().enumerate() {
        b[o + 4 * i..o + 4 * i + 4].copy_from_slice(&(*v as f32).to_le_bytes());
    }
    Ok(())
}

fn u16_at(b: &[u8], o: usize) -> Result<u16, String> {
    b.get(o..o + 2).map(|x| u16::from_le_bytes([x[0], x[1]])).ok_or_else(|| format!("unpack_from requires a buffer of at least {} bytes", o + 2))
}

fn u32_at(b: &[u8], o: usize) -> Result<u32, String> {
    b.get(o..o + 4).map(|x| u32::from_le_bytes(x.try_into().unwrap())).ok_or_else(|| format!("unpack_from requires a buffer of at least {} bytes", o + 4))
}

fn utf16le(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

fn pane_name_repr(p: &Py) -> String {
    match p.get("name") {
        Some(Py::Str(s)) => crate::bxon_grow::py_repr_str(s),
        _ => "None".into(),
    }
}

/// `apply_pane_edits`: write the pane list's transform / size / text into the raw section payloads. Returns warnings.
pub fn apply_pane_edits(d: &mut Py) -> Result<Vec<String>, String> {
    let panes: Vec<Py> = match d.get("panes") {
        Some(Py::List(l)) if !l.is_empty() => l.clone(),
        _ => return Ok(vec![]),
    };
    let Some(Py::List(raw)) = d.get_mut("raw_sections") else { return Ok(vec![]) };
    if raw.is_empty() {
        return Ok(vec![]);
    }
    let idx: Vec<usize> = (0..raw.len()).filter(|&i| is_pane(&raw[i])).collect();
    if idx.len() != panes.len() {
        return Ok(vec![format!("{} panes in JSON but {} pane sections in the file; pane edits were not written", panes.len(), idx.len())]);
    }
    let mut warnings = vec![];
    for (pane, &si) in panes.iter().zip(&idx) {
        let section = &mut raw[si];
        let mut payload = from_hex(section.get("payload_hex").and_then(|h| h.as_str()).unwrap_or(""))?;
        for (key, offset) in PANE_FIELDS {
            let Some(Py::List(values)) = pane.get(key) else { continue };
            if values.len() < 2 || offset + 12 > payload.len() {
                continue;
            }
            let n = if key == "scale" || key == "size" { 2 } else { 3 };
            if values.len() < n {
                return Err(format!("pack_into expected {} items for packing (got {})", n + 2, values.len() + 2));
            }
            let f: Vec<f64> = values[..n].iter().map(|v| v.as_float().ok_or_else(|| "float() argument must be a string or a real number".to_string())).collect::<Result<_, _>>()?;
            put_f32s(&mut payload, offset, &f)?;
        }
        let is_txt = section.get("magic").and_then(|m| m.as_str()) == Some("txt1");
        if let (true, Some(Py::Str(text))) = (is_txt, pane.get("text")) {
            let old_off = u32_at(&payload, 0x5C)? as usize;
            let buffer_bytes = u16_at(&payload, 0x4C)? as usize;
            let capacity = buffer_bytes.saturating_sub(2);
            let encoded = utf16le(text);
            let text_pos = if old_off >= 8 { old_off - 8 } else { old_off };
            if encoded.len() > capacity {
                if old_off == 0 || text_pos + buffer_bytes > payload.len() {
                    return Err(format!(
                        "pane {}: text is {} characters, the layout reserves {}, and the section does not describe a text buffer this tool can grow",
                        pane_name_repr(pane),
                        encoded.len() / 2,
                        capacity / 2
                    ));
                }
                let new_buffer = (encoded.len() + 2 + 3) & !3;
                if new_buffer <= buffer_bytes {
                    return Err(format!("pane {}: cannot grow the text buffer ({buffer_bytes} -> {new_buffer} bytes)", pane_name_repr(pane)));
                }
                let delta = new_buffer - buffer_bytes;
                let mut tid_off = u32_at(&payload, 0x78)? as usize;
                if tid_off >= old_off + buffer_bytes {
                    tid_off += delta;
                }
                let mut grown = payload[..text_pos].to_vec();
                grown.extend_from_slice(&encoded);
                grown.extend_from_slice(&[0, 0]);
                while grown.len() % 4 != 0 {
                    grown.push(0);
                }
                grown.extend_from_slice(&payload[text_pos + buffer_bytes..]);
                put_u32(&mut grown, 0x78, tid_off as u32);
                put_u16(&mut grown, 0x4C, new_buffer as u16);
                put_u16(&mut grown, 0x4E, (encoded.len() + 2) as u16);
                payload = grown;
                warnings.push(format!(
                    "pane {}: text grown from {} to {} characters (+{delta} bytes); the layout is no longer the retail size",
                    pane_name_repr(pane),
                    capacity / 2,
                    encoded.len() / 2
                ));
            } else if old_off != 0 && text_pos + capacity <= payload.len() {
                let mut new_text = encoded.clone();
                new_text.resize(capacity, 0);
                if payload[text_pos..text_pos + capacity] != new_text[..] {
                    payload[text_pos..text_pos + capacity].copy_from_slice(&new_text);
                    put_u16(&mut payload, 0x4E, (encoded.len() + 2) as u16);
                }
            }
        }
        section.set("payload_hex", hex(&payload));
    }
    Ok(warnings)
}

/// `complete`: `doc` with raw sections, taken from the original BFLYT (pane edits laid over it) when missing.
pub fn complete(doc: Py, original: &[u8]) -> Result<Py, String> {
    if doc.contains("raw_sections") {
        return Ok(doc);
    }
    let mut base = parse_bflyt(original)?;
    let edited: Vec<Py> = doc.get("panes").and_then(|p| p.as_list()).map(|l| l.to_vec()).unwrap_or_default();
    let names_a: Vec<Option<&Py>> = edited.iter().map(|p| p.get("name")).collect();
    let names_b: Vec<Option<Py>> = base.get("panes").and_then(|p| p.as_list()).unwrap_or(&[]).iter().map(|p| p.get("name").cloned()).collect();
    if names_a.len() != names_b.len() || names_a.iter().zip(&names_b).any(|(a, b)| a.cloned() != *b) {
        return Err("pane list differs from the original layout; add panes with `layout_tool add-pane` on the .bflyt so the JSON carries raw sections".into());
    }
    if let Some(Py::List(panes)) = base.get_mut("panes") {
        for (e, pane) in edited.iter().zip(panes.iter_mut()) {
            for key in ["translate", "rotate", "scale", "size", "text"] {
                if let (Some(v), true) = (e.get(key), pane.contains(key)) {
                    pane.set(key, v.clone());
                }
            }
        }
    }
    Ok(base)
}

/// `add_pane`: copy pane `source` under `new_name` as its next sibling (after its child block).
pub fn add_pane(d: &Py, source: &str, new_name: &str) -> Result<Py, String> {
    let raw_name = new_name.as_bytes();
    if raw_name.is_empty() || raw_name.len() > 23 || !new_name.is_ascii() {
        return Err(format!("pane name {} must be 1-23 ASCII characters", crate::bxon_grow::py_repr_str(new_name)));
    }
    let sections: Vec<Py> = d.get("raw_sections").and_then(|s| s.as_list()).ok_or("KeyError: 'raw_sections'")?.to_vec();
    let panes: Vec<Py> = d.get("panes").and_then(|s| s.as_list()).ok_or("KeyError: 'panes'")?.to_vec();
    if panes.iter().any(|p| p.get("name").and_then(|n| n.as_str()) == Some(new_name)) {
        return Err(format!("pane {} already exists", crate::bxon_grow::py_repr_str(new_name)));
    }
    let magic = |s: &Py| s.get("magic").and_then(|m| m.as_str()).unwrap_or("").to_string();
    let pane_rows: Vec<usize> = (0..sections.len()).filter(|&i| PANE_MAGICS.contains(&magic(&sections[i]).as_str())).collect();
    let matches: Vec<usize> = (0..pane_rows.len()).filter(|&k| panes.get(k).and_then(|p| p.get("name")).and_then(|n| n.as_str()) == Some(source)).collect();
    if matches.is_empty() {
        return Err(format!("no pane named {}", crate::bxon_grow::py_repr_str(source)));
    }
    if pane_rows.len() != panes.len() {
        return Err("pane list and pane sections disagree; re-parse the binary first".into());
    }
    let src = pane_rows[matches[0]];
    let mut copied = vec![sections[src].clone()];
    let mut end = src + 1;
    if end < sections.len() && magic(&sections[end]) == "usd1" {
        copied.push(sections[end].clone());
        end += 1;
    }
    if end < sections.len() && magic(&sections[end]) == "pas1" {
        let mut depth: i64 = 0;
        while end < sections.len() {
            depth += match magic(&sections[end]).as_str() {
                "pas1" => 1,
                "pae1" => -1,
                _ => 0,
            };
            end += 1;
            if depth == 0 {
                break;
            }
        }
    }
    let mut padded = raw_name.to_vec();
    padded.resize(24, 0);
    let mut payload = from_hex(copied[0].get("payload_hex").and_then(|h| h.as_str()).unwrap_or(""))?;
    if payload.len() < 0x1C {
        payload.resize(0x1C, 0);
    }
    payload.splice(0x04..0x1C, padded.iter().copied());
    copied[0].set("payload_hex", hex(&payload));
    let mut pane = panes[matches[0]].clone();
    pane.set("name", new_name);
    let head = from_hex(pane.get("raw_header_hex").and_then(|h| h.as_str()).unwrap_or(""))?;
    let mut nh = head[..0x0C.min(head.len())].to_vec();
    nh.extend_from_slice(&padded);
    nh.extend_from_slice(head.get(0x24..).unwrap_or(&[]));
    pane.set("raw_header_hex", hex(&nh));
    let insert_pane = pane_rows.iter().filter(|&&i| i < end).count();
    let mut out = d.clone();
    let mut secs = sections[..end].to_vec();
    secs.extend(copied);
    secs.extend_from_slice(&sections[end..]);
    let mut ps = panes[..insert_pane].to_vec();
    ps.push(pane);
    ps.extend_from_slice(&panes[insert_pane..]);
    let n = ps.len();
    out.set("raw_sections", Py::List(secs));
    out.set("panes", Py::List(ps));
    out.set("panes_count", n);
    Ok(out)
}

fn build_raw(d: &Py, magic: &[u8; 4]) -> Result<Vec<u8>, String> {
    let mut body = vec![];
    let mut nsec = 0u16;
    if let Some(secs) = d.get("raw_sections") {
        for s in secs.as_list().ok_or("raw_sections is not a list")? {
            let m = s.get("magic").and_then(|m| m.as_str()).ok_or("KeyError: 'magic'")?;
            if !m.is_ascii() {
                return Err(format!("'ascii' codec can't encode the magic {}", crate::bxon_grow::py_repr_str(m)));
            }
            let payload = from_hex(s.get("payload_hex").and_then(|h| h.as_str()).ok_or("KeyError: 'payload_hex'")?)?;
            let mut mb = m.as_bytes().to_vec();
            while mb.len() < 4 {
                mb.push(b' ');
            }
            body.extend_from_slice(&mb);
            body.extend_from_slice(&((payload.len() + 8) as u32).to_le_bytes());
            body.extend_from_slice(&payload);
            nsec = nsec.wrapping_add(1);
        }
    }
    let version = match d.get("version") {
        None => 0x0702_0100,
        Some(v) => crate::bxon::py_int16(v.as_str().ok_or("int() can't convert non-string with explicit base")?).ok_or("invalid version")? as u32,
    };
    let mut out = magic.to_vec();
    out.extend_from_slice(&0xFEFFu16.to_le_bytes());
    out.extend_from_slice(&0x14u16.to_le_bytes());
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&((0x14 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&nsec.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&body);
    Ok(out)
}

/// `build_bflyt`: pane edits applied (to `d`, like Python), then the sections concatenated. Returns the bytes and the
/// warnings of the pane edits.
pub fn build_bflyt(d: &mut Py) -> Result<(Vec<u8>, Vec<String>), String> {
    let warnings = apply_pane_edits(d)?;
    Ok((build_raw(d, b"FLYT")?, warnings))
}

/// `build_bflan`: the raw sections concatenated.
pub fn build_bflan(d: &Py) -> Result<Vec<u8>, String> {
    build_raw(d, b"FLAN")
}

/// Optional pane changes for `set_pane_fields`.
#[derive(Default)]
pub struct PaneFields<'a> {
    pub translate: Option<[f64; 3]>,
    pub size: Option<[f64; 2]>,
    pub visible: Option<bool>,
    pub origin: Option<u8>,
    pub uvs: Option<[f64; 8]>,
    pub new_name: Option<&'a str>,
}

/// `set_pane_fields`: update a pane both in `doc["panes"]` and in its raw section.
pub fn set_pane_fields(doc: &mut Py, name: &str, f: &PaneFields) -> Result<(), String> {
    let panes_n = doc.get("panes").and_then(|p| p.as_list()).map_or(0, |l| l.len());
    let idx: Vec<usize> = {
        let raw = doc.get("raw_sections").and_then(|r| r.as_list()).ok_or("KeyError: 'raw_sections'")?;
        (0..raw.len()).filter(|&i| is_pane(&raw[i])).collect()
    };
    if idx.len() != panes_n {
        return Err("BFLYT pane/section count mismatch".into());
    }
    for (k, &si) in idx.iter().enumerate() {
        let is_match = doc.get("panes").and_then(|p| p.as_list()).and_then(|l| l[k].get("name")).and_then(|n| n.as_str()) == Some(name);
        if !is_match {
            continue;
        }
        let Some(Py::List(raw)) = doc.get_mut("raw_sections") else { unreachable!() };
        let sec = &mut raw[si];
        let is_pic = sec.get("magic").and_then(|m| m.as_str()) == Some("pic1");
        let mut payload = from_hex(sec.get("payload_hex").and_then(|h| h.as_str()).unwrap_or(""))?;
        if let Some(t) = f.translate {
            put_f32s(&mut payload, 0x24, &t)?;
        }
        if let Some(s) = f.size {
            put_f32s(&mut payload, 0x44, &s)?;
        }
        if let Some(v) = f.visible {
            payload[0] = if v { payload[0] | 1 } else { payload[0] & !1 };
        }
        if let Some(o) = f.origin {
            payload[1] = o;
        }
        if let Some(n) = f.new_name {
            if n.is_empty() || n.len() > 23 || !n.is_ascii() {
                return Err("AssertionError".into());
            }
            let mut padded = n.as_bytes().to_vec();
            padded.resize(24, 0);
            payload.splice(0x04..0x1C, padded);
        }
        if let Some(uvs) = f.uvs {
            if !is_pic {
                return Err("AssertionError".into());
            }
            let at = payload.len() - 32;
            put_f32s(&mut payload, at, &uvs)?;
        }
        sec.set("payload_hex", hex(&payload));
        let Some(Py::List(panes)) = doc.get_mut("panes") else { unreachable!() };
        let pane = &mut panes[k];
        if let Some(t) = f.translate {
            pane.set("translate", Py::List(t.iter().map(|&v| Py::Float(v)).collect()));
        }
        if let Some(s) = f.size {
            pane.set("size", Py::List(s.iter().map(|&v| Py::Float(v)).collect()));
        }
        if let Some(n) = f.new_name {
            pane.set("name", n);
        }
        return Ok(());
    }
    Err(format!("pane {} not found in BFLYT", crate::bxon_grow::py_repr_str(name)))
}

#[cfg(test)]
mod writer_tests {
    use super::*;

    fn sample() -> Vec<u8> {
        // FLYT with lyt1 + pan1 "root" + pas1 + pic1 "a" + pae1
        let mut secs: Vec<(&[u8; 4], Vec<u8>)> = vec![(b"lyt1", vec![0; 0x14])];
        let pane = |name: &str, extra: usize| {
            let mut p = vec![0u8; 0x4C + extra];
            p[4..4 + name.len()].copy_from_slice(name.as_bytes());
            p
        };
        secs.push((b"pan1", pane("root", 0)));
        secs.push((b"pas1", vec![]));
        secs.push((b"pic1", pane("a", 32)));
        secs.push((b"pae1", vec![]));
        let mut d = Py::dict();
        d.set("version", "0x07020100");
        d.set(
            "raw_sections",
            Py::List(
                secs.iter()
                    .map(|(m, p)| {
                        let mut s = Py::dict();
                        s.set("magic", std::str::from_utf8(*m).unwrap()).set("size", p.len() + 8).set("payload_hex", hex(p));
                        s
                    })
                    .collect(),
            ),
        );
        build_raw(&d, b"FLYT").unwrap()
    }

    #[test]
    fn parse_build_round_trip_and_add_pane() {
        let raw = sample();
        let mut d = parse_bflyt(&raw).unwrap();
        assert_eq!(build_bflyt(&mut d).unwrap().0, raw);
        let added = add_pane(&d, "a", "b").unwrap();
        let mut a2 = added.clone();
        let (bin, _) = build_bflyt(&mut a2).unwrap();
        let names: Vec<String> = parse_bflyt(&bin).unwrap().get("panes").unwrap().as_list().unwrap().iter().map(|p| p.get("name").unwrap().as_str().unwrap().to_string()).collect();
        assert_eq!(names, ["root", "a", "b"]);
        assert!(add_pane(&d, "a", "a").is_err());
        let mut moved = d.clone();
        set_pane_fields(&mut moved, "a", &PaneFields { translate: Some([1.0, 2.0, 3.0]), ..Default::default() }).unwrap();
        let (bin, _) = build_bflyt(&mut moved).unwrap();
        let p = parse_bflyt(&bin).unwrap();
        assert_eq!(p.get("panes").unwrap().as_list().unwrap()[1].get("translate").unwrap(), &Py::List(vec![Py::Float(1.0), Py::Float(2.0), Py::Float(3.0)]));
    }
}
