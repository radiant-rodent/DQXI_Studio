//! System.Numerics (.NET 9, x64) float results the SPICA BCH builder depends on, bit for bit: Matrix4x4
//! create / multiply / invert (the SSE path, DirectXMath's XMMatrixInverse), MathF cos / sin, Math.Round.
//! Checked against `BchBuild nettest2`.

/// row-major M11 M12 M13 M14 M21 ... M44
pub type M4 = [f32; 16];

pub const IDENTITY: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];

pub fn scale(s: [f32; 3]) -> M4 { [s[0], 0., 0., 0., 0., s[1], 0., 0., 0., 0., s[2], 0., 0., 0., 0., 1.] }
pub fn translation(t: [f32; 3]) -> M4 { [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., t[0], t[1], t[2], 1.] }
pub fn rot_x(r: f32) -> M4 {
    let (c, s) = (r.cos(), r.sin());
    [1., 0., 0., 0., 0., c, s, 0., 0., -s, c, 0., 0., 0., 0., 1.]
}
pub fn rot_y(r: f32) -> M4 {
    let (c, s) = (r.cos(), r.sin());
    [c, 0., -s, 0., 0., 1., 0., 0., s, 0., c, 0., 0., 0., 0., 1.]
}
pub fn rot_z(r: f32) -> M4 {
    let (c, s) = (r.cos(), r.sin());
    [c, s, 0., 0., -s, c, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.]
}

/// Matrix4x4 operator * (row i = sum_k a[i][k] * b row k; .NET 9 fuses the multiply-adds)
pub fn mul(a: &M4, b: &M4) -> M4 {
    let mut r = [0f32; 16];
    for i in 0..4 {
        for j in 0..4 {
            let mut acc = b[j] * a[i * 4];
            for k in 1..4 {
                acc = b[k * 4 + j].mul_add(a[i * 4 + k], acc);
            }
            r[i * 4 + j] = acc;
        }
    }
    r
}

type V4 = [f32; 4];
fn shuf(a: V4, b: V4, imm: u8) -> V4 { [a[(imm & 3) as usize], a[((imm >> 2) & 3) as usize], b[((imm >> 4) & 3) as usize], b[((imm >> 6) & 3) as usize]] }
fn perm(a: V4, imm: u8) -> V4 { shuf(a, a, imm) }
fn vmul(a: V4, b: V4) -> V4 { [a[0] * b[0], a[1] * b[1], a[2] * b[2], a[3] * b[3]] }
fn vsub(a: V4, b: V4) -> V4 { [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]] }
fn vadd(a: V4, b: V4) -> V4 { [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]] }

/// Matrix4x4.Invert (SSE implementation); NaN matrix when singular
pub fn invert(m: &M4) -> M4 { invert_v(m, INV_VARIANT) }

/// .NET 9 x64: fused multiply-subtract in both cofactor stages, pairwise dot for the determinant, times 1/det
pub const INV_VARIANT: u32 = 3;

pub fn invert_v(m: &M4, var: u32) -> M4 {
    let fms = |a: V4, b: V4, c: V4, f: bool| -> V4 { if f { [(-a[0]).mul_add(b[0], c[0]), (-a[1]).mul_add(b[1], c[1]), (-a[2]).mul_add(b[2], c[2]), (-a[3]).mul_add(b[3], c[3])] } else { vsub(c, vmul(a, b)) } };
    let row = |i: usize| -> V4 { [m[i * 4], m[i * 4 + 1], m[i * 4 + 2], m[i * 4 + 3]] };
    let (r1, r2, r3, r4) = (row(0), row(1), row(2), row(3));
    let t1 = shuf(r1, r2, 0x44);
    let t3 = shuf(r1, r2, 0xEE);
    let t2 = shuf(r3, r4, 0x44);
    let t4 = shuf(r3, r4, 0xEE);
    let row1 = shuf(t1, t2, 0x88);
    let row2 = shuf(t1, t2, 0xDD);
    let row3 = shuf(t3, t4, 0x88);
    let row4 = shuf(t3, t4, 0xDD);

    let mut v00 = perm(row3, 0x50);
    let mut v10 = perm(row4, 0xEE);
    let mut v01 = perm(row1, 0x50);
    let mut v11 = perm(row2, 0xEE);
    let mut v02 = shuf(row3, row1, 0x88);
    let mut v12 = shuf(row4, row2, 0xDD);
    let mut d0 = vmul(v00, v10);
    let mut d1 = vmul(v01, v11);
    let mut d2 = vmul(v02, v12);
    v00 = perm(row3, 0xEE);
    v10 = perm(row4, 0x50);
    v01 = perm(row1, 0xEE);
    v11 = perm(row2, 0x50);
    v02 = shuf(row3, row1, 0xDD);
    v12 = shuf(row4, row2, 0x88);
    d0 = fms(v00, v10, d0, var & 1 != 0);
    d1 = fms(v01, v11, d1, var & 1 != 0);
    d2 = fms(v02, v12, d2, var & 1 != 0);

    v11 = shuf(d0, d2, 0x5D);
    v00 = perm(row2, 0x49);
    v10 = shuf(v11, d0, 0x32);
    v01 = perm(row1, 0x12);
    v11 = shuf(v11, d0, 0x99);
    let mut v13 = shuf(d1, d2, 0xFD);
    v02 = perm(row4, 0x49);
    v12 = shuf(v13, d1, 0x32);
    let mut v03 = perm(row3, 0x12);
    v13 = shuf(v13, d1, 0x99);
    let mut c0 = vmul(v00, v10);
    let mut c2 = vmul(v01, v11);
    let mut c4 = vmul(v02, v12);
    let mut c6 = vmul(v03, v13);

    v11 = shuf(d0, d2, 0x04);
    v00 = perm(row2, 0x9E);
    v10 = shuf(d0, v11, 0x93);
    v01 = perm(row1, 0x7B);
    v11 = shuf(d0, v11, 0x26);
    v13 = shuf(d1, d2, 0xA4);
    v02 = perm(row4, 0x9E);
    v12 = shuf(d1, v13, 0x93);
    v03 = perm(row3, 0x7B);
    v13 = shuf(d1, v13, 0x26);
    c0 = fms(v00, v10, c0, var & 2 != 0);
    c2 = fms(v01, v11, c2, var & 2 != 0);
    c4 = fms(v02, v12, c4, var & 2 != 0);
    c6 = fms(v03, v13, c6, var & 2 != 0);

    v00 = perm(row2, 0x33);
    v10 = shuf(d0, d2, 0x4A);
    v10 = perm(v10, 0x2C);
    v01 = perm(row1, 0x8D);
    v11 = shuf(d0, d2, 0x4C);
    v11 = perm(v11, 0x93);
    v02 = perm(row4, 0x33);
    v12 = shuf(d1, d2, 0xEA);
    v12 = perm(v12, 0x2C);
    v03 = perm(row3, 0x8D);
    v13 = shuf(d1, d2, 0xEC);
    v13 = perm(v13, 0x93);
    v00 = vmul(v00, v10);
    v01 = vmul(v01, v11);
    v02 = vmul(v02, v12);
    v03 = vmul(v03, v13);
    let c1 = vsub(c0, v00);
    c0 = vadd(c0, v00);
    let c3 = vadd(c2, v01);
    c2 = vsub(c2, v01);
    let c5 = vsub(c4, v02);
    c4 = vadd(c4, v02);
    let c7 = vadd(c6, v03);
    c6 = vsub(c6, v03);
    c0 = perm(shuf(c0, c1, 0xD8), 0xD8);
    c2 = perm(shuf(c2, c3, 0xD8), 0xD8);
    c4 = perm(shuf(c4, c5, 0xD8), 0xD8);
    c6 = perm(shuf(c6, c7, 0xD8), 0xD8);
    let p = vmul(c0, row1);
    let det = match (var >> 3) & 3 {
        0 => (p[0] + p[1]) + (p[2] + p[3]),
        1 => ((p[0] + p[1]) + p[2]) + p[3],
        2 => c0[3].mul_add(row1[3], c0[2].mul_add(row1[2], c0[1].mul_add(row1[1], p[0]))),
        _ => (p[0] + p[2]) + (p[1] + p[3]),
    };
    if det.abs() < f32::from_bits(1) { return [f32::NAN; 16]; }
    let inv = 1.0f32 / det;
    let mut r = [0f32; 16];
    for (i, c) in [c0, c2, c4, c6].iter().enumerate() {
        for k in 0..4 { r[i * 4 + k] = if var & 32 != 0 { c[k] / det } else { c[k] * inv }; }
    }
    r
}

/// H3DBone local transform: CreateScale * RotX * RotY * RotZ * CreateTranslation
pub fn bone_local(s: [f32; 3], r: [f32; 3], t: [f32; 3]) -> M4 {
    let m = mul(&scale(s), &rot_x(r[0]));
    let m = mul(&m, &rot_y(r[1]));
    let m = mul(&m, &rot_z(r[2]));
    mul(&m, &translation(t))
}

/// Matrix3x4 as written (12 floats: M11 M21 M31 M41 M12 ... M43) from / to the full matrix
pub fn to34(m: &M4) -> [f32; 12] { [m[0], m[4], m[8], m[12], m[1], m[5], m[9], m[13], m[2], m[6], m[10], m[14]] }
pub fn from34(a: &[f32; 12]) -> M4 { [a[0], a[4], a[8], 0., a[1], a[5], a[9], 0., a[2], a[6], a[10], 0., a[3], a[7], a[11], 1.] }

/// Math.Round (double, to even) of a float, back to float
pub fn round_even(v: f32) -> f32 { (v as f64).round_ties_even() as f32 }

#[cfg(test)]
mod tests {
    use super::*;

    fn hx(s: &str) -> Vec<f32> { s.split(',').map(|x| f32::from_bits(u32::from_str_radix(x, 16).unwrap())).collect() }
    fn bits(v: &[f32]) -> Vec<u32> { v.iter().map(|f| f.to_bits()).collect() }

    #[test]
    fn matches_system_numerics() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../build/rp/h3d/nettest2.txt");
        let Ok(text) = std::fs::read_to_string(&p) else { return };
        let (mut bad_l, mut bad_w, mut bad_i, mut bad_b, mut bad_f, mut bad_v, mut n) = (0, 0, 0, 0, 0, 0, 0);
        for line in text.lines() {
            let (kind, rest) = line.split_at(2);
            let parts: Vec<&str> = rest.split(';').collect();
            match kind {
                "m " => {
                    n += 1;
                    let a = hx(parts[0]);
                    let l1 = bone_local([a[0], a[1], a[2]], [a[3], a[4], a[5]], [a[6], a[7], a[8]]);
                    let l2 = bone_local([a[9], a[10], a[11]], [a[12], a[13], a[14]], [a[15], a[16], a[17]]);
                    if bits(&l1) != bits(&hx(parts[1])) { bad_l += 1; }
                    let w = mul(&l1, &l2);
                    if bits(&w) != bits(&hx(parts[2])) { bad_w += 1; }
                    let wn: M4 = hx(parts[2]).try_into().unwrap();
                    let inv = invert(&wn);
                    if bits(&inv) != bits(&hx(parts[3])) { bad_i += 1; }
                    let invn: M4 = hx(parts[3]).try_into().unwrap();
                    if bits(&invert(&invn)) != bits(&hx(parts[4])) { bad_b += 1; }
                }
                "f " => {
                    let a = hx(&parts.join(","));
                    let x = a[0];
                    if bits(&[x.cos(), x.sin(), round_even(x), round_even(x * 0.5 + 0.5)]) != bits(&a[1..5]) { bad_f += 1; }
                }
                "v " => {
                    let (v, q) = (parts[0].split(',').collect::<Vec<_>>(), hx(parts[1]));
                    let n_: f32 = v[3].parse::<i32>().unwrap() as f32;
                    let vv = hx(&v[..3].join(","));
                    if bits(&[vv[0] / n_, vv[1] / n_, vv[2] / n_]) != bits(&q) { bad_v += 1; }
                }
                _ => {}
            }
        }
        assert!(n > 100);
        assert_eq!((bad_l, bad_w, bad_i, bad_b, bad_f, bad_v), (0, 0, 0, 0, 0, 0), "local, mul, invert, invert(3x4), cos/sin/round, vec/n of {n}");
    }
}
