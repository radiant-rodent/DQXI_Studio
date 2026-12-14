//! ImageSharp 2.1.3's `Resize(w, h, KnownResamplers.Lanczos3)` on an Rgba32 image, bit for bit as it runs on x64 with
//! AVX2 + FMA (what SPICA's H3DTexture does to a picture whose sides are not powers of two):
//! - kernel maps (ResizeKernelMap / PeriodicKernelMap): double weights from float Lanczos3 samples, normalised, stored
//!   as float; the periodic map reuses a row's weights `period` rows later;
//! - rows to Vector4: every byte * (1 / 255f) (the SIMD path Rgba32 always takes, no size threshold), premultiplied;
//! - horizontal then vertical ConvolveCore (the AVX2 + FMA path: four interleaved fused accumulators);
//! - back to bytes: un-premultiplied (division), then round-to-even with saturation for each run of 8 pixels and
//!   `(byte)clamp(v * 255 + 0.5)` for the rest of the row.
//! Checked against .NET by `BchBuild resizetest` (spica::imagesharp tests).

type V4 = [f32; 4];

const EPS: f32 = 0.001;

fn sinc(f: f32) -> f32 {
    if f.abs() > EPS {
        let f = f * std::f32::consts::PI;
        let r = f.sin() / f;
        if r.abs() < EPS { 0.0 } else { r }
    } else {
        1.0
    }
}

fn lanczos3(x: f32) -> f32 {
    let x = if x < 0.0 { -x } else { x };
    if x < 3.0 { sinc(x) * sinc(x / 3.0) } else { 0.0 }
}

/// TolerantMath.Default (epsilon 1e-8)
fn is_zero(a: f64) -> bool { a > -1e-8 && a < 1e-8 }
fn ieee_rem1(a: f64) -> f64 { a - a.round_ties_even() }
fn t_ceil(a: f64) -> f64 { if is_zero(ieee_rem1(a)) { a.round_ties_even() } else { a.ceil() } }
fn t_floor(a: f64) -> f64 { if is_zero(ieee_rem1(a)) { a.round_ties_even() } else { a.floor() } }

fn gcd(mut a: i64, mut b: i64) -> i64 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

/// one destination index's kernel: first source index and float weights
#[derive(Clone)]
struct Kernel { left: usize, w: Vec<f32> }

fn build_kernel(i: usize, ratio: f64, scale: f64, radius: i64, src: usize) -> Kernel {
    let center = ((i as f64 + 0.5) * ratio) - 0.5;
    let mut left = t_ceil(center - radius as f64) as i64;
    if left < 0 {
        left = 0;
    }
    let mut right = t_floor(center + radius as f64) as i64;
    if right > src as i64 - 1 {
        right = src as i64 - 1;
    }
    let mut vals = vec![];
    let mut sum = 0.0f64;
    for j in left..=right {
        let v = lanczos3(((j as f64 - center) / scale) as f32) as f64;
        sum += v;
        vals.push(v);
    }
    if sum > 0.0 {
        for v in vals.iter_mut() {
            *v /= sum;
        }
    }
    Kernel { left: left as usize, w: vals.iter().map(|&v| v as f32).collect() }
}

/// ResizeKernelMap.Calculate
fn kernel_map(dst: usize, src: usize) -> Vec<Kernel> {
    let ratio = src as f64 / dst as f64;
    let scale = if ratio < 1.0 { 1.0 } else { ratio };
    let radius = t_ceil(scale * 3.0) as i64;
    let period = dst as i64 / gcd(src as i64, dst as i64);
    let center0 = (ratio - 1.0) * 0.5;
    let first_non_negative_left = (radius as f64 - center0 - 1.0) / ratio;
    let mut corner = t_ceil(first_non_negative_left) as i64;
    if is_zero(first_non_negative_left - corner as f64) {
        corner += 1;
    }
    let periodic = 2 * (corner + period) < dst as i64;
    if !periodic {
        return (0..dst).map(|i| build_kernel(i, ratio, scale, radius, src)).collect();
    }
    let start_repeat = (corner + period) as usize;
    let mut ks: Vec<Kernel> = (0..start_repeat).map(|i| build_kernel(i, ratio, scale, radius, src)).collect();
    let bottom = dst - corner as usize;
    for i in start_repeat..bottom {
        let center = ((i as f64 + 0.5) * ratio) - 0.5;
        let left = t_ceil(center - radius as f64) as i64;
        let mut k = ks[i - period as usize].clone();
        k.left = left as usize;
        ks.push(k);
    }
    for i in bottom..dst {
        ks.push(build_kernel(i, ratio, scale, radius, src));
    }
    ks
}

fn fma4(a: V4, b: f32, c: V4) -> V4 { [a[0].mul_add(b, c[0]), a[1].mul_add(b, c[1]), a[2].mul_add(b, c[2]), a[3].mul_add(b, c[3])] }
fn add4(a: V4, b: V4) -> V4 { [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]] }

/// ResizeKernel.ConvolveCore, the Avx2 + Fma path
fn convolve(k: &Kernel, row: &[V4]) -> V4 {
    let n = k.w.len();
    let p = &row[k.left..];
    let (mut a0, mut a1, mut a2, mut a3) = ([0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4]);
    let mut i = 0;
    while i < (n & !3) {
        a0 = fma4(p[i], k.w[i], a0);
        a1 = fma4(p[i + 1], k.w[i + 1], a1);
        a2 = fma4(p[i + 2], k.w[i + 2], a2);
        a3 = fma4(p[i + 3], k.w[i + 3], a3);
        i += 4;
    }
    let (mut s0, mut s1) = (add4(a0, a2), add4(a1, a3));
    if (n & 3) >= 2 {
        s0 = fma4(p[i], k.w[i], s0);
        s1 = fma4(p[i + 1], k.w[i + 1], s1);
        i += 2;
    }
    let mut r = add4(s0, s1);
    if n & 1 != 0 {
        r = fma4(p[i], k.w[i], r);
    }
    r
}

/// PixelOperations<Rgba32>.ToVector4 with Premultiply
fn to_vector4(px: &[u8]) -> Vec<V4> {
    let count = px.len() / 4;
    let mut out: Vec<V4> = (0..count)
        .map(|i| {
            let c = &px[i * 4..i * 4 + 4];
            let f = |b: u8| (1.0f32 / 255.0) * b as f32;
            [f(c[0]), f(c[1]), f(c[2]), f(c[3])]
        })
        .collect();
    for v in out.iter_mut() {
        let w = v[3];
        v[0] *= w;
        v[1] *= w;
        v[2] *= w;
    }
    out
}

/// Vector4.Min(Vector4.Max(v, 0), 255) as SSE maxps / minps do it (a NaN gives the second operand)
fn clamp255(v: f32) -> f32 {
    let m = if v > 0.0 { v } else { 0.0 };
    if m < 255.0 { m } else { 255.0 }
}

/// FromVector4Destructive with Premultiply: un-premultiply, then the byte conversion of `count` pixels
fn from_vector4(v: &mut [V4], out: &mut [u8]) {
    let count = v.len();
    for x in v.iter_mut() {
        let w = x[3];
        x[0] /= w;
        x[1] /= w;
        x[2] /= w;
    }
    let simd = count / 8 * 8;
    for (i, x) in v.iter().enumerate() {
        for c in 0..4 {
            out[i * 4 + c] = if i < simd {
                // cvtps2dq (round to even; NaN -> int.MinValue) then signed / unsigned saturation
                let f = x[c] * 255.0;
                let n: i64 = if f.is_nan() || f.abs() >= 2147483648.0 { i32::MIN as i64 } else { f.round_ties_even() as i64 };
                n.clamp(0, 255) as u8
            } else {
                clamp255(x[c] * 255.0 + 0.5) as u8
            };
        }
    }
}

/// `image.Mutate(c => c.Resize(nw, nh, KnownResamplers.Lanczos3))` on RGBA8 rows top to bottom
pub fn resize_lanczos3(w: usize, h: usize, px: &[u8], nw: usize, nh: usize) -> Vec<u8> {
    if w == nw && h == nh {
        return px.to_vec();
    }
    let hk = kernel_map(nw, w);
    let vk = kernel_map(nh, h);
    // first pass, stored by destination column
    let mut cols: Vec<Vec<V4>> = vec![Vec::with_capacity(h); nw];
    for y in 0..h {
        let row = to_vector4(&px[y * w * 4..(y + 1) * w * 4]);
        for (x, k) in hk.iter().enumerate() {
            cols[x].push(convolve(k, &row));
        }
    }
    let mut out = vec![0u8; nw * nh * 4];
    for y in 0..nh {
        let k = &vk[y];
        let mut row: Vec<V4> = cols.iter().map(|c| convolve(k, c)).collect();
        from_vector4(&mut row, &mut out[y * nw * 4..(y + 1) * nw * 4]);
    }
    out
}

#[cfg(test)]
mod tests {
    /// resizes recorded with ImageSharp by `BchBuild resizetest DIR` (skipped when missing)
    #[test]
    fn matches_imagesharp() {
        let d = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../build/rp/imagesharp");
        let Ok(rd) = std::fs::read_dir(&d) else { return };
        let mut bad = vec![];
        let mut n = 0;
        for e in rd.flatten() {
            let b = std::fs::read(e.path()).unwrap();
            let u = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
            let (w, h, nw, nh) = (u(0), u(1), u(2), u(3));
            let src = &b[16..16 + w * h * 4];
            let want = &b[16 + w * h * 4..];
            let got = super::resize_lanczos3(w, h, src, nw, nh);
            n += 1;
            if got != want {
                let first = got.iter().zip(want).position(|(a, b)| a != b).unwrap_or(0);
                let diff = got.iter().zip(want).filter(|(a, b)| a != b).count();
                bad.push(format!("{} {w}x{h}->{nw}x{nh}: {diff} bytes differ, first at pixel {} ch {} got {} want {}", e.file_name().to_string_lossy(), first / 4, first % 4, got[first], want[first]));
            }
        }
        assert!(bad.is_empty(), "{} of {n} differ:\n{}", bad.len(), bad[..bad.len().min(25)].join("\n"));
    }
}
