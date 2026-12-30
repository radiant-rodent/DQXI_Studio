//! Texture writing: port of the encode side of `tools/texture_tool.py` (`encode_tiled`, `encode_bflim`,
//! `bflim_mip_count`, `validate_bflim_replacement`, `png_to_bflim`) and of `tools/etc1_encode.py` (the compact
//! ETC1 / ETC1A4 encoder: per half-block the quantised average colour and the best of the eight modifier tables).
//! Output is byte-identical to the Python encoders.

use crate::paths::Shown;
use std::path::Path;

use crate::bflim::{self, fmt_from_code};
use crate::pica_tex::{tiled_size, Fmt};

// ---------------------------------------------------------------------------------------------- ETC1

const ETC_MOD: [[i32; 4]; 8] = [
    [2, 8, -2, -8],
    [5, 17, -5, -17],
    [9, 29, -9, -29],
    [13, 42, -13, -42],
    [18, 60, -18, -60],
    [24, 80, -24, -80],
    [33, 106, -33, -106],
    [47, 183, -47, -183],
];

/// `_quant`: `max(0, min(15, int(round(v / 17.0))))` (round half to even).
fn quant(v: f64) -> u64 {
    (v / 17.0).round_ties_even().clamp(0.0, 15.0) as u64
}

/// `_half_pixels`: (x, y) of one half of a 4x4 block, x outer, y inner.
fn half_pixels(flip: bool, second: bool) -> Vec<(usize, usize)> {
    let mut out = Vec::with_capacity(8);
    for x in 0..4 {
        for y in 0..4 {
            let is_second = if flip { y >= 2 } else { x >= 2 };
            if is_second == second {
                out.push((x, y));
            }
        }
    }
    out
}

/// `_encode_block`: one 4x4 RGBA block (`px[y][x]`) -> 8 bytes (ETC1) or 16 (ETC1A4: alpha word first).
fn encode_block(px: &[[[u8; 4]; 4]; 4], alpha: bool, out: &mut Vec<u8>) {
    struct Best {
        err: f64,
        flip: bool,
        t: [usize; 2],
        b: [[u64; 3]; 2],
        i: [Vec<usize>; 2],
    }
    let mut best: Option<Best> = None;
    for flip in [false, true] {
        let mut t = [0usize; 2];
        let mut b = [[0u64; 3]; 2];
        let mut idx: [Vec<usize>; 2] = [vec![], vec![]];
        let mut total = 0.0f64;
        for second in 0..2 {
            let coords = half_pixels(flip, second == 1);
            let mut base = [0u64; 3];
            for (c, slot) in base.iter_mut().enumerate() {
                let sum: u32 = coords.iter().map(|&(x, y)| px[y][x][c] as u32).sum();
                *slot = quant(sum as f64 / coords.len() as f64);
            }
            let mut best_half: Option<(f64, usize, Vec<usize>)> = None;
            for (ti, table) in ETC_MOD.iter().enumerate() {
                let mut err = 0.0f64;
                let mut idxs = Vec::with_capacity(8);
                for &(x, y) in &coords {
                    let p = px[y][x];
                    let mut best_k = 0;
                    let mut best_d = 1e30f64;
                    for (k, m) in table.iter().enumerate() {
                        let mut d = 0.0f64;
                        for c in 0..3 {
                            let diff = p[c] as f64 - (base[c] as i64 * 17 + *m as i64) as f64;
                            d += diff * diff;
                        }
                        if d < best_d {
                            best_d = d;
                            best_k = k;
                        }
                    }
                    err += best_d;
                    idxs.push(best_k);
                }
                if best_half.as_ref().is_none_or(|h| err < h.0) {
                    best_half = Some((err, ti, idxs));
                }
            }
            let (err, ti, idxs) = best_half.unwrap();
            total += err;
            t[second] = ti;
            b[second] = base;
            idx[second] = idxs;
        }
        if best.as_ref().is_none_or(|bb| total < bb.err) {
            best = Some(Best { err: total, flip, t, b, i: idx });
        }
    }
    let best = best.unwrap();
    let mut word: u64 = (best.flip as u64) << 32;
    word |= (best.t[0] as u64 & 7) << 37;
    word |= (best.t[1] as u64 & 7) << 34;
    word |= (best.b[0][0] & 15) << 60;
    word |= (best.b[1][0] & 15) << 56;
    word |= (best.b[0][1] & 15) << 52;
    word |= (best.b[1][1] & 15) << 48;
    word |= (best.b[0][2] & 15) << 44;
    word |= (best.b[1][2] & 15) << 40;
    for second in 0..2 {
        let coords = half_pixels(best.flip, second == 1);
        for (&(x, y), &i) in coords.iter().zip(&best.i[second]) {
            let k = x * 4 + y;
            word |= (i as u64 & 1) << k;
            word |= ((i as u64 >> 1) & 1) << (16 + k);
        }
    }
    if alpha {
        let mut a: u64 = 0;
        for x in 0..4 {
            for y in 0..4 {
                a |= (quant(px[y][x][3] as f64) & 15) << ((x * 4 + y) * 4);
            }
        }
        out.extend_from_slice(&a.to_le_bytes());
    }
    out.extend_from_slice(&word.to_le_bytes());
}

/// `encode_etc1`: RGBA (w x h, rows top first) -> ETC1/ETC1A4 in the 3DS tile order. Sizes that are not a multiple
/// of 8 are padded by repeating the last row / column (`_pad_to_8`).
pub fn encode_etc1(rgba: &[u8], w: usize, h: usize, alpha: bool) -> Vec<u8> {
    let (pw, ph) = (w.div_ceil(8) * 8, h.div_ceil(8) * 8);
    let at = |x: usize, y: usize| -> [u8; 4] {
        let (x, y) = (x.min(w - 1), y.min(h - 1));
        let o = (y * w + x) * 4;
        [rgba[o], rgba[o + 1], rgba[o + 2], rgba[o + 3]]
    };
    let mut out = Vec::with_capacity(pw * ph / 2 * if alpha { 2 } else { 1 });
    for ty in (0..ph).step_by(8) {
        for tx in (0..pw).step_by(8) {
            for (bx, by) in [(0, 0), (4, 0), (0, 4), (4, 4)] {
                let mut px = [[[0u8; 4]; 4]; 4];
                for (y, row) in px.iter_mut().enumerate() {
                    for (x, p) in row.iter_mut().enumerate() {
                        *p = at(tx + bx + x, ty + by + y);
                    }
                }
                encode_block(&px, alpha, &mut out);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------- tiled formats

#[inline]
fn stored_index(x: usize, y: usize, w: usize) -> usize {
    let (tx, ty, dx, dy) = (x / 8, y / 8, x % 8, y % 8);
    let mut k = 0;
    for b in 0..3 {
        k |= ((dx >> b) & 1) << (2 * b);
        k |= ((dy >> b) & 1) << (2 * b + 1);
    }
    (ty * (w / 8) + tx) * 64 + k
}

/// `encode_tiled`: RGBA image (`img_w` x `img_h`, at least `sw` x `sh`) -> Morton-tiled pixel data of `f`, the exact
/// inverse of the decoder for every uncompressed format.
pub fn encode_tiled(rgba: &[u8], img_w: usize, img_h: usize, sw: usize, sh: usize, f: Fmt) -> Result<Vec<u8>, String> {
    if matches!(f, Fmt::Etc1 | Fmt::Etc1A4) {
        return Ok(encode_etc1(rgba, img_w, img_h, f == Fmt::Etc1A4));
    }
    if img_h < sh || img_w < sw {
        return Err(format!("image {img_w}x{img_h} smaller than stored {sw}x{sh}"));
    }
    let q = |v: u32, n: u32| (v * n + 127) / 255;
    let bpp = f.bpp();
    let n = sw * sh;
    let px_bytes = bpp.div_ceil(8);
    let mut stored = vec![0u8; n * px_bytes];
    for y in 0..sh {
        for x in 0..sw {
            let o = (y * img_w + x) * 4;
            let (r, g, b, a) = (rgba[o] as u32, rgba[o + 1] as u32, rgba[o + 2] as u32, rgba[o + 3] as u32);
            let s = stored_index(x, y, sw) * px_bytes;
            let dst = &mut stored[s..s + px_bytes];
            match f {
                Fmt::Rgba8 => dst.copy_from_slice(&[a as u8, b as u8, g as u8, r as u8]),
                Fmt::Rgb8 => dst.copy_from_slice(&[b as u8, g as u8, r as u8]),
                Fmt::Rgba4 => dst.copy_from_slice(&((q(r, 15) << 12 | q(g, 15) << 8 | q(b, 15) << 4 | q(a, 15)) as u16).to_le_bytes()),
                Fmt::Rgba5551 => dst.copy_from_slice(&((q(r, 31) << 11 | q(g, 31) << 6 | q(b, 31) << 1 | (a >= 128) as u32) as u16).to_le_bytes()),
                Fmt::Rgb565 => dst.copy_from_slice(&((q(r, 31) << 11 | q(g, 63) << 5 | q(b, 31)) as u16).to_le_bytes()),
                Fmt::La8 => dst.copy_from_slice(&((r << 8 | a) as u16).to_le_bytes()),
                Fmt::HiLo8 => dst.copy_from_slice(&((r << 8 | g) as u16).to_le_bytes()),
                Fmt::La4 => dst[0] = (q(r, 15) << 4 | q(a, 15)) as u8,
                Fmt::L8 => dst[0] = r as u8,
                Fmt::A8 => dst[0] = a as u8,
                Fmt::L4 => dst[0] = q(r, 15) as u8,
                Fmt::A4 => dst[0] = q(a, 15) as u8,
                Fmt::Etc1 | Fmt::Etc1A4 => unreachable!(),
            }
        }
    }
    if bpp == 4 {
        // two 4-bit pixels per byte, the even pixel in the low nibble
        return Ok(stored.chunks(2).map(|p| (p[0] & 15) | ((p.get(1).copied().unwrap_or(0) & 15) << 4)).collect());
    }
    Ok(stored)
}

// ---------------------------------------------------------------------------------------------- BFLIM

/// The header fields `encode_bflim` needs (`bflim_info` without the derived ones).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TexInfo {
    pub width: usize,
    pub height: usize,
    pub alignment: u16,
    pub format: u8,
    pub flags: u8,
}

impl From<&bflim::BflimInfo> for TexInfo {
    fn from(i: &bflim::BflimInfo) -> TexInfo {
        TexInfo { width: i.width as usize, height: i.height as usize, alignment: i.alignment, format: i.format, flags: i.flags }
    }
}

/// `_stored_dims`: (stored_w, stored_h, orient) with orient 0 none, 4 rot90, 8 transpose.
pub fn stored_dims(i: &TexInfo) -> (usize, usize, u8) {
    let orient = if i.flags & 8 != 0 { 8 } else if i.flags & 4 != 0 { 4 } else { 0 };
    let (w, h) = if orient != 0 { (i.height, i.width) } else { (i.width, i.height) };
    let p2 = |n: usize| 8usize.max(n.max(1).next_power_of_two());
    (p2(w), p2(h), orient)
}

/// The tiled format a BFLIM code is written as (`FORMATS.get(fmt, ("RGBA8", 32))`).
fn fmt_or_rgba8(code: u8) -> Fmt {
    fmt_from_code(code).unwrap_or(Fmt::Rgba8)
}

/// `encode_bflim`: RGBA image (`img_w` x `img_h`) -> BFLIM. With `footer_template` its last 0x28 bytes are reused
/// (size, dimensions and format updated); only the base level is written.
pub fn encode_bflim(rgba: &[u8], img_w: usize, img_h: usize, info: &TexInfo, footer_template: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let f = fmt_or_rgba8(info.format);
    let (sw, sh, orient) = stored_dims(info);
    let (rows, cols) = if orient == 0 { (sh, sw) } else { (sw, sh) };
    if img_h > rows || img_w > cols {
        return Err(format!("could not broadcast input array from shape ({img_h},{img_w},4) into shape ({rows},{cols},4)"));
    }
    let mut full = vec![0u8; rows * cols * 4];
    for y in 0..img_h {
        full[y * cols * 4..(y * cols + img_w) * 4].copy_from_slice(&rgba[y * img_w * 4..(y + 1) * img_w * 4]);
    }
    let (full, fw, fh) = match orient {
        // np.rot90(full, -1): out[i][j] = full[rows-1-j][i]
        4 => {
            let mut out = vec![0u8; rows * cols * 4];
            for i in 0..cols {
                for j in 0..rows {
                    let s = ((rows - 1 - j) * cols + i) * 4;
                    let d = (i * rows + j) * 4;
                    out[d..d + 4].copy_from_slice(&full[s..s + 4]);
                }
            }
            (out, rows, cols)
        }
        8 => {
            let mut out = vec![0u8; rows * cols * 4];
            for i in 0..cols {
                for j in 0..rows {
                    let s = (j * cols + i) * 4;
                    let d = (i * rows + j) * 4;
                    out[d..d + 4].copy_from_slice(&full[s..s + 4]);
                }
            }
            (out, rows, cols)
        }
        _ => (full, cols, rows),
    };
    let body = encode_tiled(&full, fw, fh, sw, sh, f)?;
    let mut footer = match footer_template.filter(|t| t.len() >= 0x28) {
        Some(t) => {
            let mut ft = t[t.len() - 0x28..].to_vec();
            ft[0x0C..0x10].copy_from_slice(&((body.len() + 0x28) as u32).to_le_bytes());
            ft
        }
        None => {
            let mut ft = vec![0u8; 0x28];
            ft[0..4].copy_from_slice(b"FLIM");
            ft[4..6].copy_from_slice(&0xFEFFu16.to_le_bytes());
            ft[6..8].copy_from_slice(&0x14u16.to_le_bytes());
            ft[8..0x0C].copy_from_slice(&0x0202_0000u32.to_le_bytes());
            ft[0x0C..0x10].copy_from_slice(&((body.len() + 0x28) as u32).to_le_bytes());
            ft[0x10..0x12].copy_from_slice(&1u16.to_le_bytes());
            ft[0x14..0x18].copy_from_slice(b"imag");
            ft[0x18..0x1C].copy_from_slice(&0x14u32.to_le_bytes());
            ft
        }
    };
    footer[0x1C..0x1E].copy_from_slice(&(info.width as u16).to_le_bytes());
    footer[0x1E..0x20].copy_from_slice(&(info.height as u16).to_le_bytes());
    footer[0x20..0x22].copy_from_slice(&info.alignment.to_le_bytes());
    footer[0x22] = info.format;
    footer[0x23] = info.flags;
    footer[0x24..0x28].copy_from_slice(&(body.len() as u32).to_le_bytes());
    let mut out = body;
    out.extend_from_slice(&footer);
    Ok(out)
}

/// `bflim_mip_count`: stored mip levels (>= 1).
pub fn mip_count(data: &[u8]) -> Result<usize, String> {
    let i = bflim::info(data)?;
    let ti = TexInfo::from(&i);
    let (sw, sh, _) = stored_dims(&ti);
    let f = fmt_or_rgba8(i.format);
    let base = tiled_size(sw, sh, f);
    let body = data.len() - 0x28;
    if base == 0 || body < base {
        return Ok(1);
    }
    let (mut levels, mut remaining, mut w, mut h) = (1, body - base, sw, sh);
    while remaining > 0 && (w > 1 || h > 1) {
        w = (w / 2).max(1);
        h = (h / 2).max(1);
        let size = tiled_size(w.max(8), h.max(8), f);
        if size > remaining {
            break;
        }
        remaining -= size;
        levels += 1;
    }
    Ok(levels)
}

/// RGBA8 pixels of a PNG, converted like Pillow's `convert("RGBA")` (palette + tRNS, grey, 16-bit high byte).
pub fn read_png_rgba(path: &Path) -> Result<(usize, usize, Vec<u8>), String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.shown()))?;
    read_png_rgba_bytes(&data, &path.shown())
}

/// `read_png_rgba` of PNG bytes (`what` names the source in error messages).
pub fn read_png_rgba_bytes(data: &[u8], what: &str) -> Result<(usize, usize, Vec<u8>), String> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(data));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = dec.read_info().map_err(|e| format!("cannot identify image file {what}: {e}"))?;
    let mut buf = vec![0u8; reader.output_buffer_size().ok_or("PNG too large")?];
    let frame = reader.next_frame(&mut buf).map_err(|e| format!("{what}: {e}"))?;
    let (w, h) = (frame.width as usize, frame.height as usize);
    let src = &buf[..frame.buffer_size()];
    let line = frame.line_size;
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = &src[y * line..y * line + line];
        for x in 0..w {
            match frame.color_type {
                png::ColorType::Rgba => out.extend_from_slice(&row[x * 4..x * 4 + 4]),
                png::ColorType::Rgb => out.extend_from_slice(&[row[x * 3], row[x * 3 + 1], row[x * 3 + 2], 255]),
                png::ColorType::GrayscaleAlpha => out.extend_from_slice(&[row[x * 2], row[x * 2], row[x * 2], row[x * 2 + 1]]),
                png::ColorType::Grayscale => out.extend_from_slice(&[row[x], row[x], row[x], 255]),
                png::ColorType::Indexed => return Err("palette PNG was not expanded".into()),
            }
        }
    }
    Ok((w, h, out))
}

/// PNG dimensions only (Pillow `Image.open(...).size`).
pub fn png_size(path: &Path) -> Result<(usize, usize), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.shown()))?;
    let reader = png::Decoder::new(std::io::BufReader::new(file)).read_info().map_err(|e| format!("cannot identify image file {}: {e}", path.shown()))?;
    let i = reader.info();
    Ok((i.width as usize, i.height as usize))
}

fn is_p2(v: usize) -> bool {
    v & v.wrapping_sub(1) == 0
}

/// `validate_bflim_replacement`: (warnings, errors) for a PNG of `png_w` x `png_h` replacing `orig`.
pub fn validate_replacement(orig: &[u8], png_w: usize, png_h: usize, allow_resize: bool) -> Result<(Vec<String>, Vec<String>), String> {
    let mut warnings = vec![];
    let mut errors = vec![];
    let bi = bflim::info(orig)?;
    let mut info = TexInfo::from(&bi);
    let resized = (png_w, png_h) != (info.width, info.height);
    if resized && !allow_resize {
        errors.push(format!(
            "PNG is {png_w}x{png_h} but the BFLIM is {}x{}; resize it with nearest-neighbour, or pass --allow-resize to store the new dimensions (the game stretches it to the pane)",
            info.width, info.height
        ));
    }
    if resized && allow_resize {
        warnings.push(format!(
            "texture resized {}x{} -> {png_w}x{png_h}; the BFLIM stores the new size, but the layout's pane/UVs are unchanged, so the picture is scaled by the game and mip levels do not exist for it",
            info.width, info.height
        ));
        info.width = png_w;
        info.height = png_h;
    }
    for (value, axis) in [(info.width, "width"), (info.height, "height")] {
        if !is_p2(value) {
            warnings.push(format!("{axis} {value} is not a power of two; the PICA200 pads it to the next one"));
        }
        if value > 2048 {
            errors.push(format!("{axis} {value} exceeds the 3DS maximum texture size of 2048"));
        }
    }
    let (sw, sh, orient) = stored_dims(&info);
    let padded = if orient != 0 { (sh, sw) } else { (sw, sh) };
    if padded != (info.width, info.height) {
        warnings.push(format!("stored texture is padded to {}x{}; the padding shows when UVs leave 0..1", padded.0, padded.1));
    }
    let mips = mip_count(orig)?;
    if mips > 1 {
        warnings.push(format!(
            "the BFLIM stores {mips} mip levels; only the base level is replaced and the rest stay as the retail image (distant views may differ)"
        ));
    }
    if matches!(info.format, 10 | 11) {
        warnings.push(format!("{} is lossy: re-encoding changes pixels slightly. Use an RGBA8 source asset if you need an exact image", bi.format_name));
    }
    if matches!(info.format, 12 | 13) {
        warnings.push(format!("{} is a 4-bit per-pixel mask; only 16 grey levels are stored", bi.format_name));
    }
    if info.width * info.height > 1024 * 1024 {
        warnings.push("a texture this large competes with the map for 3DS VRAM (6 MiB total)".into());
    }
    Ok((warnings, errors))
}

/// `png_to_bflim`: dimensions and format from `orig` (else the PNG's `.meta.json`, else RGBA8 at the PNG size).
pub fn png_to_bflim(png_path: &Path, orig: Option<&[u8]>, allow_resize: bool) -> Result<Vec<u8>, String> {
    let (w, h, rgba) = read_png_rgba(png_path)?;
    let mut info: Option<TexInfo> = None;
    if let Some(o) = orig {
        info = Some(TexInfo::from(&bflim::info(o)?));
    } else {
        let meta = png_path.with_extension("meta.json");
        if let Ok(Ok(m)) = std::fs::read_to_string(&meta).map(|t| crate::json::loads(&t)) {
            let g = |k: &str| m.get(k).and_then(|v| v.as_int());
            if let (Some(mw), Some(mh), Some(mf), Some(fl)) = (g("width"), g("height"), g("format"), g("flags")) {
                info = Some(TexInfo { width: mw as usize, height: mh as usize, format: mf as u8, flags: fl as u8, alignment: g("alignment").unwrap_or(0) as u16 });
            }
        }
    }
    let info = match info {
        None => TexInfo { width: w, height: h, format: 9, flags: 0, alignment: 0 },
        Some(i) if allow_resize => TexInfo { width: w, height: h, ..i },
        Some(i) => i,
    };
    encode_bflim(&rgba, w, h, &info, orig)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uncompressed_formats_round_trip_through_the_decoder() {
        // a 16x8 gradient with alpha, every tiled format the decoder knows (lossless where the format holds the data)
        let (w, h) = (16, 8);
        let mut img = vec![];
        for y in 0..h {
            for x in 0..w {
                img.extend_from_slice(&[(x * 16) as u8, (y * 32) as u8, ((x + y) * 8) as u8, if x % 2 == 0 { 255 } else { 0 }]);
            }
        }
        for f in [Fmt::Rgba8, Fmt::Rgb8, Fmt::Rgba4, Fmt::Rgba5551, Fmt::Rgb565, Fmt::La8, Fmt::La4, Fmt::L8, Fmt::A8, Fmt::L4, Fmt::A4] {
            let enc = encode_tiled(&img, w, h, w, h, f).unwrap();
            assert_eq!(enc.len(), tiled_size(w, h, f), "{f:?}");
            let dec = crate::pica_tex::decode_tiled(&enc, w, h, f).unwrap();
            let again = encode_tiled(&dec, w, h, w, h, f).unwrap();
            assert_eq!(again, enc, "{f:?}: encode(decode(x)) != x");
        }
    }

    #[test]
    fn etc1_flat_colour_block() {
        // a flat colour must come back within one modifier step
        let img: Vec<u8> = (0..64).flat_map(|_| [200u8, 100, 50, 255]).collect();
        let enc = encode_etc1(&img, 8, 8, false);
        assert_eq!(enc.len(), 32);
        let dec = crate::pica_tex::decode_etc1(&enc, 8, 8, false).unwrap();
        for p in dec.chunks(4) {
            for c in 0..3 {
                assert!((p[c] as i32 - img[c] as i32).abs() <= 8, "{p:?}");
            }
        }
    }
}
