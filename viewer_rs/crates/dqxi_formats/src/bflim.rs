//! BFLIM (layout textures). Port of `bflim_info` / `decode_bflim` / `bflim_to_png` in
//! `tools/texture_tool.py`.

use std::path::Path;

use serde::Serialize;

use crate::pica_tex::{self, Fmt};

/// BFLIM format codes (differ from the PICA register codes).
pub fn fmt_from_code(code: u8) -> Option<Fmt> {
    Some(match code {
        0 => Fmt::L8,
        1 => Fmt::A8,
        2 => Fmt::La4,
        3 => Fmt::La8,
        5 => Fmt::Rgb565,
        6 => Fmt::Rgb8,
        7 => Fmt::Rgba5551,
        8 => Fmt::Rgba4,
        9 => Fmt::Rgba8,
        10 => Fmt::Etc1,
        11 => Fmt::Etc1A4,
        12 => Fmt::L4,
        13 => Fmt::A4,
        _ => return None,
    })
}

#[derive(Clone, Debug, Serialize)]
pub struct BflimInfo {
    pub width: u16,
    pub height: u16,
    pub alignment: u16,
    pub format: u8,
    pub flags: u8,
    pub format_name: String,
    pub size: usize,
}

pub fn info(data: &[u8]) -> Result<BflimInfo, String> {
    if data.len() < 0x28 {
        return Err(format!("Data too short for BFLIM ({} bytes)", data.len()));
    }
    let f = &data[data.len() - 0x28..];
    if &f[..4] != b"FLIM" {
        return Err(format!("Invalid BFLIM signature: {:?}", &f[..4]));
    }
    let u16at = |o: usize| u16::from_le_bytes([f[o], f[o + 1]]);
    let format = f[0x22];
    Ok(BflimInfo {
        width: u16at(0x1C),
        height: u16at(0x1E),
        alignment: u16at(0x20),
        format,
        flags: f[0x23],
        format_name: fmt_from_code(format).map(|f| f.name().to_string()).unwrap_or_else(|| format!("fmt_{format}")),
        size: data.len() - 0x28,
    })
}

/// Decoded RGBA8 (width x height) and the header info.
pub fn decode(data: &[u8]) -> Result<(Vec<u8>, BflimInfo), String> {
    let i = info(data)?;
    let orient = if i.flags & 8 != 0 { 8 } else if i.flags & 4 != 0 { 4 } else { 0 };
    let (w, h) = if orient != 0 { (i.height as usize, i.width as usize) } else { (i.width as usize, i.height as usize) };
    let p2 = |n: usize| 8usize.max(n.max(1).next_power_of_two());
    let (sw, sh) = (p2(w), p2(h));
    let f = fmt_from_code(i.format).ok_or_else(|| format!("Unsupported BFLIM format {}", i.format))?;
    let rgba = pica_tex::decode_tiled(data, sw, sh, f)?;
    let (rgba, cur_w) = match orient {
        4 => (pica_tex::rot90(&rgba, sw, sh), sh),
        8 => (pica_tex::transpose(&rgba, sw, sh), sh),
        _ => (rgba, sw),
    };
    let out = pica_tex::crop(&rgba, cur_w, i.width as usize, i.height as usize);
    Ok((out, i))
}

#[derive(Serialize)]
struct MetaJson<'a> {
    width: u16,
    height: u16,
    format: u8,
    format_name: &'a str,
    flags: u8,
    alignment: u16,
    bflim_size: usize,
}

/// PNG with the same `bflim_*` text chunks Pillow writes, plus `<name>.meta.json`.
pub fn to_png(data: &[u8], png_path: &Path) -> Result<BflimInfo, String> {
    let (rgba, i) = decode(data)?;
    if let Some(p) = png_path.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let texts = [
        ("bflim_width", i.width.to_string()),
        ("bflim_height", i.height.to_string()),
        ("bflim_format", i.format.to_string()),
        ("bflim_flags", i.flags.to_string()),
        ("bflim_alignment", i.alignment.to_string()),
    ];
    crate::png_out::write_rgba(png_path, i.width as u32, i.height as u32, &rgba, &texts)?;
    let meta = MetaJson {
        width: i.width,
        height: i.height,
        format: i.format,
        format_name: &i.format_name,
        flags: i.flags,
        alignment: i.alignment,
        bflim_size: data.len(),
    };
    let stem = png_path.file_stem().unwrap_or_default().to_string_lossy();
    let meta_path = png_path.with_file_name(format!("{stem}.meta.json"));
    crate::extract::write_text(&meta_path, &crate::json::dumps_indent2(&meta)).map_err(|e| e.to_string())?;
    Ok(i)
}
