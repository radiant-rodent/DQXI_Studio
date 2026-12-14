//! Live binary-synchronized BFLYT document editing.
//!
//! Every edit updates BOTH `raw_sections` (so `layout_scene::build_in_arc` and binary rebuilds
//! reflect the edit immediately) AND the matching `panes[i]` JSON object (so `tools/layout_tool.py`
//! stays 100% consistent on export/save).

use std::collections::HashMap;

use eframe::egui::Color32;
use serde_json::{json, Value};

pub const PANE_MAGICS: [&str; 6] = ["pan1", "pic1", "txt1", "wnd1", "bnd1", "prt1"];

#[derive(Clone, Debug)]
pub struct PaneEditState {
    pub kind: String,
    pub name: String,
    pub flags: u8,
    pub base_pos: u8,
    pub alpha: u8,
    pub translate: [f32; 3],
    pub rotate: [f32; 3],
    pub scale: [f32; 2],
    pub size: [f32; 2],
    pub vtx_colors: Option<[Color32; 4]>,
    pub mat_index: Option<usize>,
    pub tex_index: Option<u16>,
    pub mat_name: String,
    pub mat_black: Color32,
    pub mat_white: Color32,
    pub mat_has_tex: bool,
    pub wnd_inflate: Option<[i16; 4]>,
    pub wnd_frame_size: Option<[u16; 4]>,
    pub wnd_flags: Option<u8>,
    pub wnd_frames: u8,
    pub txt_text: Option<String>,
    pub txt_font_size: [f32; 2],
    pub txt_char_space: f32,
    pub txt_line_space: f32,
    pub txt_top: Color32,
    pub txt_bottom: Color32,
    pub txt_pos_align: u8,
    pub txt_line_align: u8,
    pub txt_font_idx: u16,
    pub txt_id: String,
    pub txt_capacity_chars: usize,
    pub user_data: String,
    pub prt_name: String,
    pub prt_mag: Option<[f32; 2]>,
}

fn decode_hex(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2)
        .filter_map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok())
        .collect()
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0F) as usize] as char);
    }
    s
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).unwrap_or(0)
}
fn i16_at(b: &[u8], o: usize) -> i16 {
    u16_at(b, o) as i16
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).unwrap_or(0)
}
fn f32_at(b: &[u8], o: usize) -> f32 {
    f32::from_bits(u32_at(b, o))
}
fn rgba_at(b: &[u8], o: usize) -> Color32 {
    match b.get(o..o + 4) {
        Some(s) => Color32::from_rgba_unmultiplied(s[0], s[1], s[2], s[3]),
        None => Color32::WHITE,
    }
}
fn put_u16(b: &mut [u8], o: usize, v: u16) {
    if let Some(slot) = b.get_mut(o..o + 2) {
        slot.copy_from_slice(&v.to_le_bytes());
    }
}
fn put_i16(b: &mut [u8], o: usize, v: i16) {
    put_u16(b, o, v as u16);
}
fn put_u32(b: &mut [u8], o: usize, v: u32) {
    if let Some(slot) = b.get_mut(o..o + 4) {
        slot.copy_from_slice(&v.to_le_bytes());
    }
}
fn put_f32(b: &mut [u8], o: usize, v: f32) {
    put_u32(b, o, v.to_bits());
}
fn put_rgba(b: &mut [u8], o: usize, c: Color32) {
    if let Some(slot) = b.get_mut(o..o + 4) {
        let [r, g, bl, a] = c.to_srgba_unmultiplied();
        slot.copy_from_slice(&[r, g, bl, a]);
    }
}
fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

/// Indices into `doc["raw_sections"]` for panes `0..N`.
pub fn pane_section_indices(doc: &Value) -> Vec<usize> {
    doc.get("raw_sections")
        .and_then(|v| v.as_array())
        .map(|secs| {
            secs.iter()
                .enumerate()
                .filter_map(|(idx, s)| {
                    let m = s.get("magic").and_then(|v| v.as_str())?;
                    PANE_MAGICS.contains(&m).then_some(idx)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn with_pane_payload<R>(
    doc: &mut Value,
    pane_idx: usize,
    f: impl FnOnce(&str, &mut Vec<u8>, Option<&mut Value>) -> R,
) -> Option<R> {
    let sec_idx = *pane_section_indices(doc).get(pane_idx)?;
    let (magic, mut payload) = {
        let sec = doc.get("raw_sections")?.as_array()?.get(sec_idx)?;
        let magic = sec.get("magic")?.as_str()?.to_string();
        let hex = sec.get("payload_hex")?.as_str()?;
        (magic, decode_hex(hex))
    };
    let res = {
        let pane_obj = doc
            .get_mut("panes")
            .and_then(|v| v.as_array_mut())
            .and_then(|a| a.get_mut(pane_idx));
        f(&magic, &mut payload, pane_obj)
    };
    if let Some(sec) = doc
        .get_mut("raw_sections")
        .and_then(|v| v.as_array_mut())
        .and_then(|a| a.get_mut(sec_idx))
    {
        sec["payload_hex"] = Value::String(encode_hex(&payload));
        sec["size"] = json!(payload.len() + 8);
    }
    Some(res)
}

fn mat_payload(doc: &Value) -> Option<(usize, Vec<u8>)> {
    let secs = doc.get("raw_sections")?.as_array()?;
    let (idx, sec) = secs
        .iter()
        .enumerate()
        .find(|(_, s)| s.get("magic").and_then(|v| v.as_str()) == Some("mat1"))?;
    Some((idx, decode_hex(sec.get("payload_hex")?.as_str()?)))
}

fn read_mat_fields(doc: &Value, mat_idx: usize) -> (String, Color32, Color32, bool, Option<u16>) {
    let Some((_, p)) = mat_payload(doc) else {
        return (String::new(), Color32::from_rgba_premultiplied(0, 0, 0, 0), Color32::WHITE, false, None);
    };
    let cnt = u16_at(&p, 0) as usize;
    if mat_idx >= cnt {
        return (String::new(), Color32::from_rgba_premultiplied(0, 0, 0, 0), Color32::WHITE, false, None);
    }
    let at = (u32_at(&p, 4 + 4 * mat_idx) as usize).saturating_sub(8);
    if at + 40 > p.len() {
        return (String::new(), Color32::from_rgba_premultiplied(0, 0, 0, 0), Color32::WHITE, false, None);
    }
    let name = cstr(&p[at..at + 28]);
    let black = rgba_at(&p, at + 28);
    let white = rgba_at(&p, at + 32);
    let flags = u32_at(&p, at + 36);
    let has_tex = (flags & 3) != 0 && at + 42 <= p.len();
    let tex_idx = has_tex.then(|| u16_at(&p, at + 40));
    (name, black, white, has_tex, tex_idx)
}

pub fn read_pane_props(doc: &Value, pane_idx: usize) -> Option<PaneEditState> {
    let sec_idx = *pane_section_indices(doc).get(pane_idx)?;
    let sec = doc.get("raw_sections")?.as_array()?.get(sec_idx)?;
    let kind = sec.get("magic")?.as_str()?.to_string();
    let p = decode_hex(sec.get("payload_hex")?.as_str()?);
    if p.len() < 0x4C {
        return None;
    }
    let pane_json = doc.get("panes").and_then(|v| v.as_array()).and_then(|a| a.get(pane_idx));

    let flags = p[0];
    let base_pos = p[1];
    let alpha = p[2];
    let name = cstr(&p[4..0x1C]);
    let user_data = cstr(&p[0x1C..0x24]);
    let translate = [f32_at(&p, 0x24), f32_at(&p, 0x28), f32_at(&p, 0x2C)];
    let rotate = [f32_at(&p, 0x30), f32_at(&p, 0x34), f32_at(&p, 0x38)];
    let scale = [f32_at(&p, 0x3C), f32_at(&p, 0x40)];
    let size = [f32_at(&p, 0x44), f32_at(&p, 0x48)];

    let mut state = PaneEditState {
        kind: kind.clone(),
        name,
        flags,
        base_pos,
        alpha,
        translate,
        rotate,
        scale,
        size,
        vtx_colors: None,
        mat_index: None,
        tex_index: None,
        mat_name: String::new(),
        mat_black: Color32::from_rgba_premultiplied(0, 0, 0, 0),
        mat_white: Color32::WHITE,
        mat_has_tex: false,
        wnd_inflate: None,
        wnd_frame_size: None,
        wnd_flags: None,
        wnd_frames: 0,
        txt_text: None,
        txt_font_size: [12.0, 12.0],
        txt_char_space: 0.0,
        txt_line_space: 0.0,
        txt_top: Color32::WHITE,
        txt_bottom: Color32::WHITE,
        txt_pos_align: 0,
        txt_line_align: 0,
        txt_font_idx: 0,
        txt_id: String::new(),
        txt_capacity_chars: 0,
        user_data,
        prt_name: String::new(),
        prt_mag: None,
    };

    match kind.as_str() {
        "pic1" if p.len() >= 0x60 => {
            state.vtx_colors = Some([0, 4, 8, 12].map(|o| rgba_at(&p, 0x4C + o)));
            let mi = u16_at(&p, 0x5C) as usize;
            let (mn, bl, wh, ht, ti) = read_mat_fields(doc, mi);
            state.mat_index = Some(mi);
            state.mat_name = mn;
            state.mat_black = bl;
            state.mat_white = wh;
            state.mat_has_tex = ht;
            state.tex_index = ti;
        }
        "wnd1" if p.len() >= 0x68 => {
            state.wnd_inflate = Some([0, 2, 4, 6].map(|o| i16_at(&p, 0x4C + o)));
            state.wnd_frame_size = Some([0, 2, 4, 6].map(|o| u16_at(&p, 0x54 + o)));
            state.wnd_frames = p[0x5C];
            state.wnd_flags = Some(p[0x5D]);
            let content = (u32_at(&p, 0x60) as usize).saturating_sub(8);
            if content + 18 <= p.len() {
                state.vtx_colors = Some([0, 4, 8, 12].map(|o| rgba_at(&p, content + o)));
                let mi = u16_at(&p, content + 16) as usize;
                let (mn, bl, wh, ht, ti) = read_mat_fields(doc, mi);
                state.mat_index = Some(mi);
                state.mat_name = mn;
                state.mat_black = bl;
                state.mat_white = wh;
                state.mat_has_tex = ht;
                state.tex_index = ti;
            }
        }
        "txt1" if p.len() >= 0x7C => {
            let buf_bytes = u16_at(&p, 0x4C) as usize;
            let str_bytes = u16_at(&p, 0x4E) as usize;
            let mi = u16_at(&p, 0x50) as usize;
            let (mn, bl, wh, ht, ti) = read_mat_fields(doc, mi);
            state.mat_index = Some(mi);
            state.mat_name = mn;
            state.mat_black = bl;
            state.mat_white = wh;
            state.mat_has_tex = ht;
            state.tex_index = ti;

            state.txt_font_idx = u16_at(&p, 0x52);
            state.txt_pos_align = p[0x54];
            state.txt_line_align = p[0x55];
            let toff = (u32_at(&p, 0x5C) as usize).saturating_sub(8);
            state.txt_top = rgba_at(&p, 0x60);
            state.txt_bottom = rgba_at(&p, 0x64);
            state.txt_font_size = [f32_at(&p, 0x68), f32_at(&p, 0x6C)];
            state.txt_char_space = f32_at(&p, 0x70);
            state.txt_line_space = f32_at(&p, 0x74);
            let tid_off = (u32_at(&p, 0x78) as usize).saturating_sub(8);
            state.txt_capacity_chars = buf_bytes.saturating_sub(2) / 2;

            let decoded = if toff > 0 && str_bytes >= 2 && toff + str_bytes - 2 <= p.len() {
                let code_units: Vec<u16> = p[toff..toff + str_bytes - 2]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16_lossy(&code_units)
            } else {
                pane_json.and_then(|j| j.get("text")?.as_str()).unwrap_or("").to_string()
            };
            state.txt_text = Some(decoded);
            if tid_off > 0 && tid_off < p.len() {
                state.txt_id = cstr(&p[tid_off..]);
            }
        }
        "prt1" if p.len() >= 0x58 => {
            state.prt_mag = Some([f32_at(&p, 0x50), f32_at(&p, 0x54)]);
            state.prt_name = cstr(&p[0x58..]);
        }
        _ => {}
    }

    Some(state)
}

pub fn set_translate(doc: &mut Value, pane_idx: usize, t: [f32; 3]) -> bool {
    with_pane_payload(doc, pane_idx, |_, p, pane_obj| {
        put_f32(p, 0x24, t[0]);
        put_f32(p, 0x28, t[1]);
        put_f32(p, 0x2C, t[2]);
        if let Some(obj) = pane_obj {
            obj["translate"] = json!([t[0], t[1], t[2]]);
        }
    })
    .is_some()
}

pub fn set_rotate(doc: &mut Value, pane_idx: usize, r: [f32; 3]) -> bool {
    with_pane_payload(doc, pane_idx, |_, p, pane_obj| {
        put_f32(p, 0x30, r[0]);
        put_f32(p, 0x34, r[1]);
        put_f32(p, 0x38, r[2]);
        if let Some(obj) = pane_obj {
            obj["rotate"] = json!([r[0], r[1], r[2]]);
        }
    })
    .is_some()
}

pub fn set_scale(doc: &mut Value, pane_idx: usize, s: [f32; 2]) -> bool {
    with_pane_payload(doc, pane_idx, |_, p, pane_obj| {
        put_f32(p, 0x3C, s[0]);
        put_f32(p, 0x40, s[1]);
        if let Some(obj) = pane_obj {
            obj["scale"] = json!([s[0], s[1]]);
        }
    })
    .is_some()
}

pub fn set_size(doc: &mut Value, pane_idx: usize, sz: [f32; 2]) -> bool {
    with_pane_payload(doc, pane_idx, |_, p, pane_obj| {
        put_f32(p, 0x44, sz[0]);
        put_f32(p, 0x48, sz[1]);
        if let Some(obj) = pane_obj {
            obj["size"] = json!([sz[0], sz[1]]);
        }
    })
    .is_some()
}

pub fn set_flags(doc: &mut Value, pane_idx: usize, flags: u8) -> bool {
    with_pane_payload(doc, pane_idx, |_, p, _| {
        if !p.is_empty() {
            p[0] = flags;
        }
    })
    .is_some()
}

pub fn set_base_pos(doc: &mut Value, pane_idx: usize, base_pos: u8) -> bool {
    with_pane_payload(doc, pane_idx, |_, p, _| {
        if p.len() > 1 {
            p[1] = base_pos;
        }
    })
    .is_some()
}

pub fn set_alpha(doc: &mut Value, pane_idx: usize, alpha: u8) -> bool {
    with_pane_payload(doc, pane_idx, |_, p, _| {
        if p.len() > 2 {
            p[2] = alpha;
        }
    })
    .is_some()
}

pub fn set_user_data(doc: &mut Value, pane_idx: usize, tag: &str) -> bool {
    let mut fixed = [0u8; 8];
    let bytes = tag.trim().as_bytes();
    let n = bytes.len().min(7);
    fixed[..n].copy_from_slice(&bytes[..n]);
    with_pane_payload(doc, pane_idx, |_, p, pane_obj| {
        if p.len() >= 0x24 {
            p[0x1C..0x24].copy_from_slice(&fixed);
        }
        if let Some(obj) = pane_obj
            && let Some(hdr_hex) = obj.get("raw_header_hex").and_then(|v| v.as_str()) {
                let mut hdr = decode_hex(hdr_hex);
                if hdr.len() >= 0x2C {
                    hdr[0x24..0x2C].copy_from_slice(&fixed);
                    obj["raw_header_hex"] = Value::String(encode_hex(&hdr));
                }
            }
    })
    .is_some()
}

pub fn set_name(doc: &mut Value, pane_idx: usize, new_name: &str) -> Result<(), String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() || trimmed.len() > 23 || !trimmed.bytes().all(|b| (0x20..0x7F).contains(&b)) {
        return Err("Pane name must be 1-23 printable ASCII characters".into());
    }
    if let Some(panes) = doc.get("panes").and_then(|v| v.as_array()) {
        for (i, p) in panes.iter().enumerate() {
            if i != pane_idx && p.get("name").and_then(|v| v.as_str()) == Some(trimmed) {
                return Err(format!("Pane '{trimmed}' already exists"));
            }
        }
    }
    let mut fixed = [0u8; 24];
    fixed[..trimmed.len()].copy_from_slice(trimmed.as_bytes());
    with_pane_payload(doc, pane_idx, |_, p, pane_obj| {
        if p.len() >= 0x1C {
            p[4..0x1C].copy_from_slice(&fixed);
        }
        if let Some(obj) = pane_obj {
            obj["name"] = Value::String(trimmed.to_string());
            if let Some(hdr_hex) = obj.get("raw_header_hex").and_then(|v| v.as_str()) {
                let mut hdr = decode_hex(hdr_hex);
                if hdr.len() >= 0x24 {
                    hdr[0x0C..0x24].copy_from_slice(&fixed);
                    obj["raw_header_hex"] = Value::String(encode_hex(&hdr));
                }
            }
        }
    })
    .ok_or_else(|| "Pane not found".to_string())
}

pub fn set_vtx_colors(doc: &mut Value, pane_idx: usize, colors: [Color32; 4]) -> bool {
    with_pane_payload(doc, pane_idx, |kind, p, _| match kind {
        "pic1" if p.len() >= 0x5C => {
            for (i, c) in colors.into_iter().enumerate() {
                put_rgba(p, 0x4C + i * 4, c);
            }
        }
        "wnd1" if p.len() >= 0x64 => {
            let content = (u32_at(p, 0x60) as usize).saturating_sub(8);
            if content + 16 <= p.len() {
                for (i, c) in colors.into_iter().enumerate() {
                    put_rgba(p, content + i * 4, c);
                }
            }
        }
        _ => {}
    })
    .is_some()
}

pub fn set_wnd_params(doc: &mut Value, pane_idx: usize, inflate: [i16; 4], frame_size: [u16; 4], wflags: u8) -> bool {
    with_pane_payload(doc, pane_idx, |kind, p, _| {
        if kind == "wnd1" && p.len() >= 0x5E {
            for (i, v) in inflate.into_iter().enumerate() {
                put_i16(p, 0x4C + i * 2, v);
            }
            for (i, v) in frame_size.into_iter().enumerate() {
                put_u16(p, 0x54 + i * 2, v);
            }
            p[0x5D] = wflags;
        }
    })
    .is_some()
}

pub fn set_txt_text(doc: &mut Value, pane_idx: usize, text: &str) -> Result<(), String> {
    let encoded: Vec<u8> = text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let res = with_pane_payload(doc, pane_idx, |kind, p, pane_obj| -> Result<(), String> {
        if kind != "txt1" || p.len() < 0x7C {
            return Err("Not a txt1 pane".into());
        }
        let old_off = u32_at(p, 0x5C) as usize;
        let buffer_bytes = u16_at(p, 0x4C) as usize;
        let capacity = buffer_bytes.saturating_sub(2);
        let text_pos = if old_off >= 8 { old_off - 8 } else { old_off };

        if encoded.len() > capacity {
            if old_off == 0 || text_pos + buffer_bytes > p.len() {
                return Err("This text pane has no resizable text buffer".into());
            }
            let new_buffer = (encoded.len() + 2 + 3) & !3;
            let delta = new_buffer.saturating_sub(buffer_bytes);
            if delta == 0 {
                return Err("Cannot resize text buffer".into());
            }
            let mut tid_off = u32_at(p, 0x78) as usize;
            if tid_off >= old_off + buffer_bytes {
                tid_off += delta;
            }
            let mut grown = Vec::with_capacity(p.len() + delta);
            grown.extend_from_slice(&p[..text_pos]);
            grown.extend_from_slice(&encoded);
            grown.extend_from_slice(&[0, 0]);
            while grown.len() % 4 != 0 {
                grown.push(0);
            }
            grown.extend_from_slice(&p[text_pos + buffer_bytes..]);
            put_u32(&mut grown, 0x78, tid_off as u32);
            put_u16(&mut grown, 0x4C, new_buffer as u16);
            put_u16(&mut grown, 0x4E, (encoded.len() + 2) as u16);
            *p = grown;
            if let Some(obj) = pane_obj {
                obj["text"] = Value::String(text.to_string());
                obj["buffer_bytes"] = json!(new_buffer);
            }
        } else {
            if old_off == 0 || text_pos + capacity > p.len() {
                return Err("This text pane has no inline text buffer".into());
            }
            p[text_pos..text_pos + encoded.len()].copy_from_slice(&encoded);
            p[text_pos + encoded.len()..text_pos + capacity].fill(0);
            put_u16(p, 0x4E, (encoded.len() + 2) as u16);
            if let Some(obj) = pane_obj {
                obj["text"] = Value::String(text.to_string());
            }
        }
        Ok(())
    });
    res.ok_or_else(|| "Pane not found".to_string())?
}

#[allow(clippy::too_many_arguments)]
pub fn set_txt_style(
    doc: &mut Value,
    pane_idx: usize,
    font_size: [f32; 2],
    char_space: f32,
    line_space: f32,
    top: Color32,
    bottom: Color32,
    pos_align: u8,
    line_align: u8,
) -> bool {
    with_pane_payload(doc, pane_idx, |kind, p, pane_obj| {
        if kind != "txt1" || p.len() < 0x78 {
            return;
        }
        p[0x54] = pos_align;
        p[0x55] = line_align;
        put_rgba(p, 0x60, top);
        put_rgba(p, 0x64, bottom);
        put_f32(p, 0x68, font_size[0]);
        put_f32(p, 0x6C, font_size[1]);
        put_f32(p, 0x70, char_space);
        put_f32(p, 0x74, line_space);
        if let Some(obj) = pane_obj {
            obj["font_size"] = json!([font_size[0], font_size[1]]);
            obj["char_space"] = json!(char_space);
            obj["line_space"] = json!(line_space);
        }
    })
    .is_some()
}

pub fn set_prt_mag(doc: &mut Value, pane_idx: usize, mag: [f32; 2]) -> bool {
    with_pane_payload(doc, pane_idx, |kind, p, _| {
        if kind == "prt1" && p.len() >= 0x58 {
            put_f32(p, 0x50, mag[0]);
            put_f32(p, 0x54, mag[1]);
        }
    })
    .is_some()
}

pub fn set_material_colors(doc: &mut Value, mat_idx: usize, black: Color32, white: Color32) -> bool {
    let Some((sec_idx, mut p)) = mat_payload(doc) else { return false };
    let cnt = u16_at(&p, 0) as usize;
    if mat_idx >= cnt {
        return false;
    }
    let at = (u32_at(&p, 4 + 4 * mat_idx) as usize).saturating_sub(8);
    if at + 36 > p.len() {
        return false;
    }
    put_rgba(&mut p, at + 28, black);
    put_rgba(&mut p, at + 32, white);
    if let Some(sec) = doc
        .get_mut("raw_sections")
        .and_then(|v| v.as_array_mut())
        .and_then(|a| a.get_mut(sec_idx))
    {
        sec["payload_hex"] = Value::String(encode_hex(&p));
        true
    } else {
        false
    }
}

pub fn set_material_texture(doc: &mut Value, mat_idx: usize, tex_idx: u16) -> bool {
    let Some((sec_idx, mut p)) = mat_payload(doc) else { return false };
    let cnt = u16_at(&p, 0) as usize;
    if mat_idx >= cnt {
        return false;
    }
    let at = (u32_at(&p, 4 + 4 * mat_idx) as usize).saturating_sub(8);
    if at + 42 > p.len() || (u32_at(&p, at + 36) & 3) == 0 {
        return false;
    }
    put_u16(&mut p, at + 40, tex_idx);
    if let Some(sec) = doc
        .get_mut("raw_sections")
        .and_then(|v| v.as_array_mut())
        .and_then(|a| a.get_mut(sec_idx))
    {
        sec["payload_hex"] = Value::String(encode_hex(&p));
        true
    } else {
        false
    }
}

fn unique_pane_name(doc: &Value, base: &str) -> String {
    let existing: std::collections::HashSet<&str> = doc
        .get("panes")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|p| p.get("name").and_then(|n| n.as_str())).collect())
        .unwrap_or_default();
    let stem = base.trim_end_matches(|c: char| c.is_ascii_digit() || c == '_');
    let stem = if stem.is_empty() { base } else { stem };
    for n in 2..=999 {
        let suffix = format!("_{n}");
        let max_head = 23usize.saturating_sub(suffix.len());
        let mut head: String = stem.chars().take(max_head).collect();
        if head.is_empty() {
            head = "pane".into();
        }
        let cand = format!("{head}{suffix}");
        if !existing.contains(cand.as_str()) {
            return cand;
        }
    }
    "pane_copy".into()
}

/// Duplicates `pane_idx` as a sibling immediately after its child block (mirrors `layout_tool.py::add_pane`).
pub fn duplicate_pane(doc: &mut Value, pane_idx: usize) -> Result<usize, String> {
    let rows = pane_section_indices(doc);
    let src = *rows.get(pane_idx).ok_or("Pane not found")?;
    let src_name = read_pane_props(doc, pane_idx).map(|s| s.name).unwrap_or_else(|| "pane".into());
    let new_name = unique_pane_name(doc, &src_name);

    let secs = doc
        .get("raw_sections")
        .and_then(|v| v.as_array())
        .ok_or("Missing raw_sections")?
        .clone();
    let panes = doc
        .get("panes")
        .and_then(|v| v.as_array())
        .ok_or("Missing panes")?
        .clone();
    if rows.len() != panes.len() {
        return Err("Pane list and raw sections disagree".into());
    }

    let mut copied = vec![secs[src].clone()];
    let mut end = src + 1;
    if secs.get(end).and_then(|s| s.get("magic")?.as_str()) == Some("usd1") {
        copied.push(secs[end].clone());
        end += 1;
    }
    if secs.get(end).and_then(|s| s.get("magic")?.as_str()) == Some("pas1") {
        let mut depth = 0i32;
        while end < secs.len() {
            match secs[end].get("magic").and_then(|v| v.as_str()) {
                Some("pas1") => depth += 1,
                Some("pae1") => depth -= 1,
                _ => {}
            }
            end += 1;
            if depth == 0 {
                break;
            }
        }
    }

    let mut fixed = [0u8; 24];
    fixed[..new_name.len().min(23)].copy_from_slice(&new_name.as_bytes()[..new_name.len().min(23)]);
    let mut payload = decode_hex(copied[0].get("payload_hex").and_then(|v| v.as_str()).unwrap_or(""));
    if payload.len() >= 0x1C {
        payload[4..0x1C].copy_from_slice(&fixed);
    }
    copied[0]["payload_hex"] = Value::String(encode_hex(&payload));

    let mut new_pane = panes[pane_idx].clone();
    new_pane["name"] = Value::String(new_name);
    if let Some(hdr_hex) = new_pane.get("raw_header_hex").and_then(|v| v.as_str()) {
        let mut hdr = decode_hex(hdr_hex);
        if hdr.len() >= 0x24 {
            hdr[0x0C..0x24].copy_from_slice(&fixed);
            new_pane["raw_header_hex"] = Value::String(encode_hex(&hdr));
        }
    }

    let insert_pane = rows.iter().filter(|&&r| r < end).count();
    let mut new_secs = secs[..end].to_vec();
    new_secs.extend(copied);
    new_secs.extend_from_slice(&secs[end..]);

    let mut new_panes = panes[..insert_pane].to_vec();
    new_panes.push(new_pane);
    new_panes.extend_from_slice(&panes[insert_pane..]);

    doc["raw_sections"] = Value::Array(new_secs);
    doc["panes_count"] = json!(new_panes.len());
    doc["panes"] = Value::Array(new_panes);
    Ok(insert_pane)
}

/// Deletes `pane_idx` and its optional `usd1` + `pas1..pae1` children.
pub fn delete_pane(doc: &mut Value, pane_idx: usize) -> Result<(), String> {
    if pane_idx == 0 {
        return Err("Cannot delete RootPane".into());
    }
    let rows = pane_section_indices(doc);
    let src = *rows.get(pane_idx).ok_or("Pane not found")?;
    let secs = doc
        .get("raw_sections")
        .and_then(|v| v.as_array())
        .ok_or("Missing raw_sections")?
        .clone();
    let panes = doc
        .get("panes")
        .and_then(|v| v.as_array())
        .ok_or("Missing panes")?
        .clone();
    if rows.len() != panes.len() {
        return Err("Pane list and raw sections disagree".into());
    }

    let mut end = src + 1;
    if secs.get(end).and_then(|s| s.get("magic")?.as_str()) == Some("usd1") {
        end += 1;
    }
    if secs.get(end).and_then(|s| s.get("magic")?.as_str()) == Some("pas1") {
        let mut depth = 0i32;
        while end < secs.len() {
            match secs[end].get("magic").and_then(|v| v.as_str()) {
                Some("pas1") => depth += 1,
                Some("pae1") => depth -= 1,
                _ => {}
            }
            end += 1;
            if depth == 0 {
                break;
            }
        }
    }

    let removed_panes = secs[src..end]
        .iter()
        .filter(|s| s.get("magic").and_then(|v| v.as_str()).is_some_and(|m| PANE_MAGICS.contains(&m)))
        .count();

    let mut new_secs = secs[..src].to_vec();
    new_secs.extend_from_slice(&secs[end..]);

    let mut new_panes = panes[..pane_idx].to_vec();
    let tail_start = (pane_idx + removed_panes).min(panes.len());
    new_panes.extend_from_slice(&panes[tail_start..]);

    doc["raw_sections"] = Value::Array(new_secs);
    doc["panes_count"] = json!(new_panes.len());
    doc["panes"] = Value::Array(new_panes);
    Ok(())
}

/// Restores one pane's `raw_sections` payload and `panes[i]` from `original` when structural count matches.
pub fn revert_pane(doc: &mut Value, original: &Value, pane_idx: usize) -> bool {
    let now_rows = pane_section_indices(doc);
    let orig_rows = pane_section_indices(original);
    if now_rows.len() != orig_rows.len() {
        return false;
    }
    let (Some(ns), Some(os)) = (now_rows.get(pane_idx).copied(), orig_rows.get(pane_idx).copied()) else {
        return false;
    };
    let Some(orig_sec) = original.get("raw_sections").and_then(|v| v.as_array()).and_then(|a| a.get(os)).cloned() else {
        return false;
    };
    let Some(orig_pane) = original.get("panes").and_then(|v| v.as_array()).and_then(|a| a.get(pane_idx)).cloned() else {
        return false;
    };
    if let Some(sec) = doc.get_mut("raw_sections").and_then(|v| v.as_array_mut()).and_then(|a| a.get_mut(ns)) {
        *sec = orig_sec;
    }
    if let Some(p) = doc.get_mut("panes").and_then(|v| v.as_array_mut()).and_then(|a| a.get_mut(pane_idx)) {
        *p = orig_pane;
    }
    true
}

/// Indices of panes in `current` that differ from `original` (by binary payload).
pub fn changed_pane_indices(current: &Value, original: &Value) -> Vec<usize> {
    let cur_rows = pane_section_indices(current);
    let orig_rows = pane_section_indices(original);
    let cur_secs = current.get("raw_sections").and_then(|v| v.as_array());
    let orig_secs = original.get("raw_sections").and_then(|v| v.as_array());
    let (Some(cur_secs), Some(orig_secs)) = (cur_secs, orig_secs) else { return Vec::new() };

    if cur_rows.len() == orig_rows.len() {
        return cur_rows
            .iter()
            .zip(orig_rows.iter())
            .enumerate()
            .filter(|(_, (ci, oi))| {
                cur_secs.get(**ci).and_then(|s| s.get("payload_hex")) != orig_secs.get(**oi).and_then(|s| s.get("payload_hex"))
            })
            .map(|(i, _)| i)
            .collect();
    }

    // Structural change (added/deleted panes): compare by pane name
    let mut orig_by_name: HashMap<String, &str> = HashMap::new();
    for &oi in &orig_rows {
        if let Some(hex) = orig_secs.get(oi).and_then(|s| s.get("payload_hex")).and_then(|v| v.as_str()) {
            let bytes = decode_hex(hex);
            if bytes.len() >= 0x1C {
                orig_by_name.insert(cstr(&bytes[4..0x1C]), hex);
            }
        }
    }
    cur_rows
        .iter()
        .enumerate()
        .filter(|(_, ci)| {
            let Some(hex) = cur_secs.get(**ci).and_then(|s| s.get("payload_hex")).and_then(|v| v.as_str()) else {
                return false;
            };
            let bytes = decode_hex(hex);
            if bytes.len() < 0x1C {
                return true;
            }
            let name = cstr(&bytes[4..0x1C]);
            orig_by_name.get(&name).copied() != Some(hex)
        })
        .map(|(i, _)| i)
        .collect()
}

pub fn materials_changed(current: &Value, original: &Value) -> bool {
    mat_payload(current).map(|(_, p)| p) != mat_payload(original).map(|(_, p)| p)
}

pub fn total_change_count(current: &Value, original: &Value) -> usize {
    let pane_diffs = changed_pane_indices(current, original).len();
    let struct_diff = usize::from(pane_section_indices(current).len() != pane_section_indices(original).len());
    let mat_diff = usize::from(materials_changed(current, original));
    pane_diffs.max(struct_diff) + mat_diff
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::layout_scene;

    fn sample_doc(rel: &str) -> Option<Value> {
        let root = crate::utils::Dirs::detect().root;
        let text = std::fs::read_to_string(root.join("game_assets/layouts").join(rel)).ok()?;
        serde_json::from_str(&text).ok()
    }

    #[test]
    fn edits_update_live_scene_and_track_changes() {
        let Some(orig) = sample_doc("arcs/ui/battle_2d/battle_2d/blyt/battle_2d_lw.bflyt.json") else { return };
        let mut doc = orig.clone();
        assert_eq!(total_change_count(&doc, &orig), 0);

        let idx = doc["panes"]
            .as_array()
            .unwrap()
            .iter()
            .position(|p| p["name"] == "background_battle_left")
            .unwrap();
        assert!(set_translate(&mut doc, idx, [12.5, -8.0, 0.0]));
        assert_eq!(total_change_count(&doc, &orig), 1);

        let scene = layout_scene::build(&doc, &mut |_| None);
        let q = scene.quads.iter().find(|q| q.pane == "background_battle_left").unwrap();
        assert!((q.corners[0].x - 12.5).abs() < 0.01);
        assert!((q.corners[0].y - (-8.0)).abs() < 0.01);

        assert!(revert_pane(&mut doc, &orig, idx));
        assert_eq!(total_change_count(&doc, &orig), 0);
    }

    #[test]
    fn duplicate_and_delete_keep_sections_balanced() {
        let Some(orig) = sample_doc("arcs/ui/battle_2d/battle_2d/blyt/win_caption_2d.bflyt.json") else { return };
        let mut doc = orig.clone();
        let initial_count = pane_section_indices(&doc).len();
        assert!(initial_count > 1);
        let new_idx = duplicate_pane(&mut doc, 1).expect("duplicate");
        assert_eq!(pane_section_indices(&doc).len(), doc["panes"].as_array().unwrap().len());
        assert!(pane_section_indices(&doc).len() > initial_count);
        assert!(total_change_count(&doc, &orig) > 0);

        delete_pane(&mut doc, new_idx).expect("delete");
        assert_eq!(pane_section_indices(&doc).len(), initial_count);
        assert_eq!(doc["panes"].as_array().unwrap().len(), initial_count);
    }

    #[test]
    fn growing_text_shifts_text_id_cleanly() {
        let Some(orig) = sample_doc("arcs/ui/battle_2d/battle_2d/blyt/win_caption_2d.bflyt.json") else { return };
        let mut doc = orig.clone();
        let txt_idx = (0..pane_section_indices(&doc).len())
            .find(|&i| read_pane_props(&doc, i).is_some_and(|s| s.kind == "txt1" && s.txt_capacity_chars > 0))
            .expect("txt1");
        let before = read_pane_props(&doc, txt_idx).unwrap();
        let long = "Very long replacement caption string exceeding capacity!";
        set_txt_text(&mut doc, txt_idx, long).expect("grow text");
        let after = read_pane_props(&doc, txt_idx).unwrap();
        assert_eq!(after.txt_text.as_deref(), Some(long));
        assert_eq!(after.txt_id, before.txt_id);
        assert_eq!(doc["panes"][txt_idx]["text"].as_str(), Some(long));
    }
}
