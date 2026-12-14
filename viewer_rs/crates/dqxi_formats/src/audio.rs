//! BCSTM (streamed music) to WAV, and BCSAR unpacking. Port of `tools/audio_tool.py` (read side;
//! the encoders come with RP3g).

use std::path::Path;

fn rd_u32(d: &[u8], o: usize) -> Result<u32, String> {
    d.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| format!("unpack out of range at {o:#x}"))
}
fn rd_u16(d: &[u8], o: usize) -> Result<u16, String> {
    d.get(o..o + 2).map(|b| u16::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| format!("unpack out of range at {o:#x}"))
}
fn rd_i16(d: &[u8], o: usize) -> Result<i16, String> {
    rd_u16(d, o).map(|v| v as i16)
}

#[derive(Clone, Debug)]
pub struct BcstmInfo {
    /// 0 = PCM8, 1 = PCM16, 2 = DSP-ADPCM
    pub codec: u8,
    pub looped: bool,
    pub channels: u16,
    pub sample_rate: u32,
    pub loop_start: u32,
    pub total_samples: u32,
    pub block_count: u32,
    pub block_size: u32,
    pub samples_per_block: u32,
    pub last_block_size: u32,
    pub last_block_samples: u32,
    pub channel_coeffs: Vec<[(i32, i32); 8]>,
}

pub fn parse_info(data: &[u8]) -> Result<(BcstmInfo, usize), String> {
    if data.len() < 0x40 || &data[..4] != b"CSTM" {
        return Err("Invalid BCSTM stream header (expected CSTM)".into());
    }
    let info_off = rd_u32(data, 0x18)? as usize;
    let data_off = rd_u32(data, 0x30)? as usize;
    let b = |o: usize| data.get(o).copied().ok_or_else(|| format!("unpack out of range at {o:#x}"));
    let fmt = b(info_off + 0x20)?;
    let looped = b(info_off + 0x21)? != 0;
    let ch_cnt = rd_u16(data, info_off + 0x22)?;
    let u = |o: usize| rd_u32(data, info_off + o);
    let (rate, loop_start, total) = (u(0x24)?, u(0x28)?, u(0x2C)?);
    let (blk_cnt, blk_size, spl_per_blk) = (u(0x30)?, u(0x34)?, u(0x38)?);
    let (last_size, last_spl) = (u(0x3C)?, u(0x40)?);
    let _ = u(0x44)?;
    let ch_table_ref = u(0x1C)? as usize;
    let ch_table_pos = info_off + 8 + ch_table_ref;
    let reported = rd_u32(data, ch_table_pos)? as usize;
    let mut coeffs = Vec::with_capacity(reported);
    for c in 0..reported {
        let ref_off = rd_u32(data, ch_table_pos + 4 + c * 8 + 4)? as usize;
        let ch_info_pos = ch_table_pos + ref_off;
        let adpcm_ref = rd_u32(data, ch_info_pos + 4)? as usize;
        let adpcm_pos = ch_info_pos + adpcm_ref;
        let mut pairs = [(0i32, 0i32); 8];
        for (k, pair) in pairs.iter_mut().enumerate() {
            *pair = (rd_i16(data, adpcm_pos + k * 4)? as i32, rd_i16(data, adpcm_pos + k * 4 + 2)? as i32);
        }
        coeffs.push(pairs);
    }
    Ok((
        BcstmInfo {
            codec: fmt,
            looped,
            channels: ch_cnt,
            sample_rate: rate,
            loop_start,
            total_samples: total,
            block_count: blk_cnt,
            block_size: blk_size,
            samples_per_block: spl_per_blk,
            last_block_size: last_size,
            last_block_samples: last_spl,
            channel_coeffs: coeffs,
        },
        data_off + 0x20,
    ))
}

fn clamp16(v: i64) -> i64 {
    v.clamp(-32768, 32767)
}

/// One 8-byte DSP-ADPCM frame (14 samples); `None` when fewer than 8 bytes remain.
fn decode_frame(data: &[u8], pos: usize, c: &[(i32, i32); 8], h1: &mut i64, h2: &mut i64, out: &mut Vec<i64>) -> bool {
    if pos + 8 > data.len() {
        return false;
    }
    let header = data[pos];
    let (c0, c1) = c[((header >> 4) & 7) as usize];
    let scale = header & 0xF;
    for i in 0..7 {
        let byte = data[pos + 1 + i];
        for nib in [(byte >> 4) & 0xF, byte & 0xF] {
            let val = if nib < 8 { nib as i64 } else { nib as i64 - 16 };
            let s = clamp16(val * (1i64 << scale) + ((c0 as i64 * *h1 + c1 as i64 * *h2 + 1024) >> 11));
            *h2 = *h1;
            *h1 = s;
            out.push(s);
        }
    }
    true
}

/// Linear PCM16 (little endian), sample rate, channel count — `decode_bcstm`.
pub fn decode(data: &[u8]) -> Result<(Vec<u8>, u32, u16), String> {
    let (info, start) = parse_info(data)?;
    let py_slice = |a: usize, len: usize| -> &[u8] {
        let a = a.min(data.len());
        &data[a..(a + len).min(data.len())]
    };
    if info.codec == 1 {
        let raw = py_slice(start, info.total_samples as usize * info.channels as usize * 2);
        return Ok((raw.to_vec(), info.sample_rate, info.channels));
    }
    if info.codec == 0 {
        let raw = py_slice(start, info.total_samples as usize * info.channels as usize);
        let mut out = Vec::with_capacity(raw.len() * 2);
        for &b in raw {
            out.extend_from_slice(&(((b as i32 - 128) << 8) as i16).to_le_bytes());
        }
        return Ok((out, info.sample_rate, info.channels));
    }
    let nch = info.channels as usize;
    if info.channel_coeffs.is_empty() && nch > 0 && info.block_count > 0 {
        return Err("list index out of range".into());
    }
    let mut chans: Vec<Vec<i64>> = vec![Vec::new(); nch];
    let mut hists = vec![(0i64, 0i64); nch];
    let mut pos = start;
    for blk in 0..info.block_count {
        let last = blk == info.block_count - 1;
        let cur = (if last { info.last_block_size } else { info.block_size }) as usize;
        let target = (if last { info.last_block_samples } else { info.samples_per_block }) as usize;
        for (ch, samples_out) in chans.iter_mut().enumerate() {
            let ch_start = pos;
            let mut ch_pos = ch_start;
            let (mut h1, mut h2) = hists[ch];
            let coeffs = info.channel_coeffs.get(ch).unwrap_or(&info.channel_coeffs[0]);
            let mut samples = Vec::new();
            while samples.len() < target && ch_pos + 8 <= ch_start + cur {
                if !decode_frame(data, ch_pos, coeffs, &mut h1, &mut h2, &mut samples) {
                    break; // python would spin forever here (truncated file); stop instead
                }
                ch_pos += 8;
            }
            samples.truncate(target);
            samples_out.extend(samples);
            hists[ch] = (h1, h2);
            pos += (cur + 0x1F) & !0x1F;
        }
    }
    for c in &mut chans {
        c.truncate(info.total_samples as usize);
    }
    if nch == 0 {
        return Err("list index out of range".into());
    }
    let mut out = Vec::new();
    match nch {
        1 => {
            for &s in &chans[0] {
                out.extend_from_slice(&(s as i16).to_le_bytes());
            }
        }
        2 => {
            for (a, b) in chans[0].iter().zip(&chans[1]) {
                out.extend_from_slice(&(*a as i16).to_le_bytes());
                out.extend_from_slice(&(*b as i16).to_le_bytes());
            }
        }
        _ => {} // python interleaves only mono and stereo
    }
    Ok((out, info.sample_rate, info.channels))
}

/// What Python's `wave` module writes for 16-bit PCM.
pub fn wav_bytes(pcm: &[u8], rate: u32, channels: u16) -> Result<Vec<u8>, String> {
    if channels < 1 {
        return Err("bad # of channels".into());
    }
    if rate == 0 {
        return Err("bad frame rate".into());
    }
    let len = pcm.len() as u32;
    let mut out = Vec::with_capacity(44 + pcm.len() + 1);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
    out.extend_from_slice(&(channels * 2).to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(pcm);
    if len & 1 == 1 {
        out.push(0);
    }
    Ok(out)
}

pub fn bcstm_to_wav(data: &[u8], wav: &Path) -> Result<u64, String> {
    let (pcm, rate, ch) = decode(data)?;
    let bytes = wav_bytes(&pcm, rate, ch)?;
    if let Some(p) = wav.parent() {
        crate::extract::mkdirs(p).map_err(|e| e.to_string())?;
    }
    std::fs::write(wav, &bytes).map_err(|e| e.to_string())?;
    Ok(bytes.len() as u64)
}

/// `unpack_bcsar(data, out_dir)`: top-level sections, then embedded CWAV/CWSD files.
pub fn unpack_bcsar(data: &[u8], out_dir: &Path) -> Result<usize, String> {
    crate::extract::mkdirs(out_dir).map_err(|e| e.to_string())?;
    if data.len() < 4 || &data[..4] != b"CSAR" {
        return Err("Invalid BCSAR header".into());
    }
    let hsize = rd_u16(data, 6)? as usize;
    let mut total = 0;
    let mut pos = hsize;
    let mut idx = 0;
    while (pos as isize) < data.len() as isize - 8 {
        let magic = &data[pos..pos + 4];
        let size = rd_u32(data, pos + 4)? as usize;
        if matches!(magic, b"INFO" | b"FILE" | b"STRM") && size >= 8 && size <= data.len() - pos {
            let name = format!("section_{idx}_{}.bin", String::from_utf8_lossy(magic).to_lowercase().trim());
            std::fs::write(out_dir.join(name), &data[pos..pos + size]).map_err(|e| e.to_string())?;
            total += 1;
            idx += 1;
            pos += size;
        } else {
            break;
        }
    }
    let mut pos = hsize;
    let mut n = 0;
    while (pos as isize) < data.len() as isize - 4 {
        let magic = &data[pos..pos + 4];
        if magic == b"CWAV" || magic == b"CWSD" {
            let size = if pos + 12 <= data.len() { rd_u32(data, pos + 8)? as usize } else { 0 };
            if size > 0 && size <= data.len() - pos {
                let name = format!("sound_{n:03}.{}", String::from_utf8_lossy(magic).to_lowercase());
                std::fs::write(out_dir.join(name), &data[pos..pos + size]).map_err(|e| e.to_string())?;
                total += 1;
                n += 1;
                pos += size;
                continue;
            }
        }
        pos += 4;
    }
    Ok(total)
}
