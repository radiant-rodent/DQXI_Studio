//! BCSTM writer and DSP-ADPCM encoder: port of `tools/dspadpcm_encode.py` and `tools/bcstm_encode.py` (RP3g).
//!
//! The output is byte-identical to the Python tools: the numpy steps are reproduced exactly (`np.rint` rounds half
//! to even, `np.linspace(..., endpoint=False)` is `i * (1 / n)`, `np.interp` is `slope * (x - xp[j]) + fp[j]` with
//! the slope from the two neighbours, and `astype(int16)` truncates).

use crate::paths::Shown;
use crate::audio::{self, BcstmInfo};

pub const SAMPLES_PER_FRAME: usize = 14;
pub const FRAME_BYTES: usize = 8;

/// The eight coefficient pairs Nintendo's SDK ships (Q11), used when a template has no table.
pub const DEFAULT_COEFFS: [(i64, i64); 8] = [(0, 0), (3072, 0), (0, 3072), (3072, 3072), (2048, 1024), (1024, 2048), (2048, 0), (0, 2048)];

/// Interleaved PCM16 (`frames * channels` samples).
#[derive(Clone, Debug)]
pub struct Pcm {
    pub samples: Vec<i16>,
    pub channels: usize,
}

impl Pcm {
    pub fn frames(&self) -> usize {
        if self.channels == 0 { 0 } else { self.samples.len() / self.channels }
    }
    fn channel(&self, c: usize) -> Vec<i32> {
        self.samples.iter().skip(c).step_by(self.channels.max(1)).map(|&s| s as i32).collect()
    }
}

// ---------------------------------------------------------------------------------------------- WAV in

fn u16le(d: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([d[o], d[o + 1]])
}
fn u32le(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}

/// `wav_to_pcm16`: (PCM, rate, channels) from a WAV (Python's `wave` module: PCM, 8 or 16 bit).
pub fn wav_to_pcm16(d: &[u8]) -> Result<(Pcm, u32, usize), String> {
    if d.len() < 12 || &d[..4] != b"RIFF" {
        return Err("file does not start with RIFF id".into());
    }
    if &d[8..12] != b"WAVE" {
        return Err("not a WAVE file".into());
    }
    let mut i = 12;
    let mut fmt: Option<(u16, u16, u32, u16)> = None;
    let mut data: Option<&[u8]> = None;
    while i + 8 <= d.len() {
        let id = &d[i..i + 4];
        let size = u32le(d, i + 4) as usize;
        let body = &d[i + 8..(i + 8 + size).min(d.len())];
        match id {
            b"fmt " => {
                if body.len() < 16 {
                    return Err("fmt chunk too short".into());
                }
                let mut tag = u16le(body, 0);
                if tag == 0xFFFE && body.len() >= 26 {
                    tag = u16le(body, 24); // WAVE_FORMAT_EXTENSIBLE: the sub-format GUID's first word
                }
                fmt = Some((tag, u16le(body, 2), u32le(body, 4), u16le(body, 14)));
            }
            b"data" => {
                if fmt.is_none() {
                    return Err("data chunk before fmt chunk".into());
                }
                data = Some(body);
                break;
            }
            _ => {}
        }
        i += 8 + size + (size & 1);
    }
    let (tag, channels, rate, bits) = fmt.ok_or("fmt chunk and/or data chunk missing")?;
    if tag != 1 {
        return Err(format!("unknown format: {tag}"));
    }
    let raw = data.ok_or("fmt chunk and/or data chunk missing")?;
    let channels = channels as usize;
    let width = (bits as usize).div_ceil(8);
    if channels == 0 || width == 0 {
        return Err("bad # of channels / sample width".into());
    }
    let frames = raw.len() / (channels * width);
    let raw = &raw[..frames * channels * width];
    let samples: Vec<i16> = match width {
        2 => raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect(),
        1 => raw.iter().map(|&b| ((b as i16) - 128) << 8).collect(),
        w => return Err(format!("unsupported WAV sample width {} bits", w * 8)),
    };
    Ok((Pcm { samples, channels }, rate, channels))
}

// ---------------------------------------------------------------------------------------------- resample

/// `np.interp(x, xp, fp)` for ascending `xp` (`left` / `right` = the end values).
fn interp(x: &[f64], xp: &[f64], fp: &[f64]) -> Vec<f64> {
    let n = xp.len();
    let slopes: Vec<f64> = (0..n.saturating_sub(1)).map(|i| (fp[i + 1] - fp[i]) / (xp[i + 1] - xp[i])).collect();
    let mut out = Vec::with_capacity(x.len());
    for &xv in x {
        if xv.is_nan() {
            out.push(xv);
            continue;
        }
        if xv < xp[0] {
            out.push(fp[0]);
            continue;
        }
        if xv > xp[n - 1] {
            out.push(fp[n - 1]);
            continue;
        }
        // largest j with xp[j] <= x
        let j = xp.partition_point(|&v| v <= xv) - 1;
        if j == n - 1 || xp[j] == xv {
            out.push(fp[j]);
            continue;
        }
        let slope = slopes[j];
        let mut r = slope * (xv - xp[j]) + fp[j];
        if r.is_nan() {
            r = slope * (xv - xp[j + 1]) + fp[j + 1];
            if r.is_nan() && fp[j] == fp[j + 1] {
                r = fp[j];
            }
        }
        out.push(r);
    }
    out
}

/// `np.linspace(0, 1, n, endpoint=False)`
fn linspace01(n: usize) -> Vec<f64> {
    let step = 1.0 / n as f64;
    (0..n).map(|i| i as f64 * step).collect()
}

/// `_resample`: linear interpolation to `dst_rate` (truncated to int16 like `astype`).
pub fn resample(pcm: &Pcm, src_rate: u32, dst_rate: u32) -> Pcm {
    let len = pcm.frames();
    if src_rate == dst_rate || src_rate == 0 || len == 0 {
        return pcm.clone();
    }
    // Python's int / int: len * dst is exact in f64 (< 2^53 for any WAV), so the division is correctly rounded
    let n = (((len as u64 * dst_rate as u64) as f64 / src_rate as f64).round_ties_even() as usize).max(1);
    let x_old = linspace01(len);
    let x_new = linspace01(n);
    let mut out = vec![0i16; n * pcm.channels];
    for c in 0..pcm.channels {
        let fp: Vec<f64> = pcm.channel(c).into_iter().map(|v| v as f64).collect();
        for (i, v) in interp(&x_new, &x_old, &fp).into_iter().enumerate() {
            out[i * pcm.channels + c] = v as i16; // trunc toward zero, like astype(int16)
        }
    }
    Pcm { samples: out, channels: pcm.channels }
}

// ---------------------------------------------------------------------------------------------- DSP-ADPCM

/// `np.clip(np.rint(num / step), -8, 7)` for a power-of-two `step`: the division is exact in f64, so this is
/// round-half-to-even of `num / 2^shift`, done in integers.
fn rint_clip(num: i64, step: i64) -> i64 {
    let shift = step.trailing_zeros();
    let q = if shift == 0 {
        num
    } else {
        let q = num >> shift; // floor
        let rem = num - (q << shift);
        let half = 1i64 << (shift - 1);
        if rem > half || (rem == half && q & 1 == 1) { q + 1 } else { q }
    };
    q.clamp(-8, 7)
}

/// `choose_frames`: (predictor, shift) per 14-sample frame, ranked open loop on the source history.
pub fn choose_frames(samples: &[i32], coeffs: &[(i64, i64)]) -> (Vec<u8>, Vec<u8>) {
    let frames = samples.len().div_ceil(SAMPLES_PER_FRAME);
    let mut flat = vec![0i64; frames * SAMPLES_PER_FRAME];
    for (d, &s) in flat.iter_mut().zip(samples) {
        *d = s as i64;
    }
    let np = coeffs.len().min(8);
    let mut pred_out = vec![0u8; frames];
    let mut shift_out = vec![0u8; frames];
    for f in 0..frames {
        let mut best = i64::MAX;
        for (p, &(c0, c1)) in coeffs.iter().enumerate().take(np) {
            let mut residual = [0i64; SAMPLES_PER_FRAME];
            for (k, r) in residual.iter_mut().enumerate() {
                let i = f * SAMPLES_PER_FRAME + k;
                let p1 = if i >= 1 { flat[i - 1] } else { 0 };
                let p2 = if i >= 2 { flat[i - 2] } else { 0 };
                *r = flat[i] - ((c0 * p1 + c1 * p2 + 1024) >> 11);
            }
            for shift in 0..13 {
                let step = 1i64 << shift;
                let err: i64 = residual
                    .iter()
                    .map(|&r| {
                        let e = rint_clip(r, step) * step - r;
                        e * e
                    })
                    .sum();
                if err < best {
                    best = err;
                    pred_out[f] = p as u8;
                    shift_out[f] = shift as u8;
                }
            }
        }
    }
    (pred_out, shift_out)
}

/// `encode_channel`: one channel's PCM into DSP-ADPCM frames, nibbles written against the decoder history.
pub fn encode_channel(samples: &[i32], coeffs: &[(i64, i64)]) -> Vec<u8> {
    let (pred_idx, shifts) = choose_frames(samples, coeffs);
    let frames = pred_idx.len();
    let mut padded = vec![0i64; frames * SAMPLES_PER_FRAME];
    for (d, &s) in padded.iter_mut().zip(samples) {
        *d = s as i64;
    }
    let mut out = Vec::with_capacity(frames * FRAME_BYTES);
    let (mut h1, mut h2) = (0i64, 0i64);
    for f in 0..frames {
        let p = pred_idx[f] as usize;
        let scale = shifts[f] as u32;
        let (c0, c1) = coeffs[p];
        out.push((((p & 7) as u8) << 4) | (scale as u8 & 0xF));
        let target = &padded[f * SAMPLES_PER_FRAME..(f + 1) * SAMPLES_PER_FRAME];
        for pair in target.chunks_exact(2) {
            let nib = |t: i64, h1: &mut i64, h2: &mut i64| -> i64 {
                let pred = (c0 * *h1 + c1 * *h2 + 1024) >> 11;
                let n = rint_clip(t - pred, 1 << scale);
                let s = ((n << scale) + pred).clamp(-32768, 32767);
                *h2 = *h1;
                *h1 = s;
                n
            };
            let hi = nib(pair[0], &mut h1, &mut h2);
            let lo = nib(pair[1], &mut h1, &mut h2);
            out.push((((hi & 0xF) as u8) << 4) | (lo & 0xF) as u8);
        }
    }
    out
}

/// `encode_interleaved`: one DSP-ADPCM stream per channel (a channel's table, else the default one).
pub fn encode_interleaved(pcm: &Pcm, coeffs: Option<&[[(i32, i32); 8]]>) -> Vec<Vec<u8>> {
    use rayon::prelude::*;
    (0..pcm.channels)
        .into_par_iter()
        .map(|ch| {
            let table: Vec<(i64, i64)> = match coeffs.and_then(|c| c.get(ch)) {
                Some(t) => t.iter().map(|&(a, b)| (a as i64, b as i64)).collect(),
                None => DEFAULT_COEFFS.to_vec(),
            };
            encode_channel(&pcm.channel(ch), &table)
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------- BCSTM

fn put_u8(out: &mut [u8], o: usize, v: u8) {
    out[o] = v;
}
fn put_u16(out: &mut [u8], o: usize, v: u16) {
    out[o..o + 2].copy_from_slice(&v.to_le_bytes());
}
fn put_u32(out: &mut [u8], o: usize, v: u32) {
    out[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

/// The shared checks of both builders: (info, audio start, DATA offset, resampled PCM).
fn prepare(template: &[u8], pcm: &Pcm, rate: u32, channels: usize) -> Result<(BcstmInfo, usize, usize, Pcm), String> {
    let (info, audio_start) = audio::parse_info(template)?;
    if channels != info.channels as usize {
        return Err(format!(
            "template has {} channels but WAV has {channels}; convert the WAV to the matching channel count first",
            info.channels
        ));
    }
    let pcm = resample(pcm, rate, info.sample_rate);
    let data_off = u32le(template, 0x30) as usize;
    if audio_start != data_off + 0x20 {
        return Err("unexpected DATA header layout".into());
    }
    let declared = u32le(template, data_off + 4) as usize;
    if data_off + declared > template.len() || template.len() - (data_off + declared) > 31 {
        return Err("DATA section is not the final section; cannot replace safely".into());
    }
    Ok((info, audio_start, data_off, pcm))
}

/// `build_bcstm`: the template with a linear PCM16 payload.
pub fn build_bcstm(template: &[u8], pcm: &Pcm, rate: u32, channels: usize) -> Result<Vec<u8>, String> {
    let (info, audio_start, data_off, pcm) = prepare(template, pcm, rate, channels)?;
    let total = pcm.frames() as u32;
    let mut out = template[..audio_start].to_vec();
    for s in &pcm.samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    while out.len() % 0x20 != 0 {
        out.push(0);
    }
    let io = u32le(template, 0x18) as usize;
    put_u8(&mut out, io + 0x20, 1);
    put_u8(&mut out, io + 0x21, info.looped as u8);
    put_u16(&mut out, io + 0x22, info.channels);
    put_u32(&mut out, io + 0x24, info.sample_rate);
    put_u32(&mut out, io + 0x28, info.loop_start.min(total));
    put_u32(&mut out, io + 0x2C, total);
    put_u32(&mut out, io + 0x30, 1);
    put_u32(&mut out, io + 0x34, total.wrapping_mul(2));
    put_u32(&mut out, io + 0x38, total);
    put_u32(&mut out, io + 0x3C, total.wrapping_mul(2));
    put_u32(&mut out, io + 0x40, total);
    let n = out.len();
    put_u32(&mut out, data_off + 4, (n - data_off) as u32);
    put_u32(&mut out, 0x0C, n as u32);
    Ok(out)
}

/// `build_bcstm_dsp`: the stream re-encoded as DSP-ADPCM in the template's block layout.
pub fn build_bcstm_dsp(template: &[u8], pcm: &Pcm, rate: u32, channels: usize) -> Result<Vec<u8>, String> {
    let (info, audio_start, data_off, pcm) = prepare(template, pcm, rate, channels)?;
    let total = pcm.frames();
    let (mut frames_per_block, mut block_size) =
        if info.codec == 2 && info.samples_per_block as usize % SAMPLES_PER_FRAME == 0 && info.block_size > 0 {
            let f = info.samples_per_block as usize / SAMPLES_PER_FRAME;
            (f, f * 8)
        } else {
            (1024, 8192)
        };
    if block_size % 0x20 != 0 {
        // the hardware wants 32-byte aligned channel blocks
        frames_per_block = frames_per_block.div_ceil(4) * 4;
        block_size = frames_per_block * 8;
    }
    let samples_per_block = frames_per_block * SAMPLES_PER_FRAME;
    let all_zero = info.channel_coeffs.iter().all(|c| c.iter().all(|&(a, b)| a == 0 && b == 0));
    let coeffs = if info.channel_coeffs.is_empty() || all_zero { None } else { Some(info.channel_coeffs.as_slice()) };
    let streams = encode_interleaved(&pcm, coeffs);
    let blocks = total.div_ceil(samples_per_block).max(1);
    let last_samples = total as i64 - (blocks as i64 - 1) * samples_per_block as i64;
    let last_frames = ((last_samples + SAMPLES_PER_FRAME as i64 - 1).div_euclid(SAMPLES_PER_FRAME as i64)).max(1) as usize;
    let last_size = last_frames * 8;

    let mut body = Vec::new();
    for block in 0..blocks {
        let frames = if block < blocks - 1 { frames_per_block } else { last_frames };
        for s in &streams {
            let start = (block * frames_per_block * 8).min(s.len());
            let chunk = &s[start..(start + frames * 8).min(s.len())];
            body.extend_from_slice(chunk);
            body.resize(body.len() + (0x20 - chunk.len() % 0x20) % 0x20, 0);
        }
    }
    while body.len() % 0x20 != 0 {
        body.push(0);
    }
    let mut out = template[..audio_start].to_vec();
    out.extend_from_slice(&body);
    let io = u32le(template, 0x18) as usize;
    let total32 = total as u32;
    put_u8(&mut out, io + 0x20, 2);
    put_u8(&mut out, io + 0x21, info.looped as u8);
    put_u16(&mut out, io + 0x22, channels as u16);
    put_u32(&mut out, io + 0x24, info.sample_rate);
    put_u32(&mut out, io + 0x28, if info.looped { info.loop_start.min(total32) } else { 0 });
    put_u32(&mut out, io + 0x2C, total32);
    put_u32(&mut out, io + 0x30, blocks as u32);
    put_u32(&mut out, io + 0x34, block_size as u32);
    put_u32(&mut out, io + 0x38, samples_per_block as u32);
    put_u32(&mut out, io + 0x3C, last_size as u32);
    put_u32(&mut out, io + 0x40, (last_frames * SAMPLES_PER_FRAME) as u32);
    let n = out.len();
    put_u32(&mut out, data_off + 4, (n - data_off) as u32);
    put_u32(&mut out, 0x0C, n as u32);
    Ok(out)
}

/// `python tools/bcstm_encode.py --template T --wav W --out O [--codec dspadpcm|pcm16]`: the printed line.
pub fn cmd_encode(template: &std::path::Path, wav: &std::path::Path, out: &std::path::Path, codec: &str) -> Result<String, String> {
    let (pcm, rate, channels) = wav_to_pcm16(&std::fs::read(wav).map_err(|e| format!("{}: {e}", wav.shown()))?)?;
    let t = std::fs::read(template).map_err(|e| format!("{}: {e}", template.shown()))?;
    let data = if codec == "dspadpcm" { build_bcstm_dsp(&t, &pcm, rate, channels)? } else { build_bcstm(&t, &pcm, rate, channels)? };
    if let Some(p) = out.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    std::fs::write(out, &data).map_err(|e| format!("{}: {e}", out.shown()))?;
    Ok(format!(
        "wrote {} ({} bytes, {} samples, {rate} Hz, {channels} ch, {codec})",
        crate::level_tools::pstr(out),
        data.len(),
        pcm.frames()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoder_tracks_a_sine() {
        let s: Vec<i32> = (0..1400).map(|i| ((i as f64 * 0.05).sin() * 12000.0) as i32).collect();
        let enc = encode_channel(&s, &DEFAULT_COEFFS);
        assert_eq!(enc.len(), 100 * 8);
        // decode the frames back and compare with the input
        let (mut h1, mut h2, mut worst, mut k) = (0i64, 0i64, 0i64, 0usize);
        for f in 0..100 {
            let hdr = enc[f * 8];
            let (c0, c1) = DEFAULT_COEFFS[(hdr >> 4) as usize & 7];
            let sc = hdr & 15;
            for b in 0..7 {
                let byte = enc[f * 8 + 1 + b];
                for nib in [byte >> 4, byte & 15] {
                    let v = if nib < 8 { nib as i64 } else { nib as i64 - 16 };
                    let x = (v * (1 << sc) + ((c0 * h1 + c1 * h2 + 1024) >> 11)).clamp(-32768, 32767);
                    h2 = h1;
                    h1 = x;
                    worst = worst.max((x - s[k] as i64).abs());
                    k += 1;
                }
            }
        }
        assert!(worst < 2000, "{worst}");
    }

    #[test]
    fn numpy_resample_shapes() {
        let pcm = Pcm { samples: vec![0, 100, 200, 300], channels: 1 };
        let r = resample(&pcm, 4, 8);
        assert_eq!(r.samples, vec![0, 50, 100, 150, 200, 250, 300, 300]);
    }
}
