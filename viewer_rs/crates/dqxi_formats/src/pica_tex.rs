//! PICA200 texture decoding (Morton-tiled pixel formats and ETC1/ETC1A4), shared by BFLIM and
//! BCH textures. Port of `decode_tiled` / `_decode_etc1` in `tools/texture_tool.py`; the output is
//! RGBA8, rows in stored order (row 0 = first stored tile row), exactly as the Python decoder.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fmt {
    Rgba8,
    Rgb8,
    Rgba5551,
    Rgb565,
    Rgba4,
    La8,
    HiLo8,
    L8,
    A8,
    La4,
    L4,
    A4,
    Etc1,
    Etc1A4,
}

impl Fmt {
    pub fn name(self) -> &'static str {
        match self {
            Fmt::Rgba8 => "RGBA8",
            Fmt::Rgb8 => "RGB8",
            Fmt::Rgba5551 => "RGBA5551",
            Fmt::Rgb565 => "RGB565",
            Fmt::Rgba4 => "RGBA4",
            Fmt::La8 => "LA8",
            Fmt::HiLo8 => "HiLo8",
            Fmt::L8 => "L8",
            Fmt::A8 => "A8",
            Fmt::La4 => "LA4",
            Fmt::L4 => "L4",
            Fmt::A4 => "A4",
            Fmt::Etc1 => "ETC1",
            Fmt::Etc1A4 => "ETC1A4",
        }
    }

    pub fn bpp(self) -> usize {
        match self {
            Fmt::Rgba8 => 32,
            Fmt::Rgb8 => 24,
            Fmt::Rgba5551 | Fmt::Rgb565 | Fmt::Rgba4 | Fmt::La8 | Fmt::HiLo8 => 16,
            Fmt::L8 | Fmt::A8 | Fmt::La4 | Fmt::Etc1A4 => 8,
            Fmt::L4 | Fmt::A4 | Fmt::Etc1 => 4,
        }
    }

    /// PICA200 register codes (GPUREG_TEXUNITn_TYPE), as used inside BCH files.
    pub fn from_pica(code: u32) -> Option<Fmt> {
        Some(match code {
            0 => Fmt::Rgba8,
            1 => Fmt::Rgb8,
            2 => Fmt::Rgba5551,
            3 => Fmt::Rgb565,
            4 => Fmt::Rgba4,
            5 => Fmt::La8,
            6 => Fmt::HiLo8,
            7 => Fmt::L8,
            8 => Fmt::A8,
            9 => Fmt::La4,
            10 => Fmt::L4,
            11 => Fmt::A4,
            12 => Fmt::Etc1,
            13 => Fmt::Etc1A4,
            _ => return None,
        })
    }
}

/// Byte size of a tiled texture.
pub fn tiled_size(w: usize, h: usize, f: Fmt) -> usize {
    w * h * f.bpp() / 8
}

/// Linear pixel (x, y) -> stored pixel index for 8x8 Morton tiles.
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

fn etc1_block(word: u64, alpha: Option<u64>, out: &mut [u8], stride: usize, x0: usize, y0: usize) {
    let bits = |sh: u32, mask: u64| ((word >> sh) & mask) as i32;
    let diff = bits(33, 1) != 0;
    let flip = bits(32, 1) != 0;
    let mut b1 = [0i32; 3];
    let mut b2 = [0i32; 3];
    for (i, (sh5, sh4a, sh4b)) in [(59u32, 60u32, 56u32), (51, 52, 48), (43, 44, 40)].into_iter().enumerate() {
        if diff {
            let c = bits(sh5, 31);
            let mut d = bits(sh5 - 3, 7);
            if d & 4 != 0 {
                d -= 8;
            }
            let c2 = c + d;
            b1[i] = (c << 3) | (c >> 2);
            b2[i] = ((c2 << 3) | (c2 >> 2)) & 255;
        } else {
            b1[i] = bits(sh4a, 15) * 17;
            b2[i] = bits(sh4b, 15) * 17;
        }
    }
    let t1 = ETC_MOD[bits(37, 7) as usize];
    let t2 = ETC_MOD[bits(34, 7) as usize];
    for x in 0..4 {
        for y in 0..4 {
            let k = x * 4 + y;
            let idx = ((((word >> (16 + k)) & 1) << 1) | ((word >> k) & 1)) as usize;
            let second = if flip { y >= 2 } else { x >= 2 };
            let (base, t) = if second { (&b2, &t2) } else { (&b1, &t1) };
            let o = ((y0 + y) * stride + x0 + x) * 4;
            for c in 0..3 {
                out[o + c] = (base[c] + t[idx]).clamp(0, 255) as u8;
            }
            out[o + 3] = match alpha {
                Some(a) => (((a >> ((k as u64) * 4)) & 15) * 17) as u8,
                None => 255,
            };
        }
    }
}

/// ETC1(A4): blocks stored per 8x8 tile in the order (0,0) (4,0) (0,4) (4,4); ETC1A4 puts a
/// 64-bit alpha word before each block.
pub fn decode_etc1(data: &[u8], sw: usize, sh: usize, alpha: bool) -> Result<Vec<u8>, String> {
    let step = if alpha { 16 } else { 8 };
    let count = (sh / 8) * (sw / 8) * 4;
    if data.len() < count * step {
        return Err(format!("ETC1 data too short: {} < {}", data.len(), count * step));
    }
    let mut out = vec![0u8; sw * sh * 4];
    let mut pos = 0;
    let rd = |p: usize| u64::from_le_bytes(data[p..p + 8].try_into().unwrap());
    for ty in (0..sh).step_by(8) {
        for tx in (0..sw).step_by(8) {
            for (bx, by) in [(0, 0), (4, 0), (0, 4), (4, 4)] {
                let a = if alpha { Some(rd(pos)) } else { None };
                let word = rd(pos + step - 8);
                pos += step;
                etc1_block(word, a, &mut out, sw, tx + bx, ty + by);
            }
        }
    }
    Ok(out)
}

/// Decodes Morton-tiled pixel data of format `f` into RGBA8 (sw x sh).
pub fn decode_tiled(data: &[u8], sw: usize, sh: usize, f: Fmt) -> Result<Vec<u8>, String> {
    match f {
        Fmt::Etc1 => return decode_etc1(data, sw, sh, false),
        Fmt::Etc1A4 => return decode_etc1(data, sw, sh, true),
        _ => {}
    }
    let n = sw * sh;
    let need = n * f.bpp() / 8;
    let mut padded;
    let raw: &[u8] = if data.len() < need {
        padded = data.to_vec();
        padded.resize(need, 0);
        &padded
    } else {
        &data[..need]
    };
    let mut out = vec![0u8; n * 4];
    for y in 0..sh {
        for x in 0..sw {
            let s = stored_index(x, y, sw);
            let o = (y * sw + x) * 4;
            let px: [u8; 4] = match f.bpp() {
                4 => {
                    let b = raw[s / 2];
                    let v = if s % 2 == 0 { b & 15 } else { b >> 4 };
                    let v = v * 17;
                    match f {
                        Fmt::L4 => [v, v, v, 255],
                        _ => [255, 255, 255, v], // A4
                    }
                }
                8 => {
                    let v = raw[s];
                    match f {
                        Fmt::L8 => [v, v, v, 255],
                        Fmt::A8 => [255, 255, 255, v],
                        _ => {
                            let l = ((v >> 4) & 15) * 17; // LA4
                            [l, l, l, (v & 15) * 17]
                        }
                    }
                }
                16 => {
                    let v = u16::from_le_bytes([raw[s * 2], raw[s * 2 + 1]]) as u32;
                    let s5 = |x: u32| (x * 255 / 31) as u8;
                    match f {
                        Fmt::Rgba4 => [
                            (((v >> 12) & 15) * 17) as u8,
                            (((v >> 8) & 15) * 17) as u8,
                            (((v >> 4) & 15) * 17) as u8,
                            ((v & 15) * 17) as u8,
                        ],
                        Fmt::Rgba5551 => [s5((v >> 11) & 31), s5((v >> 6) & 31), s5((v >> 1) & 31), ((v & 1) * 255) as u8],
                        Fmt::Rgb565 => [s5((v >> 11) & 31), (((v >> 5) & 63) * 255 / 63) as u8, s5(v & 31), 255],
                        Fmt::La8 => {
                            let l = (v >> 8) as u8;
                            [l, l, l, (v & 255) as u8]
                        }
                        _ => [(v >> 8) as u8, (v & 255) as u8, 0, 255], // HiLo8
                    }
                }
                24 => {
                    let p = &raw[s * 3..s * 3 + 3];
                    [p[2], p[1], p[0], 255]
                }
                _ => {
                    let p = &raw[s * 4..s * 4 + 4];
                    [p[3], p[2], p[1], p[0]]
                }
            };
            out[o..o + 4].copy_from_slice(&px);
        }
    }
    Ok(out)
}

/// `np.rot90(img, 1)`: (h, w) -> (w, h), counter-clockwise.
pub fn rot90(img: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; img.len()];
    // out has h' = w rows, w' = h columns; out[i][j] = img[j][w-1-i]
    for i in 0..w {
        for j in 0..h {
            let s = (j * w + (w - 1 - i)) * 4;
            let d = (i * h + j) * 4;
            out[d..d + 4].copy_from_slice(&img[s..s + 4]);
        }
    }
    out
}

/// `np.transpose(img, (1, 0, 2))`.
pub fn transpose(img: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; img.len()];
    for y in 0..h {
        for x in 0..w {
            let s = (y * w + x) * 4;
            let d = (x * h + y) * 4;
            out[d..d + 4].copy_from_slice(&img[s..s + 4]);
        }
    }
    out
}

/// Top-left `cw x ch` crop of a `w`-wide image.
pub fn crop(img: &[u8], w: usize, cw: usize, ch: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(cw * ch * 4);
    for y in 0..ch {
        out.extend_from_slice(&img[y * w * 4..y * w * 4 + cw * 4]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn morton_matches_python_order() {
        // python: _order(8, 8)[y, x] for a few pixels
        assert_eq!(stored_index(0, 0, 8), 0);
        assert_eq!(stored_index(1, 0, 8), 1);
        assert_eq!(stored_index(0, 1, 8), 2);
        assert_eq!(stored_index(7, 7, 8), 63);
        assert_eq!(stored_index(8, 0, 16), 64);
        assert_eq!(stored_index(0, 8, 16), 128);
    }

    #[test]
    fn rot90_counter_clockwise() {
        // 2x1 image [A B] -> rot90 -> 1x2 column [B; A]
        let img = [1, 0, 0, 0, 2, 0, 0, 0];
        assert_eq!(rot90(&img, 2, 1), vec![2, 0, 0, 0, 1, 0, 0, 0]);
    }
}
