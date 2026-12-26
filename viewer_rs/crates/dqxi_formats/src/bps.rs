//! BPS patches as the World Tree Translation team ships them (LayerPatches packages): plain BPS plus an
//! optional JSON note that says "decompress the PACA archive first, recompress the result like this".
//! Written after the reference reader in their translation repository (`cia-patcher/dqxi_cia_patcher.py`).

use serde_json::Value;

const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 18;
const MAX_DIST: usize = 4098;

pub fn crc32(data: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(data);
    c.sum()
}

struct Header {
    source_size: usize,
    target_size: usize,
    meta: Vec<u8>,
    start: usize,
    end: usize,
}

fn varint(p: &[u8], pos: &mut usize, end: usize) -> Result<usize, String> {
    let (mut data, mut shift) = (0u64, 1u64);
    loop {
        if *pos >= end {
            return Err("BPS: truncated number".into());
        }
        let x = p[*pos] as u64;
        *pos += 1;
        data = (x & 0x7F).checked_mul(shift).and_then(|v| data.checked_add(v)).ok_or("BPS: number too large")?;
        if x & 0x80 != 0 {
            return usize::try_from(data).map_err(|_| "BPS: number too large".into());
        }
        shift = shift.checked_mul(128).ok_or("BPS: number too large")?;
        data = data.checked_add(shift).ok_or("BPS: number too large")?;
    }
}

fn open(p: &[u8]) -> Result<Header, String> {
    if p.len() < 19 || &p[..4] != b"BPS1" {
        return Err("BPS: not a BPS patch".into());
    }
    let end = p.len() - 12;
    let mut pos = 4;
    let source_size = varint(p, &mut pos, end)?;
    let target_size = varint(p, &mut pos, end)?;
    let ms = varint(p, &mut pos, end)?;
    // the largest file in the game is far below this; a bigger number is a damaged patch
    if ms > end - pos || target_size > 0x2000_0000 {
        return Err("BPS: damaged header".into());
    }
    Ok(Header { source_size, target_size, meta: p[pos..pos + ms].to_vec(), start: pos + ms, end })
}

fn apply_raw(source: &[u8], p: &[u8], h: &Header) -> Result<Vec<u8>, String> {
    let word = |o: usize| u32::from_le_bytes(p[o..o + 4].try_into().unwrap());
    if crc32(&p[..p.len() - 4]) != word(p.len() - 4) {
        return Err("BPS: the patch file is damaged".into());
    }
    if source.len() != h.source_size || crc32(source) != word(p.len() - 12) {
        return Err("BPS: the original file is not the one this patch expects".into());
    }
    let mut out: Vec<u8> = Vec::with_capacity(h.target_size);
    let (mut src_rel, mut tgt_rel) = (0i64, 0i64);
    let mut pos = h.start;
    while pos < h.end {
        let d = varint(p, &mut pos, h.end)?;
        let (mode, len) = (d & 3, (d >> 2) + 1);
        let o = out.len();
        if len > h.target_size - o {
            return Err("BPS: action past the end of the target".into());
        }
        match mode {
            0 => out.extend_from_slice(source.get(o..o + len).ok_or("BPS: read past the end of the source")?),
            1 => {
                if len > h.end - pos {
                    return Err("BPS: literal past the end of the patch".into());
                }
                out.extend_from_slice(&p[pos..pos + len]);
                pos += len;
            }
            _ => {
                let d = varint(p, &mut pos, h.end)?;
                let delta = if d & 1 != 0 { -((d >> 1) as i64) } else { (d >> 1) as i64 };
                if mode == 2 {
                    src_rel += delta;
                    let s = usize::try_from(src_rel).map_err(|_| "BPS: copy outside the source")?;
                    out.extend_from_slice(s.checked_add(len).and_then(|e| source.get(s..e)).ok_or("BPS: copy outside the source")?);
                    src_rel += len as i64;
                } else {
                    tgt_rel += delta;
                    let s = usize::try_from(tgt_rel).ok().filter(|s| *s < o).ok_or("BPS: copy outside the target")?;
                    // may overlap its own output on purpose (run-length copies)
                    for i in 0..len {
                        out.push(out[s + i]);
                    }
                    tgt_rel += len as i64;
                }
            }
        }
    }
    if out.len() != h.target_size || crc32(&out) != word(p.len() - 8) {
        return Err("BPS: wrong result (checksum)".into());
    }
    Ok(out)
}

/// PACA archive -> the same archive uncompressed (magic "PACK").
fn paca_decompress(raw: &[u8]) -> Result<Vec<u8>, String> {
    if raw.len() < 16 || &raw[..4] != b"PACA" {
        return Err("PACA: not a PACA archive".into());
    }
    let mut out = b"PACK".to_vec();
    out.extend_from_slice(&raw[4..8]);
    out.extend_from_slice(&crate::blz::decompress(&raw[8..]).map_err(|e| e.to_string())?);
    Ok(out)
}

/// Uncompressed archive -> PACA with only the first `k` tokens compressed. The patch names `k`, so the
/// result is the very file their build made.
fn paca_compress(pack: &[u8], k: usize) -> Result<Vec<u8>, String> {
    if pack.len() < 8 || (&pack[..4] != b"PACK" && &pack[..4] != b"PACA") {
        return Err("PACA: not a PACK archive".into());
    }
    let data = &pack[8..];
    let rev: Vec<u8> = data.iter().rev().copied().collect();
    let m = rev.len();
    let key = |r: usize| rev[r] as usize | (rev[r + 1] as usize) << 8 | (rev[r + 2] as usize) << 16;
    let mut head = vec![-1i32; 1 << 24];
    let mut prev = vec![-1i32; m];
    let mut stream = Vec::new(); // tokens in reading order, reversed at the end
    let (mut r, mut count, mut flag_at) = (0usize, 0usize, 0usize);
    while r < m && count < k {
        let (mut best_l, mut best_d) = (0usize, 0usize);
        if r + MIN_MATCH <= m {
            let mut cand = head[key(r)];
            let mut chain = 0;
            while cand >= 0 && r - cand as usize <= MAX_DIST && chain < 128 {
                let c = cand as usize;
                let d = r - c;
                if d >= MIN_MATCH {
                    let max = MAX_MATCH.min(m - r);
                    let mut l = 0;
                    while l < max && rev[r + l] == rev[c + l] {
                        l += 1;
                    }
                    if l > best_l {
                        (best_l, best_d) = (l, d);
                        if l == MAX_MATCH {
                            break;
                        }
                    }
                }
                cand = prev[c];
                chain += 1;
            }
        }
        if count % 8 == 0 {
            flag_at = stream.len();
            stream.push(0);
        }
        let step = if best_l >= MIN_MATCH {
            stream[flag_at] |= 0x80 >> (count % 8);
            stream.push(((best_l - 3) << 4 | (best_d - 3) >> 8 & 0xF) as u8);
            stream.push((best_d - 3) as u8);
            best_l
        } else {
            stream.push(rev[r]);
            1
        };
        for q in r..r + step {
            if q + MIN_MATCH <= m {
                let kq = key(q);
                prev[q] = head[kq];
                head[kq] = q as i32;
            }
        }
        r += step;
        count += 1;
    }
    if count < k {
        return Err("PACA: token count out of range".into());
    }
    let plain = m - r;
    let enc_len = stream.len() + 8;
    let comp = plain + enc_len;
    if comp > m || enc_len > 0xFF_FFFF {
        return Err("PACA: recompression does not fit".into());
    }
    let mut out = b"PACA".to_vec();
    out.extend_from_slice(&(pack.len() as u32).to_le_bytes());
    out.extend_from_slice(&data[..plain]);
    out.extend(stream.iter().rev());
    out.extend_from_slice(&(8u32 << 24 | enc_len as u32).to_le_bytes());
    out.extend_from_slice(&((m - comp) as u32).to_le_bytes());
    // crate::blz::decompress works in place like the game, so this also proves the stream is safe there
    if crate::blz::decompress(&out[8..]).map_err(|e| e.to_string())? != data {
        return Err("PACA: recompressed archive does not read back".into());
    }
    Ok(out)
}

/// Applies one `.bps` entry of a LayerPatches package to the retail file.
pub fn apply(source: &[u8], patch: &[u8]) -> Result<Vec<u8>, String> {
    const NEWER: &str = "this patch uses a feature this version of DQXI Studio does not know; look for a Studio update";
    let h = open(patch)?;
    let note: Value = if h.meta.is_empty() {
        Value::Object(Default::default())
    } else {
        serde_json::from_slice(&h.meta).map_err(|_| "BPS: unreadable note")?
    };
    let obj = note.as_object().ok_or("BPS: unreadable note")?;
    if obj.keys().any(|k| !matches!(k.as_str(), "src" | "dst" | "size" | "crc")) {
        return Err(NEWER.into());
    }
    let unpack = match obj.get("src") {
        None => false,
        Some(v) if v.as_str() == Some("paca") => true,
        Some(_) => return Err(NEWER.into()),
    };
    let tokens = match obj.get("dst") {
        None => None,
        Some(v) => Some(v.as_object().filter(|o| o.len() == 1).and_then(|o| o.get("paca")).and_then(Value::as_u64).ok_or(NEWER)? as usize),
    };
    let size = obj.get("size").and_then(Value::as_u64);
    let crc = obj.get("crc").and_then(Value::as_u64);
    if (unpack || tokens.is_some()) && (size.is_none() || crc.is_none()) {
        return Err("BPS: a repacked file without its checksum".into());
    }
    let plain;
    let source = if unpack {
        plain = paca_decompress(source)?;
        &plain[..]
    } else {
        source
    };
    let mut out = apply_raw(source, patch, &h)?;
    if let Some(k) = tokens {
        out = paca_compress(&out, k)?;
    }
    if size.is_some_and(|s| s != out.len() as u64) || crc.is_some_and(|c| c != crc32(&out) as u64) {
        return Err("BPS: the rebuilt file differs from the patch's checksum".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn num(mut v: usize) -> Vec<u8> {
        let mut o = Vec::new();
        loop {
            let x = (v & 0x7F) as u8;
            v >>= 7;
            if v == 0 {
                o.push(x | 0x80);
                return o;
            }
            o.push(x);
            v -= 1;
        }
    }

    fn patch(src: &[u8], dst: &[u8], meta: &str) -> Vec<u8> {
        let mut p = b"BPS1".to_vec();
        for v in [src.len(), dst.len(), meta.len()] {
            p.extend(num(v));
        }
        p.extend_from_slice(meta.as_bytes());
        p.extend(num((dst.len() - 1) << 2 | 1));
        p.extend_from_slice(dst);
        p.extend(crc32(src).to_le_bytes());
        p.extend(crc32(dst).to_le_bytes());
        let c = crc32(&p);
        p.extend(c.to_le_bytes());
        p
    }

    #[test]
    fn applies_and_refuses() {
        let p = patch(b"old bytes", &[7u8; 300], "");
        assert_eq!(apply(b"old bytes", &p).unwrap(), vec![7u8; 300]);
        assert!(apply(b"other one", &p).unwrap_err().contains("original file"));
        let mut bad = p.clone();
        bad[20] ^= 1;
        assert!(apply(b"old bytes", &bad).is_err());
        assert!(apply(b"a", &patch(b"a", b"b", r#"{"future":1}"#)).unwrap_err().contains("Studio update"));
    }

    #[test]
    fn partial_paca_reads_back() {
        let mut pack = b"PACK".to_vec();
        let mut x = 7u32;
        let body: Vec<u8> = (0..8000).map(|_| { x = x.wrapping_mul(1_103_515_245).wrapping_add(12345); (x >> 28) as u8 & 3 }).collect();
        pack.extend(((body.len() + 8) as u32).to_le_bytes());
        pack.extend(&body);
        for k in [200, 400] {
            let c = paca_compress(&pack, k).unwrap();
            assert!(c.len() < pack.len());
            assert_eq!(paca_decompress(&c).unwrap(), pack);
        }
    }
}
