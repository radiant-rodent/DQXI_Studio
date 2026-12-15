//! CTR-SDK backward LZ77 ("BLZ"), as used by the ExeFS `.code` and PACA archives.
//! Port of `tools/blz.py` (decompression; the bit-matching compressor follows with the export port).

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlzError(pub &'static str);

impl fmt::Display for BlzError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for BlzError {}

/// Decompresses a BLZ stream. The bytes in front of the compressed region are kept as they are,
/// exactly like the Python implementation (and the console loader).
pub fn decompress(data: &[u8]) -> Result<Vec<u8>, BlzError> {
    let n = data.len();
    if n < 8 {
        return Err(BlzError("Input data too small for BLZ stream"));
    }
    let tb = u32::from_le_bytes(data[n - 8..n - 4].try_into().unwrap());
    let extra = u32::from_le_bytes(data[n - 4..].try_into().unwrap()) as usize;
    if extra > 0x0800_0000 {
        return Err(BlzError("BLZ extra size exceeds maximum CTR limit"));
    }
    let (top, bottom) = ((tb & 0xFF_FFFF) as usize, (tb >> 24) as usize);
    if !(8..=11).contains(&bottom) || top < bottom || top > n {
        return Err(BlzError("Invalid BLZ header parameters"));
    }
    let mut out = Vec::with_capacity(n + extra);
    out.extend_from_slice(data);
    out.resize(n + extra, 0);
    let mut dst = out.len();
    let mut src = n - bottom;
    let end = n - top;
    while src > end {
        src -= 1;
        let flag = out[src];
        for i in 0..8 {
            if (flag << i) & 0x80 == 0 {
                if dst <= end || src <= end {
                    return Err(BlzError("BLZ decompression stream corrupted"));
                }
                src -= 1;
                dst -= 1;
                out[dst] = out[src];
            } else {
                if src - end < 2 {
                    return Err(BlzError("BLZ decompression stream truncated token"));
                }
                let tok = ((out[src - 1] as usize) << 8) | out[src - 2] as usize;
                src -= 2;
                let off = (tok & 0xFFF) + 3;
                let len = (tok >> 12) + 3;
                if dst - end < len {
                    return Err(BlzError("BLZ decompression destination underflow"));
                }
                if dst + off > out.len() {
                    return Err(BlzError("BLZ decompression copy offset out of bounds"));
                }
                for _ in 0..len {
                    dst -= 1;
                    out[dst] = out[dst + off];
                }
            }
            if src <= end {
                break;
            }
        }
    }
    if dst != end {
        return Err(BlzError("BLZ decompression stream truncated or unaligned"));
    }
    Ok(out)
}

/// Compresses like the native compressor of `tools/blz.py` (`blz_compress_ex`, the one the Python tools
/// use): hash chains over 3-byte keys, at most 4,096 candidates, closest longest match.
/// `allow_overlap = false` reproduces the CTR-SDK compressor byte for byte (match length capped at the
/// distance; needed for the retail `.code`); `true` allows long overlapping runs (smaller; what repacked
/// PACA files use). `None` when the data does not compress (Python raises "could not be compressed").
pub fn compress(input: &[u8], allow_overlap: bool) -> Option<Vec<u8>> {
    compress_with(input, 4096, 4096, !allow_overlap)
}

/// The translation toolkit's encoder (dq11tool/native/blz.c, docs/dq11patch.js): chain 256, distance up to
/// 4098, overlapping matches allowed. A .dq11patch stores the SHA-256 of files compressed with it, so
/// applying a patch must re-encode with exactly this one.
pub fn compress_toolkit(input: &[u8]) -> Option<Vec<u8>> {
    compress_with(input, 256, 4098, false)
}

fn compress_with(input: &[u8], max_chain: u32, max_dist: i64, cap_overlap: bool) -> Option<Vec<u8>> {
    const HBITS: u32 = 16;
    let n = input.len();
    if n <= 8 {
        return None;
    }
    let hash3 = |q: usize| -> usize {
        ((((input[q] as u32) << 8) ^ ((input[q + 1] as u32) << 4) ^ input[q + 2] as u32).wrapping_mul(2_654_435_761) >> (32 - HBITS)) as usize
    };
    let mut head = vec![-1i32; 1 << HBITS];
    let mut prev = vec![-1i32; n];
    let mut tmp = vec![0u8; n + (n >> 3) + 32];
    let (mut p, mut d, mut inserted) = (n as i64, n as i64, n as i64);
    let mut ok = true;
    'outer: while p > 0 {
        if d < 1 {
            ok = false;
            break;
        }
        d -= 1;
        let flagpos = d as usize;
        tmp[flagpos] = 0;
        for i in 0..8 {
            while inserted > p {
                inserted -= 1;
                if inserted as usize + 3 <= n {
                    let h = hash3(inserted as usize);
                    prev[inserted as usize] = head[h];
                    head[h] = inserted as i32;
                }
            }
            let (mut best_len, mut best_dist) = (0i64, 0i64);
            if p >= 3 {
                let t = p - 3;
                let mut s = head[hash3(t as usize)];
                let mut chain = max_chain;
                while s >= 0 && chain > 0 {
                    chain -= 1;
                    let dist = s as i64 - t;
                    if dist > max_dist {
                        break;
                    }
                    if dist >= 3 {
                        let mut maxlen = 18i64.min(p);
                        if cap_overlap && maxlen > dist {
                            maxlen = dist;
                        }
                        let mut l = 0i64;
                        while l < maxlen && p - 1 - l + dist < n as i64 && input[(p - 1 - l) as usize] == input[(p - 1 - l + dist) as usize] {
                            l += 1;
                        }
                        if l > best_len {
                            best_len = l;
                            best_dist = dist;
                            if l == 18 {
                                break;
                            }
                        }
                    }
                    s = prev[s as usize];
                }
            }
            if best_len >= 3 {
                if d < 2 {
                    ok = false;
                    break 'outer;
                }
                tmp[flagpos] |= 0x80u8 >> i;
                let tok = (((best_len - 3) as u32) << 12) | (best_dist - 3) as u32;
                d -= 1;
                tmp[d as usize] = (tok >> 8) as u8;
                d -= 1;
                tmp[d as usize] = tok as u8;
                p -= best_len;
            } else {
                if d < 1 {
                    ok = false;
                    break 'outer;
                }
                d -= 1;
                p -= 1;
                tmp[d as usize] = input[p as usize];
            }
            if p <= 0 {
                break;
            }
        }
    }
    if !ok || d < 0 || d >= n as i64 {
        return None;
    }
    let cbuf = &tmp[d as usize..n];
    let csize = cbuf.len() as i64;
    let (mut orig, mut cpos) = (n as i64, csize);
    let (mut orig_safe, mut comp_safe) = (0i64, 0i64);
    'scan: while orig > 0 {
        if cpos <= 0 {
            return None;
        }
        cpos -= 1;
        let flag = cbuf[cpos as usize];
        for i in 0..8 {
            if (flag << i) & 0x80 == 0 {
                if cpos < 1 || orig < 1 {
                    return None;
                }
                cpos -= 1;
                orig -= 1;
            } else {
                if cpos < 2 {
                    return None;
                }
                cpos -= 1;
                let len = ((cbuf[cpos as usize] >> 4) & 0xF) as i64 + 3;
                cpos -= 1;
                orig -= len;
                if orig < cpos {
                    orig_safe = orig;
                    comp_safe = cpos;
                    break 'scan;
                }
            }
            if orig <= 0 {
                break;
            }
        }
    }
    let comp_len = csize - comp_safe;
    let pad_off = orig_safe + comp_len;
    let foot_off = (pad_off + 3) & !3;
    let total = foot_off + 8;
    let top = total - orig_safe;
    let bottom = total - pad_off;
    if total >= n as i64 || top > 0xFF_FFFF {
        return None;
    }
    let mut out = vec![0u8; total as usize];
    out[..orig_safe as usize].copy_from_slice(&input[..orig_safe as usize]);
    out[orig_safe as usize..pad_off as usize].copy_from_slice(&cbuf[comp_safe as usize..]);
    out[pad_off as usize..foot_off as usize].fill(0xFF);
    let tb = top as u32 | ((bottom as u32) << 24);
    out[foot_off as usize..foot_off as usize + 4].copy_from_slice(&tb.to_le_bytes());
    out[foot_off as usize + 4..].copy_from_slice(&((n as i64 - total) as u32).to_le_bytes());
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compress_round_trips() {
        let mut data = Vec::new();
        for i in 0..20_000u32 {
            data.extend_from_slice(&(i % 97).to_le_bytes());
            data.push((i * 7 % 13) as u8);
        }
        for overlap in [false, true] {
            let c = compress(&data, overlap).expect("compresses");
            assert!(c.len() < data.len());
            assert_eq!(decompress(&c).unwrap(), data);
        }
    }

    #[test]
    fn rejects_short_and_bad_headers() {
        assert!(decompress(&[0; 4]).is_err());
        // bottom = 0 is invalid
        assert!(decompress(&[0, 0, 0, 0, 0, 0, 0, 0]).is_err());
    }

    /// The retail executable decompresses to the reference hash (skipped without game data).
    #[test]
    fn retail_code_bin() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let Ok(code) = std::fs::read(root.join("original/exefs/.code")) else { return };
        let out = decompress(&code).expect("decompress");
        use sha2::Digest;
        let hex: String = sha2::Sha256::digest(&out).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "dfcd1b7ad170eab3932abfaa702b694e6673dc0a8744bfc070765cc8c8cc24d8");
    }
}
