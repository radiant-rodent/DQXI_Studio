//! glTF / GLB model importers on the Rust SPICA port (RP3f part 3b): ports of `tools/monster_import.py` (B1: battle +
//! field model and motions onto a monster family) and `tools/character_import.py` (B2: an NPC model onto a free
//! character variant). The BchBuild specs are built the same way and run in-process through `spica::build`; the
//! donor facts come from `spica::text::info` / `clipdump`, parsed as the Python tools parse BchBuild's text.
//! Every value that reaches a spec is rounded (5 decimals) as in Python, so plain f64 math stands in for numpy.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::json::{self, Py};
use crate::level_tools::{mkdirs, pstr, py_round, read, write, write_text, Exit, R};
use crate::pil::{self, Img};
use crate::pyrepr;

type M4 = [[f64; 4]; 4];
type M3 = [[f64; 3]; 3];

fn err<T>(s: impl Into<String>) -> R<T> {
    Err(Exit::Err(s.into()))
}

// ---------------------------------------------------------------------------------------------- math

const EYE: M4 = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

/// `a @ b` (BLAS dgemm: one fused multiply-add chain per element)
fn mm(a: &M4, b: &M4) -> M4 {
    let mut r = [[0.0; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            // the dgemm kernel's accumulator starts at +0 (so all -0 products sum to +0)
            let mut s = 0.0f64;
            for k in 0..4 {
                s = a[i][k].mul_add(b[k][j], s);
            }
            r[i][j] = s;
        }
    }
    r
}

/// `a @ v` (OpenBLAS dgemv_t: four products, summed (p0 + p2) + (p1 + p3))
fn mv(a: &M4, v: [f64; 4]) -> [f64; 4] {
    let mut r = [0.0; 4];
    for i in 0..4 {
        let p: Vec<f64> = (0..4).map(|k| a[i][k].mul_add(v[k], 0.0)).collect();
        r[i] = (p[0] + p[2]) + (p[1] + p[3]);
    }
    r
}

/// OpenBLAS 0.3.27 `getf2` (what numpy's LAPACK calls for these sizes): left-looking LU of the column-major
/// matrix `f[col][row]`, row updates as fused dot products, the column below the pivot scaled by 1 / pivot.
/// Returns the factors (same layout), the pivots and whether a pivot was exactly zero.
fn getf2<const N: usize>(mut f: [[f64; N]; N]) -> ([[f64; N]; N], [usize; N], bool) {
    let mut piv = [0usize; N];
    let mut singular = false;
    for j in 0..N {
        for i in 0..j {
            let ip = piv[i];
            if ip != i {
                f[j].swap(i, ip);
            }
        }
        for i in 1..j {
            let mut d = 0.0f64;
            for k in 0..i {
                d = f[k][i].mul_add(f[j][k], d);
            }
            f[j][i] -= d;
        }
        // gemv_n tail rows: temp = sum_k a[i][k] * b[k] (fused), y -= temp
        for i in j..N {
            let mut t = 0.0f64;
            for k in 0..j {
                t = f[k][i].mul_add(f[j][k], t);
            }
            if j > 0 {
                f[j][i] = (-1.0f64).mul_add(t, f[j][i]);
            }
        }
        let mut jp = j;
        for i in j + 1..N {
            if f[j][i].abs() > f[j][jp].abs() {
                jp = i;
            }
        }
        piv[j] = jp;
        let p = f[j][jp];
        if p != 0.0 {
            if jp != j {
                for c in 0..=j {
                    f[c].swap(j, jp);
                }
            }
            let r = 1.0 / p;
            for i in j + 1..N {
                f[j][i] *= r;
            }
        } else {
            singular = true;
        }
    }
    (f, piv, singular)
}

/// row blocks of OpenBLAS's trsm kernels (GEMM_UNROLL_M = 4): forward (LT) full blocks of 4, then 2, then 1;
/// backward (LN) the 1 and 2 remainders from the bottom first, then the full blocks
fn trsm_blocks(n: usize, backward: bool) -> Vec<(usize, usize)> {
    let full = n / 4 * 4;
    let mut out = vec![];
    if !backward {
        for s in (0..full).step_by(4) {
            out.push((s, 4));
        }
        let mut at = full;
        for size in [2, 1] {
            if n & size != 0 {
                out.push((at, size));
                at += size;
            }
        }
    } else {
        let mut end = n;
        for size in [1, 2] {
            if n & size != 0 {
                out.push((end - size, size));
                end -= size;
            }
        }
        while end > 0 {
            out.push((end - 4, 4));
            end -= 4;
        }
    }
    out
}

/// OpenBLAS `getrs` for one right-hand side: laswp, then the trsm kernels (unit lower forward, upper backward by
/// the inverted diagonal); inside a block the updates are fused, across blocks the GEMM kernel subtracts a fused
/// product chain
fn getrs<const N: usize>(f: &[[f64; N]; N], piv: &[usize; N], mut b: [f64; N]) -> [f64; N] {
    for i in 0..N {
        b.swap(i, piv[i]);
    }
    for (s, len) in trsm_blocks(N, false) {
        if s > 0 {
            for r in s..s + len {
                let mut acc = 0.0f64;
                for k in 0..s {
                    acc = f[k][r].mul_add(b[k], acc);
                }
                b[r] -= acc;
            }
        }
        for i in s..s + len {
            let bb = b[i];
            for k in i + 1..s + len {
                b[k] = (-bb).mul_add(f[i][k], b[k]);
            }
        }
    }
    for (s, len) in trsm_blocks(N, true) {
        if s + len < N {
            for r in s..s + len {
                let mut acc = 0.0f64;
                for k in s + len..N {
                    acc = f[k][r].mul_add(b[k], acc);
                }
                b[r] -= acc;
            }
        }
        for i in (s..s + len).rev() {
            let bb = b[i] * (1.0 / f[i][i]);
            b[i] = bb;
            for k in s..i {
                b[k] = (-bb).mul_add(f[i][k], b[k]);
            }
        }
    }
    b
}

/// `np.linalg.inv` (dgesv of A against I, as numpy's umath_linalg passes them); Err("Singular matrix")
fn inv<const N: usize>(m: &[[f64; N]; N]) -> R<[[f64; N]; N]> {
    // column-major view of A: f[col][row]
    let mut f = [[0.0; N]; N];
    for r in 0..N {
        for c in 0..N {
            f[c][r] = if INV_T { m[c][r] } else { m[r][c] };
        }
    }
    let (lu, piv, singular) = getf2(f);
    if singular {
        return err("Singular matrix");
    }
    let mut x = [[0.0; N]; N];
    for col in 0..N {
        let mut e = [0.0; N];
        e[col] = 1.0;
        let s = getrs(&lu, &piv, e);
        for i in 0..N {
            if INV_T { x[col][i] = s[i] } else { x[i][col] = s[i] }
        }
    }
    Ok(x)
}
const INV_T: bool = false;

/// the sign numpy's det gives (sign * exp(logdet) from the same LU); only `det < 0` is used
fn det3(m: &M3) -> f64 {
    let mut f = [[0.0; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            f[c][r] = m[r][c];
        }
    }
    let (lu, piv, singular) = getf2(f);
    if singular {
        return 0.0;
    }
    let mut neg = piv.iter().enumerate().filter(|(i, p)| *i != **p).count() % 2 == 1;
    for i in 0..3 {
        if lu[i][i] < 0.0 {
            neg = !neg;
        }
    }
    if neg { -1.0 } else { 1.0 }
}

fn norm(v: &[f64]) -> f64 {
    let mut s = 0.0;
    for x in v {
        s = x.mul_add(*x, s);
    }
    s.sqrt()
}

fn quat_to_mat3(q: &[f64]) -> M3 {
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let n = (x * x + y * y + z * z + w * w).sqrt();
    let n = if n == 0.0 { 1.0 } else { n };
    let (x, y, z, w) = (x / n, y / n, z / n, w / n);
    let (xx, yy, zz) = (x * x, y * y, z * z);
    let (xy, xz, yz) = (x * y, x * z, y * z);
    let (wx, wy, wz) = (w * x, w * y, w * z);
    [
        [1.0 - 2.0 * (yy + zz), 2.0 * (xy - wz), 2.0 * (xz + wy)],
        [2.0 * (xy + wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz - wx)],
        [2.0 * (xz - wy), 2.0 * (yz + wx), 1.0 - 2.0 * (xx + yy)],
    ]
}

fn mat3_to_euler_xyz(r: &M3) -> [f64; 3] {
    let sy = (-r[2][0]).min(1.0).max(-1.0);
    let ry = sy.asin();
    let cy = ry.cos();
    if cy.abs() > 1e-6 {
        [r[2][1].atan2(r[2][2]), ry, r[1][0].atan2(r[0][0])]
    } else {
        [(-r[1][2]).atan2(r[1][1]), ry, 0.0]
    }
}

fn trs_to_mat4(t: &[f64], q: &[f64], s: &[f64]) -> M4 {
    let mut m = EYE;
    let r = quat_to_mat3(q);
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = r[i][j] * s[j];
        }
        m[i][3] = t[i];
    }
    m
}

type Trs = ([f64; 3], [f64; 3], [f64; 3]);

fn mat4_to_trs(m: &M4) -> Trs {
    let t = [m[0][3], m[1][3], m[2][3]];
    let col = |j: usize| [m[0][j], m[1][j], m[2][j]];
    let mut sx = norm(&col(0));
    let sy = norm(&col(1));
    let sz = norm(&col(2));
    let a: M3 = [[m[0][0], m[0][1], m[0][2]], [m[1][0], m[1][1], m[1][2]], [m[2][0], m[2][1], m[2][2]]];
    if det3(&a) < 0.0 {
        sx = -sx;
    }
    let mut r = [[0.0; 3]; 3];
    for (j, s) in [sx, sy, sz].into_iter().enumerate() {
        let d = if s.abs() > 1e-9 { s } else { 1.0 };
        for i in 0..3 {
            r[i][j] = a[i][j] / d;
        }
    }
    (t, mat3_to_euler_xyz(&r), [sx, sy, sz])
}

fn slerp(q0: &[f64], q1: &[f64], u: f64) -> Vec<f64> {
    let unit = |v: &[f64]| {
        let n = norm(v);
        let n = if n == 0.0 { 1.0 } else { n };
        v.iter().map(|x| x / n).collect::<Vec<f64>>()
    };
    let a = unit(q0);
    let mut b = unit(q1);
    let mut d = 0.0;
    for k in 0..a.len() {
        d = a[k].mul_add(b[k], d);
    }
    if d < 0.0 {
        b = b.iter().map(|x| -x).collect();
        d = -d;
    }
    if d > 0.9995 {
        let res: Vec<f64> = a.iter().zip(&b).map(|(x, y)| x + u * (y - x)).collect();
        return unit(&res);
    }
    let theta0 = d.max(-1.0).min(1.0).acos();
    let sin0 = theta0.sin();
    let theta = theta0 * u;
    let s0 = theta.cos() - d * theta.sin() / sin0;
    let s1 = theta.sin() / sin0;
    let res: Vec<f64> = a.iter().zip(&b).map(|(x, y)| s0 * x + s1 * y).collect();
    unit(&res)
}

fn unwrap_angle(prev: f64, mut cur: f64) -> f64 {
    let pi = std::f64::consts::PI;
    let mut d = cur - prev;
    while d > pi {
        cur -= 2.0 * pi;
        d = cur - prev;
    }
    while d < -pi {
        cur += 2.0 * pi;
        d = cur - prev;
    }
    cur
}

// ---------------------------------------------------------------------------------------------- glTF

fn f(v: Option<&Py>) -> Option<f64> {
    v.and_then(Py::as_float)
}
fn list<'a>(v: Option<&'a Py>) -> &'a [Py] {
    v.and_then(Py::as_list).unwrap_or(&[])
}
fn int(v: Option<&Py>) -> R<i64> {
    match v {
        Some(Py::Int(i)) => Ok(*i),
        Some(Py::Bool(b)) => Ok(*b as i64),
        Some(Py::Float(x)) => Ok(*x as i64),
        Some(Py::Str(s)) => crate::level_tools::py_int(s).ok_or_else(|| Exit::Err(format!("invalid literal for int() with base 10: {}", pyrepr::str_repr(s)))),
        Some(other) => err(format!("int() argument must be a string, a bytes-like object or a real number, not '{}'", py_type(other))),
        None => err("int() argument must be a string, a bytes-like object or a real number, not 'NoneType'"),
    }
}
fn key<'a>(d: &'a Py, k: &str) -> R<&'a Py> {
    d.get(k).ok_or_else(|| Exit::Err(pyrepr::str_repr(k)))
}
fn py_type(v: &Py) -> &'static str {
    match v {
        Py::Null => "NoneType",
        Py::Bool(_) => "bool",
        Py::Int(_) => "int",
        Py::Float(_) => "float",
        Py::Str(_) => "str",
        Py::List(_) => "list",
        Py::Dict(_) => "dict",
    }
}
/// Python `str(v)` of a JSON value
fn py_str(v: &Py) -> String {
    match v {
        Py::Null => "None".into(),
        Py::Bool(b) => if *b { "True".into() } else { "False".into() },
        Py::Int(i) => i.to_string(),
        Py::Float(x) => pyrepr::float_repr(*x),
        Py::Str(s) => s.clone(),
        other => json::dumps_compact(other, false),
    }
}
fn floats(v: Option<&Py>, default: &[f64]) -> Vec<f64> {
    match v.and_then(Py::as_list) {
        Some(l) => l.iter().map(|x| x.as_float().unwrap_or(f64::NAN)).collect(),
        None => default.to_vec(),
    }
}

/// an accessor: `count` rows of `n` values (MAT4 rows already row-major)
#[derive(Clone)]
struct Acc {
    n: usize,
    v: Vec<f64>,
}
impl Acc {
    fn len(&self) -> usize {
        if self.n == 0 { 0 } else { self.v.len() / self.n }
    }
    fn row(&self, i: usize) -> &[f64] {
        &self.v[i * self.n..(i + 1) * self.n]
    }
    fn at(&self, i: usize, k: usize) -> f64 {
        self.v[i * self.n + k]
    }
}

fn base64_decode(s: &str) -> R<Vec<u8>> {
    let mut out = vec![];
    let mut buf = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => continue,
        } as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Ok(out)
}

fn resolve_uri(base: &Path, uri: &str) -> R<Vec<u8>> {
    if uri.starts_with("data:") {
        let (_, b64) = uri.split_once(',').ok_or_else(|| Exit::Err("not enough values to unpack (expected 2, got 1)".into()))?;
        return base64_decode(b64);
    }
    read(&base.join(uri))
}

fn load_container(path: &Path) -> R<(Py, Vec<Vec<u8>>)> {
    let raw = read(path)?;
    let base = path.parent().unwrap_or(Path::new("")).to_path_buf();
    let u32at = |o: usize| raw.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    if raw.starts_with(b"glTF") {
        let (version, length) = (u32at(4).unwrap_or(0), u32at(8).unwrap_or(0) as usize);
        if version != 2 {
            return err(format!("unsupported GLB version {version}"));
        }
        let mut off = 12;
        let mut gltf = None;
        let mut bin = vec![];
        while off + 8 <= length.min(raw.len()) {
            let (clen, ctype) = (u32at(off).unwrap() as usize, u32at(off + 4).unwrap());
            off += 8;
            let cdata = &raw[off.min(raw.len())..(off + clen).min(raw.len())];
            off += clen;
            if ctype == 0x4E4F534A {
                gltf = Some(json::loads(&String::from_utf8_lossy(cdata)).map_err(Exit::Err)?);
            } else if ctype == 0x004E4942 {
                bin = cdata.to_vec();
            }
        }
        let Some(gltf) = gltf else { return err("GLB has no JSON chunk") };
        let mut bufs = vec![];
        for (i, b) in list(gltf.get("buffers")).iter().enumerate() {
            match b.get("uri").and_then(Py::as_str) {
                None if i == 0 && b.get("uri").is_none_or(|u| matches!(u, Py::Null)) => bufs.push(bin.clone()),
                Some(u) if !u.is_empty() => bufs.push(resolve_uri(&base, u)?),
                _ => bufs.push(vec![]),
            }
        }
        return Ok((gltf, bufs));
    }
    let gltf = json::loads(&String::from_utf8_lossy(&raw)).map_err(Exit::Err)?;
    let mut bufs = vec![];
    for b in list(gltf.get("buffers")) {
        match b.get("uri").and_then(Py::as_str) {
            Some(u) if !u.is_empty() => bufs.push(resolve_uri(&base, u)?),
            _ => bufs.push(vec![]),
        }
    }
    Ok((gltf, bufs))
}

fn comp(t: i64) -> R<(usize, fn(&[u8]) -> f64)> {
    Ok(match t {
        5120 => (1, |b| b[0] as i8 as f64),
        5121 => (1, |b| b[0] as f64),
        5122 => (2, |b| i16::from_le_bytes([b[0], b[1]]) as f64),
        5123 => (2, |b| u16::from_le_bytes([b[0], b[1]]) as f64),
        5125 => (4, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64),
        5126 => (4, |b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64),
        _ => return err(t.to_string()),
    })
}

fn read_accessor(g: &Py, bufs: &[Vec<u8>], idx: i64) -> R<Acc> {
    let acc = list(g.get("accessors")).get(idx as usize).ok_or_else(|| Exit::Err("list index out of range".into()))?;
    let count = int(acc.get("count"))? as usize;
    let ct = int(acc.get("componentType"))?;
    let (csize, rd) = comp(ct)?;
    let ty = key(acc, "type")?.as_str().unwrap_or("");
    let ncomp = match ty {
        "SCALAR" => 1,
        "VEC2" => 2,
        "VEC3" => 3,
        "VEC4" => 4,
        "MAT4" => 16,
        _ => return err(pyrepr::str_repr(ty)),
    };
    let norm = acc.get("normalized").is_some_and(crate::level_tools::truthy);
    let mut v = vec![0.0; count * ncomp];
    let unpack = |buf: &[u8], o: usize| -> R<Vec<f64>> {
        let need = o + ncomp * csize;
        if need > buf.len() {
            return err(format!("unpack_from requires a buffer of at least {need} bytes for unpacking {} bytes at offset {o} (actual buffer size is {})", ncomp * csize, buf.len()));
        }
        Ok((0..ncomp).map(|k| rd(&buf[o + k * csize..])).collect())
    };
    let views = list(g.get("bufferViews"));
    if let Some(bvi) = acc.get("bufferView") {
        let bv = views.get(int(Some(bvi))? as usize).ok_or_else(|| Exit::Err("list index out of range".into()))?;
        let buf = bufs.get(int(bv.get("buffer"))? as usize).ok_or_else(|| Exit::Err("list index out of range".into()))?;
        let boff = int(bv.get("byteOffset").or(Some(&Py::Int(0))))? as usize + int(acc.get("byteOffset").or(Some(&Py::Int(0))))? as usize;
        let stride = match int(bv.get("byteStride").or(Some(&Py::Int(0))))? as usize {
            0 => ncomp * csize,
            s => s,
        };
        for i in 0..count {
            let vals = unpack(buf, boff + i * stride)?;
            for (k, x) in vals.into_iter().enumerate() {
                v[i * ncomp + k] = if norm && ct != 5126 {
                    match ct {
                        5121 => x / 255.0,
                        5123 => x / 65535.0,
                        5120 => (x / 127.0).max(-1.0),
                        5122 => (x / 32767.0).max(-1.0),
                        _ => x,
                    }
                } else {
                    x
                };
            }
        }
    }
    if let Some(sp) = acc.get("sparse") {
        let scount = int(sp.get("count"))? as usize;
        let iv = key(sp, "indices")?;
        let ibv = &views[int(iv.get("bufferView"))? as usize];
        let ibuf = &bufs[int(ibv.get("buffer"))? as usize];
        let ioff = int(ibv.get("byteOffset").or(Some(&Py::Int(0))))? as usize + int(iv.get("byteOffset").or(Some(&Py::Int(0))))? as usize;
        let (isize, ird) = comp(int(iv.get("componentType"))?)?;
        let vv = key(sp, "values")?;
        let vbv = &views[int(vv.get("bufferView"))? as usize];
        let vbuf = &bufs[int(vbv.get("buffer"))? as usize];
        let voff = int(vbv.get("byteOffset").or(Some(&Py::Int(0))))? as usize + int(vv.get("byteOffset").or(Some(&Py::Int(0))))? as usize;
        let vstride = match int(vbv.get("byteStride").or(Some(&Py::Int(0))))? as usize {
            0 => ncomp * csize,
            s => s,
        };
        for k in 0..scount {
            let si = ird(&ibuf[ioff + k * isize..]) as usize;
            let vals = unpack(vbuf, voff + k * vstride)?;
            v[si * ncomp..si * ncomp + ncomp].copy_from_slice(&vals);
        }
    }
    if ty == "MAT4" {
        let mut t = v.clone();
        for i in 0..count {
            for r in 0..4 {
                for c in 0..4 {
                    t[i * 16 + r * 4 + c] = v[i * 16 + c * 4 + r];
                }
            }
        }
        v = t;
    }
    Ok(Acc { n: ncomp, v })
}

fn m4_of(row: &[f64]) -> M4 {
    let mut m = [[0.0; 4]; 4];
    for r in 0..4 {
        for c in 0..4 {
            m[r][c] = row[r * 4 + c];
        }
    }
    m
}

fn node_local(node: &Py) -> M4 {
    if let Some(m) = node.get("matrix").and_then(Py::as_list) {
        let v: Vec<f64> = m.iter().map(|x| x.as_float().unwrap_or(f64::NAN)).collect();
        let mut out = [[0.0; 4]; 4];
        for r in 0..4 {
            for c in 0..4 {
                out[r][c] = v[c * 4 + r];
            }
        }
        return out;
    }
    trs_to_mat4(&floats(node.get("translation"), &[0.0; 3]), &floats(node.get("rotation"), &[0.0, 0.0, 0.0, 1.0]), &floats(node.get("scale"), &[1.0; 3]))
}

/// `Image.open(io.BytesIO(raw)).convert("RGBA")`
fn decode_image(raw: &[u8]) -> R<Img> {
    if raw.starts_with(b"\x89PNG") {
        let (w, h, px) = crate::texture_write::read_png_rgba_bytes(raw, "<_io.BytesIO>").map_err(Exit::Err)?;
        return Ok(Img::rgba(w, h, px));
    }
    if raw.starts_with(&[0xFF, 0xD8]) {
        return err("JPEG textures are not supported by the Rust importer yet: re-save the texture as PNG");
    }
    err("cannot identify image file <_io.BytesIO object>")
}

fn load_image(g: &Py, bufs: &[Vec<u8>], base: &Path, idx: usize) -> R<Img> {
    let im = list(g.get("images")).get(idx).ok_or_else(|| Exit::Err("list index out of range".into()))?;
    let raw = if let Some(bvi) = im.get("bufferView") {
        let bv = &list(g.get("bufferViews"))[int(Some(bvi))? as usize];
        let buf = &bufs[int(bv.get("buffer"))? as usize];
        let boff = int(bv.get("byteOffset").or(Some(&Py::Int(0))))? as usize;
        let blen = int(bv.get("byteLength"))? as usize;
        buf[boff.min(buf.len())..(boff + blen).min(buf.len())].to_vec()
    } else if let Some(u) = im.get("uri") {
        resolve_uri(base, u.as_str().unwrap_or(""))?
    } else {
        return Ok(Img::new(8, 8, 4, &[200, 200, 200, 255]));
    };
    decode_image(&raw)
}

/// `_fit_3ds_texture`: power-of-two sides in [8, 256]
fn fit_3ds(im: Img) -> Img {
    let p2 = |v: usize| {
        let mut p = 8;
        while p < v && p < 256 {
            p *= 2;
        }
        p.min(256)
    };
    let (nw, nh) = (p2(im.w), p2(im.h));
    if (im.w, im.h) == (nw, nh) {
        return im;
    }
    if im.w <= 64 && im.h <= 64 { pil::resize_nearest(&im, nw, nh) } else { pil::resize_bilinear(&im, nw, nh) }
}

/// `re.sub(r"[^A-Za-z0-9_]+", "_", s)`
fn sub_non_word(s: &str) -> String {
    let mut out = String::new();
    let mut run = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
            run = false;
        } else if !run {
            out.push('_');
            run = true;
        }
    }
    out
}

fn sanitize_bone_names(raw: &[String]) -> Vec<String> {
    let mut used = HashSet::new();
    let mut out = vec![];
    for (i, r) in raw.iter().enumerate() {
        let c = sub_non_word(r.trim()).trim_matches('_').to_string();
        let clean = if c.is_empty() { format!("bone_{i}") } else { c };
        let mut cand = format!("src_{clean}");
        if cand.chars().count() > 48 {
            cand = cand.chars().take(48).collect();
        }
        let base = cand.clone();
        let mut n = 2;
        while used.contains(&cand) {
            cand = format!("{}_{n}", base.chars().take(42).collect::<String>());
            n += 1;
        }
        used.insert(cand.clone());
        out.push(cand);
    }
    out
}

#[derive(Clone)]
struct Joint {
    index: usize,
    node: i64,
    name: String,
    dq_name: String,
    parent: i64,
    anc_world: M4,
    local_mat: M4,
    world_mat: M4,
    t: [f64; 3],
    r: [f64; 3],
    s: [f64; 3],
    vertex_count: usize,
}

#[derive(Clone)]
struct Vert {
    p: [f64; 3],
    uv: [f64; 2],
    n: [f64; 3],
    c: [f64; 4],
    b0: usize,
    w0: f64,
    b1: usize,
    w1: f64,
}

#[derive(Clone)]
struct SrcMesh {
    name: String,
    /// name of the object the mesh belongs to
    node: String,
    material: usize,
    verts: Vec<Vert>,
    tris: Vec<usize>,
}

struct Material {
    name: String,
    image: Img,
    alpha_test: Option<i64>,
    cull: &'static str,
}

struct Track {
    interp: String,
    times: Vec<f64>,
    vals: Acc,
}

struct Clip {
    name: String,
    duration: f64,
    frames: i64,
    tracks: BTreeMap<i64, HashMap<String, Track>>,
}

struct Source {
    nodes: Vec<Py>,
    joints: Vec<Joint>,
    meshes: Vec<SrcMesh>,
    materials: Vec<Material>,
    clips: Vec<Clip>,
}

fn triangulate(raw: &[i64], mode: i64) -> Vec<i64> {
    match mode {
        4 => raw[..raw.len() / 3 * 3].to_vec(),
        5 => {
            let mut t = vec![];
            for i in 0..raw.len().saturating_sub(2) {
                let (a, mut b, mut c) = (raw[i], raw[i + 1], raw[i + 2]);
                if i % 2 == 1 {
                    std::mem::swap(&mut b, &mut c);
                }
                if a != b && b != c && a != c {
                    t.extend([a, b, c]);
                }
            }
            t
        }
        6 => {
            let mut t = vec![];
            for i in 1..raw.len().saturating_sub(1) {
                t.extend([raw[0], raw[i], raw[i + 1]]);
            }
            t
        }
        _ => vec![],
    }
}

/// Python list indexing of a joint (negative from the end)
fn jidx(n: usize, i: i64) -> R<usize> {
    let j = if i < 0 { i + n as i64 } else { i };
    if j < 0 || j >= n as i64 {
        return err("list index out of range");
    }
    Ok(j as usize)
}

impl Source {
    fn load(path: &Path) -> R<Source> {
        let (g, bufs) = load_container(path)?;
        let base = path.parent().unwrap_or(Path::new("")).to_path_buf();
        let nodes: Vec<Py> = list(g.get("nodes")).to_vec();
        let mut node_parent: HashMap<i64, usize> = HashMap::new();
        for (pi, n) in nodes.iter().enumerate() {
            for c in list(n.get("children")) {
                node_parent.insert(int(Some(c))?, pi);
            }
        }
        // node worlds (parents first, memoised like get_w)
        let mut worlds: Vec<Option<M4>> = vec![None; nodes.len()];
        fn get_w(i: usize, nodes: &[Py], parent: &HashMap<i64, usize>, w: &mut Vec<Option<M4>>, depth: usize) -> R<M4> {
            if let Some(m) = w[i] {
                return Ok(m);
            }
            if depth > 990 {
                return err("maximum recursion depth exceeded");
            }
            let lm = node_local(&nodes[i]);
            let m = match parent.get(&(i as i64)) {
                Some(&p) => mm(&get_w(p, nodes, parent, w, depth + 1)?, &lm),
                None => lm,
            };
            w[i] = Some(m);
            Ok(m)
        }
        for i in 0..nodes.len() {
            get_w(i, &nodes, &node_parent, &mut worlds, 0)?;
        }
        let node_world: Vec<M4> = worlds.into_iter().map(|m| m.unwrap()).collect();
        let nw = |ni: i64| -> R<M4> { Ok(node_world[jidx(node_world.len(), ni)?]) };
        let skins = list(g.get("skins"));
        let skinned = !skins.is_empty() && !list(skins[0].get("joints")).is_empty();
        let mut joints: Vec<Joint> = vec![];
        let mut joint_node_to_idx: HashMap<i64, usize> = HashMap::new();
        let mut ibms: Vec<M4> = vec![];
        let make = |ji: usize, ni: i64, raw: &str, dq: &str, set: &HashSet<i64>, map: &HashMap<i64, usize>| -> R<Joint> {
            let pnode = node_parent.get(&ni).copied();
            let parent_ji = match pnode {
                Some(p) if set.contains(&(p as i64)) => map[&(p as i64)] as i64,
                _ => -1,
            };
            let node = &nodes[jidx(nodes.len(), ni)?];
            let (anc, local) = match pnode {
                Some(p) if parent_ji < 0 => (node_world[p], mm(&node_world[p], &node_local(node))),
                _ => (EYE, node_local(node)),
            };
            let (t, r, s) = mat4_to_trs(&local);
            Ok(Joint { index: ji, node: ni, name: raw.to_string(), dq_name: dq.to_string(), parent: parent_ji, anc_world: anc, local_mat: local, world_mat: nw(ni)?, t, r, s, vertex_count: 0 })
        };
        if skinned {
            let skin = &skins[0];
            let jn: Vec<i64> = list(skin.get("joints")).iter().map(|x| int(Some(x))).collect::<R<_>>()?;
            let set: HashSet<i64> = jn.iter().copied().collect();
            for (ji, &ni) in jn.iter().enumerate() {
                joint_node_to_idx.insert(ni, ji);
            }
            if let Some(ib) = skin.get("inverseBindMatrices") {
                let a = read_accessor(&g, &bufs, int(Some(ib))?)?;
                for ji in 0..jn.len() {
                    if ji >= a.len() {
                        return err(format!("index {ji} is out of bounds for axis 0 with size {}", a.len()));
                    }
                    ibms.push(m4_of(a.row(ji)));
                }
            } else {
                for &ni in &jn {
                    ibms.push(inv(&nw(ni)?)?);
                }
            }
            let raw: Vec<String> = jn
                .iter()
                .enumerate()
                .map(|(ji, &ni)| nodes.get(jidx(nodes.len(), ni).unwrap_or(0)).and_then(|n| n.get("name")).and_then(Py::as_str).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or(format!("joint_{ji}")))
                .collect();
            let safe = sanitize_bone_names(&raw);
            for (ji, &ni) in jn.iter().enumerate() {
                joints.push(make(ji, ni, &raw[ji], &safe[ji], &set, &joint_node_to_idx)?);
            }
        } else {
            let mut mesh_nodes: Vec<i64> = nodes.iter().enumerate().filter(|(_, n)| n.contains("mesh")).map(|(i, _)| i as i64).collect();
            if mesh_nodes.is_empty() && !nodes.is_empty() {
                mesh_nodes = vec![0];
            }
            if mesh_nodes.is_empty() {
                joints.push(Joint {
                    index: 0, node: -1, name: "root".into(), dq_name: "src_root".into(), parent: -1, anc_world: EYE, local_mat: EYE, world_mat: EYE,
                    t: [0.0; 3], r: [0.0; 3], s: [1.0; 3], vertex_count: 0,
                });
            } else {
                let set: HashSet<i64> = mesh_nodes.iter().copied().collect();
                for (ji, &ni) in mesh_nodes.iter().enumerate() {
                    joint_node_to_idx.insert(ni, ji);
                }
                let raw: Vec<String> = mesh_nodes
                    .iter()
                    .enumerate()
                    .map(|(ji, &ni)| nodes[ni as usize].get("name").and_then(Py::as_str).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or(format!("part_{ji}")))
                    .collect();
                let safe = sanitize_bone_names(&raw);
                for (ji, &ni) in mesh_nodes.iter().enumerate() {
                    joints.push(make(ji, ni, &raw[ji], &safe[ji], &set, &joint_node_to_idx)?);
                }
            }
        }
        // materials
        let texs = list(g.get("textures"));
        let mut materials = vec![];
        for (mi, gm) in list(g.get("materials")).iter().enumerate() {
            let pbr = gm.get("pbrMetallicRoughness");
            let bcf = floats(pbr.and_then(|p| p.get("baseColorFactor")), &[1.0; 4]);
            let mut img = None;
            if let Some(bct) = pbr.and_then(|p| p.get("baseColorTexture"))
                && let Some(ti) = bct.get("index") {
                    let ti = int(Some(ti))? as usize;
                    if ti < texs.len()
                        && let Some(src) = texs[ti].get("source") {
                            img = Some(load_image(&g, &bufs, &base, int(Some(src))? as usize)?);
                        }
                }
            let img = match img {
                Some(i) => i,
                None => {
                    let mut c: Vec<u8> = bcf.iter().take(4).map(|c| ((c * 255.0).round_ties_even() as i64).clamp(0, 255) as u8).collect();
                    while c.len() < 4 {
                        c.push(if c.len() == 3 { 255 } else { 0 });
                    }
                    Img::new(8, 8, 4, &c)
                }
            };
            let alpha_mode = gm.get("alphaMode").and_then(Py::as_str).unwrap_or("OPAQUE");
            let alpha_test = if alpha_mode == "MASK" { Some((f(gm.get("alphaCutoff")).unwrap_or(0.5) * 255.0).round_ties_even() as i64) } else { None };
            let cull = if gm.get("doubleSided").is_some_and(crate::level_tools::truthy) { "none" } else { "back" };
            let raw_name = gm.get("name").and_then(Py::as_str).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or(format!("mat_{mi}"));
            let nm = sub_non_word(&raw_name).trim_matches('_').to_string();
            materials.push(Material { name: if nm.is_empty() { format!("mat_{mi}") } else { nm }, image: fit_3ds(img), alpha_test, cull });
        }
        if materials.is_empty() {
            materials.push(Material { name: "default_mat".into(), image: Img::new(8, 8, 4, &[210, 210, 210, 255]), alpha_test: None, cull: "back" });
        }
        // meshes
        let gmeshes = list(g.get("meshes"));
        let mut mesh_nodes: Vec<i64> = nodes.iter().enumerate().filter(|(_, n)| n.contains("mesh")).map(|(i, _)| i as i64).collect();
        if mesh_nodes.is_empty() && !gmeshes.is_empty() {
            mesh_nodes = vec![-1];
        }
        let bind: Option<Vec<M4>> = if skinned { Some(joints.iter().enumerate().map(|(ji, j)| mm(&j.world_mat, &ibms[ji])).collect()) } else { None };
        let mut out_meshes = vec![];
        for &ni in &mesh_nodes {
            let (m_idx, m_world) = if ni >= 0 { (int(nodes[ni as usize].get("mesh"))?, node_world[ni as usize]) } else { (0, EYE) };
            let gm = gmeshes.get(m_idx as usize).ok_or_else(|| Exit::Err("list index out of range".into()))?;
            let mname = gm
                .get("name")
                .and_then(Py::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| if ni >= 0 { nodes[ni as usize].get("name").and_then(Py::as_str).filter(|s| !s.is_empty()).map(str::to_string) } else { None })
                .unwrap_or(format!("mesh_{m_idx}"));
            let node_name = nodes.get(ni.max(0) as usize).and_then(|n| n.get("name")).and_then(Py::as_str).filter(|s| !s.is_empty()).unwrap_or(&mname).to_string();
            let prims = list(gm.get("primitives"));
            for (pi, prim) in prims.iter().enumerate() {
                let mode = int(prim.get("mode").or(Some(&Py::Int(4))))?;
                if !(4..=6).contains(&mode) {
                    continue;
                }
                let attrs = prim.get("attributes").cloned().unwrap_or(Py::dict());
                let Some(pos_i) = attrs.get("POSITION") else { continue };
                let pos = read_accessor(&g, &bufs, int(Some(pos_i))?)?;
                let nvert = pos.len();
                let acc_of = |k: &str| -> R<Option<Acc>> { attrs.get(k).map(|i| int(Some(i)).and_then(|i| read_accessor(&g, &bufs, i))).transpose() };
                let norms = acc_of("NORMAL")?;
                let uvs = acc_of("TEXCOORD_0")?;
                let cols = acc_of("COLOR_0")?;
                let has_joints = skinned && attrs.contains("JOINTS_0") && attrs.contains("WEIGHTS_0");
                let (j0, w0) = if has_joints {
                    (acc_of("JOINTS_0")?.unwrap(), acc_of("WEIGHTS_0")?.unwrap())
                } else {
                    let fb = if !skinned { joint_node_to_idx.get(&ni).copied().unwrap_or(0) } else { 0 } as f64;
                    let mut w = vec![0.0; nvert * 4];
                    for i in 0..nvert {
                        w[i * 4] = 1.0;
                    }
                    (Acc { n: 4, v: vec![fb; nvert * 4] }, Acc { n: 4, v: w })
                };
                let raw_idx: Vec<i64> = match prim.get("indices") {
                    Some(ii) => read_accessor(&g, &bufs, int(Some(ii))?)?.v.iter().map(|&x| x as i64).collect(),
                    None => (0..nvert as i64).collect(),
                };
                let tris = triangulate(&raw_idx, mode);
                if tris.is_empty() {
                    continue;
                }
                let mut verts = vec![];
                for vi in 0..nvert {
                    let mut pairs: Vec<(i64, f64)> = (0..4)
                        .map(|k| (j0.at(vi, k) as i64, w0.at(vi, k)))
                        .filter(|&(j, w)| 0 <= j && (j as usize) < joints.len() && w > 1e-6)
                        .collect();
                    pairs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                    if pairs.is_empty() {
                        pairs = vec![(0, 1.0)];
                    }
                    let (mut b0, mut b1, wb0, wb1);
                    if pairs.len() == 1 {
                        b0 = pairs[0].0 as usize;
                        b1 = b0;
                        wb0 = 1.0;
                        wb1 = 0.0;
                    } else {
                        b0 = pairs[0].0 as usize;
                        b1 = pairs[1].0 as usize;
                        let (rw0, rw1) = (pairs[0].1, pairs[1].1);
                        let tot = rw0 + rw1;
                        let pct0 = if b0 != b1 { (((rw0 / tot) * 100.0).round_ties_even() as i64).clamp(1, 99) } else { 100 };
                        let pct1 = 100 - pct0;
                        wb0 = pct0 as f64 / 100.0;
                        wb1 = pct1 as f64 / 100.0;
                        if pct1 == 0 {
                            b1 = b0;
                        }
                    }
                    let _ = &mut b0;
                    joints[b0].vertex_count += 1;
                    let p_local = [pos.at(vi, 0), pos.at(vi, 1), pos.at(vi, 2), 1.0];
                    let m_bind = match (&bind, attrs.contains("JOINTS_0")) {
                        (Some(bm), true) => {
                            let mut m = [[0.0; 4]; 4];
                            for r in 0..4 {
                                for c in 0..4 {
                                    m[r][c] = wb0 * bm[b0][r][c] + wb1 * bm[b1][r][c];
                                }
                            }
                            m
                        }
                        _ => m_world,
                    };
                    let pw = mv(&m_bind, p_local);
                    let n_w = match &norms {
                        Some(na) => {
                            let nl = [na.at(vi, 0), na.at(vi, 1), na.at(vi, 2)];
                            let rb: M3 = [[m_bind[0][0], m_bind[0][1], m_bind[0][2]], [m_bind[1][0], m_bind[1][1], m_bind[1][2]], [m_bind[2][0], m_bind[2][1], m_bind[2][2]]];
                            let nw = match inv(&rb) {
                                Ok(iv) => {
                                    let mut o = [0.0; 3];
                                    for i in 0..3 {
                                        let mut s = iv[0][i] * nl[0];
                                        s = iv[1][i].mul_add(nl[1], s);
                                        o[i] = iv[2][i].mul_add(nl[2], s);
                                    }
                                    o
                                }
                                Err(_) => {
                                    let mut o = [0.0; 3];
                                    for i in 0..3 {
                                        let mut s = rb[i][0] * nl[0];
                                        s = rb[i][1].mul_add(nl[1], s);
                                        o[i] = rb[i][2].mul_add(nl[2], s);
                                    }
                                    o
                                }
                            };
                            let ln = norm(&nw);
                            if ln > 1e-8 { [nw[0] / ln, nw[1] / ln, nw[2] / ln] } else { [0.0, 1.0, 0.0] }
                        }
                        None => [0.0, 1.0, 0.0],
                    };
                    let uv = match &uvs { Some(u) => [u.at(vi, 0), u.at(vi, 1)], None => [0.0, 0.0] };
                    let c = match &cols {
                        Some(c) => [c.at(vi, 0), c.at(vi, 1), c.at(vi, 2), if c.n > 3 { c.at(vi, 3) } else { 1.0 }],
                        None => [1.0; 4],
                    };
                    verts.push(Vert { p: [pw[0], pw[1], pw[2]], uv, n: n_w, c, b0, w0: wb0, b1, w1: wb1 });
                }
                let tris: Vec<usize> = tris.iter().map(|&t| jidx(verts.len(), t)).collect::<R<_>>()?;
                if norms.is_none() {
                    let mut acc = vec![[0.0f64; 3]; verts.len()];
                    for t in tris.chunks(3) {
                        let (pa, pb, pc) = (verts[t[0]].p, verts[t[1]].p, verts[t[2]].p);
                        let a = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
                        let b = [pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]];
                        let fnrm = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
                        for &i in t {
                            for k in 0..3 {
                                acc[i][k] += fnrm[k];
                            }
                        }
                    }
                    for (i, v) in verts.iter_mut().enumerate() {
                        let ln = norm(&acc[i]);
                        v.n = if ln > 1e-8 { [acc[i][0] / ln, acc[i][1] / ln, acc[i][2] / ln] } else { [0.0, 1.0, 0.0] };
                    }
                }
                let mut mat_idx = int(prim.get("material").or(Some(&Py::Int(0))))? as usize;
                if mat_idx >= materials.len() {
                    mat_idx = 0;
                }
                out_meshes.push(SrcMesh { name: if prims.len() > 1 { format!("{mname}_{pi}") } else { mname.clone() }, node: node_name.clone(), material: mat_idx, verts, tris });
            }
        }
        // clips
        let mut clips = vec![];
        for (ai, anim) in list(g.get("animations")).iter().enumerate() {
            let name = anim.get("name").and_then(Py::as_str).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or(format!("clip_{ai}"));
            let samplers = list(anim.get("samplers"));
            let mut tracks: BTreeMap<i64, HashMap<String, Track>> = BTreeMap::new();
            let mut max_t = 0.0f64;
            for ch in list(anim.get("channels")) {
                let tgt = ch.get("target").cloned().unwrap_or(Py::dict());
                let (Some(node), Some(path)) = (tgt.get("node").filter(|n| !matches!(n, Py::Null)), tgt.get("path").and_then(Py::as_str)) else { continue };
                if !["translation", "rotation", "scale"].contains(&path) {
                    continue;
                }
                let smp = samplers.get(int(ch.get("sampler"))? as usize).ok_or_else(|| Exit::Err("list index out of range".into()))?;
                let times = read_accessor(&g, &bufs, int(smp.get("input"))?)?.v;
                let vals = read_accessor(&g, &bufs, int(smp.get("output"))?)?;
                let interp = smp.get("interpolation").and_then(Py::as_str).unwrap_or("LINEAR").to_string();
                if let Some(&last) = times.last() {
                    max_t = if last > max_t { last } else { max_t };
                }
                tracks.entry(int(Some(node))?).or_default().insert(path.to_string(), Track { interp, times, vals });
            }
            let frames = ((max_t * 30.0).round_ties_even() as i64).max(1);
            clips.push(Clip { name, duration: max_t, frames, tracks });
        }
        Ok(Source { nodes, joints, meshes: out_meshes, materials, clips })
    }

    fn bounds(&self) -> Py {
        let mut pts = self.meshes.iter().flat_map(|m| m.verts.iter().map(|v| v.p)).peekable();
        let mut d = Py::dict();
        if pts.peek().is_none() {
            d.set("width", 0.0).set("height", 0.0);
            return d;
        }
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        let mut first = true;
        for p in pts {
            for k in 0..3 {
                if first || p[k] < lo[k] {
                    lo[k] = p[k];
                }
                if first || p[k] > hi[k] {
                    hi[k] = p[k];
                }
            }
            first = false;
        }
        let (dx, dz) = (hi[0] - lo[0], hi[2] - lo[2]);
        let w = if dz > dx { dz } else { dx };
        d.set("width", py_round(w, 3)).set("height", py_round(hi[1] - lo[1], 3));
        d
    }

    /// world matrix of every joint at normalised clip time u
    fn sample_world(&self, clip: &Clip, u: f64, scale: f64) -> R<Vec<M4>> {
        let sec = u * clip.duration;
        let eval = |tr: &Track, default: &[f64], quat: bool| -> Vec<f64> {
            let n = tr.times.len();
            if n == 0 {
                return default.to_vec();
            }
            let vals: Vec<&[f64]> = if tr.interp == "CUBICSPLINE" { (0..tr.vals.len()).skip(1).step_by(3).map(|i| tr.vals.row(i)).collect() } else { (0..tr.vals.len()).map(|i| tr.vals.row(i)).collect() };
            if sec <= tr.times[0] || n == 1 {
                return vals[0].to_vec();
            }
            if sec >= tr.times[n - 1] {
                return vals[vals.len() - 1].to_vec();
            }
            let hi = tr.times.partition_point(|&t| t <= sec);
            let lo = hi.saturating_sub(1);
            let hi = hi.min(n - 1);
            if tr.interp == "STEP" || tr.times[hi] <= tr.times[lo] {
                return vals[lo].to_vec();
            }
            let alpha = (sec - tr.times[lo]) / (tr.times[hi] - tr.times[lo]);
            if quat {
                return slerp(vals[lo], vals[hi], alpha);
            }
            vals[lo].iter().zip(vals[hi]).map(|(a, b)| (1.0 - alpha) * a + alpha * b).collect()
        };
        let local = |j: &Joint| -> M4 {
            let tracks = if j.node >= 0 { clip.tracks.get(&j.node) } else { None };
            let Some(nt) = tracks else {
                let mut m = j.local_mat;
                for r in 0..3 {
                    m[r][3] *= scale;
                }
                return m;
            };
            let nd = &self.nodes[j.node as usize];
            let dt = floats(nd.get("translation"), &[0.0; 3]);
            let dq = floats(nd.get("rotation"), &[0.0, 0.0, 0.0, 1.0]);
            let ds = floats(nd.get("scale"), &[1.0; 3]);
            let t = nt.get("translation").map(|x| eval(x, &dt, false)).unwrap_or(dt.clone());
            let q = nt.get("rotation").map(|x| eval(x, &dq, true)).unwrap_or(dq.clone());
            let s = nt.get("scale").map(|x| eval(x, &ds, false)).unwrap_or(ds.clone());
            let mut m = trs_to_mat4(&t, &q, &s);
            if j.parent < 0 {
                m = mm(&j.anc_world, &m);
            }
            for r in 0..3 {
                m[r][3] *= scale;
            }
            m
        };
        let mut worlds: Vec<Option<M4>> = vec![None; self.joints.len()];
        for ji in 0..self.joints.len() {
            let mut chain = vec![ji];
            loop {
                let j = &self.joints[*chain.last().unwrap()];
                if j.parent < 0 || worlds[jidx(self.joints.len(), j.parent)?].is_some() || chain.len() > self.joints.len() {
                    break;
                }
                chain.push(jidx(self.joints.len(), j.parent)?);
            }
            for &c in chain.iter().rev() {
                if worlds[c].is_some() {
                    continue;
                }
                let j = &self.joints[c];
                let lm = local(j);
                worlds[c] = Some(if j.parent >= 0 { mm(&worlds[jidx(self.joints.len(), j.parent)?].ok_or_else(|| Exit::Err("maximum recursion depth exceeded".into()))?, &lm) } else { lm });
            }
        }
        Ok(worlds.into_iter().map(|w| w.unwrap()).collect())
    }

    /// rest worlds with the translation scaled
    fn rest_worlds(&self, scale: f64) -> R<Vec<M4>> {
        let mut out: Vec<M4> = vec![];
        for j in &self.joints {
            let mut lm = j.local_mat;
            for r in 0..3 {
                lm[r][3] *= scale;
            }
            out.push(if j.parent >= 0 { mm(out.get(j.parent as usize).ok_or_else(|| Exit::Err("unsupported operand type(s) for @: 'NoneType' and 'numpy.ndarray'".into()))?, &lm) } else { lm });
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------------------------- donors

fn romfs3d(root: &Path) -> PathBuf {
    root.join("game_data").join("romfs").join("3d")
}

/// `_extract_member`: the unpacked file under game_data/packs/3d, else the member of the RomFS pack
fn extract_member(root: &Path, pack_rel: &str, unpacked_rel: &str, member: &str) -> R<Option<Vec<u8>>> {
    let unpacked = root.join("game_data").join("packs").join("3d").join(unpacked_rel);
    if unpacked.is_file() {
        return Ok(Some(read(&unpacked)?));
    }
    let pk_path = romfs3d(root).join(pack_rel);
    if !pk_path.is_file() {
        return Ok(None);
    }
    let pk = crate::pack::Pack::parse(&read(&pk_path)?).map_err(Exit::Err)?;
    Ok(pk.entries.iter().find(|e| e.name == member).map(|e| pk.data(e).to_vec()))
}

#[derive(Clone)]
struct DonorBone {
    name: String,
    parent: Py,
    t: Vec<f64>,
    r: Vec<f64>,
    s: Vec<f64>,
}

impl DonorBone {
    fn py(&self) -> Py {
        let mut d = Py::dict();
        d.set("name", self.name.as_str()).set("parent", self.parent.clone()).set("t", self.t.clone()).set("r", self.r.clone()).set("s", self.s.clone());
        d
    }
}

struct Donor {
    bones: Vec<DonorBone>,
    template_mat: String,
    template_mesh: i64,
    has_focus_point: bool,
}

fn vec_text(s: &str) -> R<Vec<f64>> {
    s.split(',').map(|v| crate::level_tools::py_float(v).ok_or_else(|| Exit::Err(format!("could not convert string to float: {}", pyrepr::str_repr(v))))).collect()
}

/// one `   bone I NAME parent P t <..> r <..> s <..>` line (re.match of `_parse_donor_bch`)
fn bone_line(l: &str) -> Option<(String, i64, String, String, String)> {
    let rest = l.trim_start();
    if rest.len() == l.len() {
        return None;
    }
    let rest = rest.strip_prefix("bone ")?;
    let (idx, rest) = rest.split_once(' ')?;
    if idx.is_empty() || !idx.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (name, rest) = rest.split_once(' ')?;
    if name.is_empty() {
        return None;
    }
    let rest = rest.strip_prefix("parent ")?;
    let (parent, rest) = rest.split_once(' ')?;
    let pd = parent.strip_prefix('-').unwrap_or(parent);
    if pd.is_empty() || !pd.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let rest = rest.strip_prefix("t <")?;
    let (t, rest) = rest.split_once('>')?;
    let rest = rest.strip_prefix(" r <")?;
    let (r, rest) = rest.split_once('>')?;
    let rest = rest.strip_prefix(" s <")?;
    let (s, _) = rest.split_once('>')?;
    Some((name.to_string(), parent.parse().ok()?, t.to_string(), r.to_string(), s.to_string()))
}

/// `_parse_donor_bch`: from `BchBuild info FILE x`
fn parse_donor(bch: &[u8]) -> R<Donor> {
    let info = crate::spica::text::info(bch, true).map_err(|e| Exit::Err(format!("BchBuild info failed: {e}")))?;
    let lines: Vec<&str> = info.lines().collect();
    let mats: Vec<(String, bool)> = lines
        .iter()
        .filter(|l| l.trim().starts_with("mat "))
        .map(|l| (l.split_whitespace().nth(1).unwrap_or("").to_string(), l.contains("-ss-")))
        .collect();
    let mut meshes: Vec<(i64, usize, u8)> = vec![];
    for l in &lines {
        if l.trim().starts_with("mesh ") && l.contains(" skin Smooth ") && l.contains("BoneIndex:") {
            let bad = || Exit::Err("invalid literal for int() with base 10".into());
            let i = l.split_whitespace().nth(1).and_then(crate::level_tools::py_int).ok_or_else(bad)?;
            let m = l.split(" mat ").nth(1).and_then(|r| r.split_whitespace().next()).and_then(crate::level_tools::py_int).ok_or_else(bad)?;
            // Smooth meshes built by spica::build emit no per-vertex Color stream, so choosing a
            // donor mesh whose vertex format had per-vertex Color (`fixed []`) leaves fixed Color
            // at <0,0,0,0> and renders the model solid black in-game (e.g. m163a mesh 0).
            // Prefer donor meshes with `fixed [Color=X: 0.5 ...]` (tier 2), then any non-zero
            // fixed Color (tier 1), matching `tools/mc_mobs.py:donor_info`.
            let col_tier = if l.contains("fixed [Color=X: 0.5 ") {
                2
            } else if l.contains("fixed [Color=") && !l.contains("fixed [Color=X: 0 Y: 0 Z: 0 ") {
                1
            } else {
                0
            };
            meshes.push((i, m as usize, col_tier));
        }
    }
    if meshes.is_empty() {
        return err("donor BCH has no smooth-skinned mesh");
    }
    let pick_for = |min_tier: u8| -> R<Option<(i64, usize)>> {
        for &(i, m, tier) in &meshes {
            let ss = mats.get(m).ok_or_else(|| Exit::Err("list index out of range".into()))?.1;
            if !ss && tier >= min_tier {
                return Ok(Some((i, m)));
            }
        }
        Ok(None)
    };
    let (mi, mat_idx) = match pick_for(2)? {
        Some(p) => p,
        None => match pick_for(1)? {
            Some(p) => p,
            None => match pick_for(0)? {
                Some(p) => p,
                None => (meshes[0].0, meshes[0].1),
            },
        },
    };
    let mut bones = vec![];
    for l in &lines {
        if let Some((name, parent, t, r, s)) = bone_line(l) {
            bones.push(DonorBone { name, parent: Py::Int(parent), t: vec_text(&t)?, r: vec_text(&r)?, s: vec_text(&s)? });
        }
    }
    let template_mat = mats.get(mat_idx).ok_or_else(|| Exit::Err("list index out of range".into()))?.0.clone();
    Ok(Donor { has_focus_point: bones.iter().any(|b| b.name == "FocusPoint"), bones, template_mat, template_mesh: mi })
}

struct ClipMeta {
    name: String,
    frames: i64,
    looping: bool,
}

/// `_clips_of_bch`: from `BchBuild clipdump FILE`
fn clips_of_bch(bch: &[u8]) -> R<Vec<ClipMeta>> {
    let text = crate::spica::text::clipdump(bch, None).map_err(|e| Exit::Err(format!("BchBuild clipdump failed: {e}")))?;
    let mut out = vec![];
    for l in text.lines() {
        if l.contains(" frames ") && !l.starts_with(' ') {
            let (name, rest) = l.split_once(" frames ").unwrap();
            let fr = rest.split_whitespace().next().unwrap_or("");
            let frames = crate::level_tools::py_int(fr).ok_or_else(|| Exit::Err(format!("invalid literal for int() with base 10: {}", pyrepr::str_repr(fr))))?;
            out.push(ClipMeta { name: name.trim().to_string(), frames, looping: l.contains("IsLooping") });
        }
    }
    Ok(out)
}

fn clip_action_map(bxon: Option<&[u8]>) -> R<Vec<(String, Vec<String>)>> {
    let Some(b) = bxon else { return Ok(vec![]) };
    if b.is_empty() {
        return Ok(vec![]);
    }
    let mut by: Vec<(String, Vec<String>)> = vec![];
    for (action, clips) in crate::field_anim::field_bxon_clips(b).map_err(Exit::Err)? {
        for c in clips {
            let i = match by.iter().position(|(k, _)| *k == c) {
                Some(i) => i,
                None => {
                    by.push((c.clone(), vec![]));
                    by.len() - 1
                }
            };
            if !action.is_empty() && !by[i].1.contains(&action) {
                by[i].1.push(action.clone());
            }
        }
    }
    Ok(by)
}

fn first_mesh_index(bones: &[DonorBone]) -> usize {
    bones.iter().position(|b| b.name == "mesh").unwrap_or(bones.len())
}

// ---------------------------------------------------------------------------------------------- inspect

fn inspect_source(root: &Path, source: &str) -> R<Py> {
    let src = Source::load(&crate::level_tools::abs(root, source))?;
    let bones: Vec<Py> = src
        .joints
        .iter()
        .map(|j| {
            let mut d = Py::dict();
            d.set("index", j.index).set("name", j.name.as_str()).set("parent", j.parent).set("vertex_count", j.vertex_count);
            d
        })
        .collect();
    let clips: Vec<Py> = src
        .clips
        .iter()
        .map(|c| {
            let mut d = Py::dict();
            d.set("name", c.name.as_str()).set("duration", py_round(c.duration, 4)).set("frames", c.frames);
            d
        })
        .collect();
    let meshes: Vec<Py> = src
        .meshes
        .iter()
        .map(|m| {
            let mut d = Py::dict();
            d.set("name", m.name.as_str()).set("triangles", m.tris.len() / 3).set("vertices", m.verts.len());
            d
        })
        .collect();
    let mut out = Py::dict();
    out.set("source", pstr(Path::new(source))).set("bones", Py::List(bones)).set("clips", Py::List(clips)).set("meshes", Py::List(meshes)).set("bounds", src.bounds());
    Ok(out)
}

fn fam_members(root: &Path, family: &str, variant: &str, btl: &str) -> R<[Option<Vec<u8>>; 4]> {
    let fv = format!("{family}{variant}");
    Ok([
        extract_member(root, &format!("model/{fv}_h.pack"), &format!("model/{fv}_h/{fv}_h.bch"), &format!("{fv}_h.bch"))?,
        extract_member(root, &format!("model/{fv}_l.pack"), &format!("model/{fv}_l/{fv}_l.bch"), &format!("{fv}_l.bch"))?,
        extract_member(root, &format!("motion/{btl}_btl.pack"), &format!("motion/{btl}_btl/motion_btl.bch"), "motion_btl.bch")?,
        extract_member(root, &format!("motion/{family}_fld.pack"), &format!("motion/{family}_fld/motion_fld.bch"), "motion_fld.bch")?,
    ])
}

fn inspect_family(root: &Path, family: &str, variant: &str, btl_from: Option<&str>) -> R<Py> {
    let btl = btl_from.filter(|s| !s.is_empty()).unwrap_or(family);
    let [h, l, b, fl] = fam_members(root, family, variant, btl)?;
    let btl_bxon = extract_member(root, &format!("motion/{btl}_btl.pack"), &format!("motion/{btl}_btl/battle.bxon"), "battle.bxon")?;
    let mut fld_bxon = extract_member(root, &format!("motion/{family}_fld.pack"), &format!("motion/{family}_fld/field.bxon"), "field.bxon")?;
    let has_field_bxon = fld_bxon.is_some();
    if fld_bxon.is_none() {
        fld_bxon = extract_member(root, "motion/m161_fld.pack", "motion/m161_fld/field.bxon", "field.bxon")?;
    }
    let ba = clip_action_map(btl_bxon.as_deref())?;
    let fa = clip_action_map(fld_bxon.as_deref())?;
    let dh = h.as_deref().map(parse_donor).transpose()?;
    let dl = l.as_deref().map(parse_donor).transpose()?;
    let carriers: Vec<Py> = match &dl {
        Some(d) => {
            let fm = first_mesh_index(&d.bones);
            d.bones.get(2..fm.max(2)).unwrap_or(&[]).iter().map(|b| Py::from(b.name.as_str())).collect()
        }
        None => vec![],
    };
    let clip_list = |bytes: &Option<Vec<u8>>, acts: &[(String, Vec<String>)]| -> R<Py> {
        let Some(b) = bytes else { return Ok(Py::List(vec![])) };
        Ok(Py::List(
            clips_of_bch(b)?
                .into_iter()
                .map(|c| {
                    let a = acts.iter().find(|(k, _)| *k == c.name).map(|(_, v)| v.clone()).unwrap_or_default();
                    let mut d = Py::dict();
                    d.set("name", c.name.as_str()).set("frames", c.frames).set("loop", c.looping).set("actions", a);
                    d
                })
                .collect(),
        ))
    };
    let mut out = Py::dict();
    out.set("family", family)
        .set("variant", variant)
        .set("btl_from", btl)
        .set("has_model_h", h.is_some())
        .set("has_model_l", l.is_some())
        .set("has_btl_pack", b.is_some())
        .set("has_fld_pack", fl.is_some())
        .set("has_field_bxon", has_field_bxon)
        .set("field_carriers", Py::List(carriers))
        .set("battle_clips", clip_list(&b, &ba)?)
        .set("field_clips", clip_list(&fl, &fa)?)
        .set("donor_has_focus_point", dh.as_ref().is_some_and(|d| d.has_focus_point));
    Ok(out)
}

// ---------------------------------------------------------------------------------------------- building

type Resolved = (usize, f64, usize, f64);

/// `_split_mesh_for_palette`: BchBuild vertex arrays, split so a mesh uses at most 20 bones
fn split_for_palette(verts: &[Vert], tris: &[usize], resolve: &dyn Fn(&Vert) -> Resolved) -> Vec<(Vec<Py>, Vec<usize>)> {
    let resolved: Vec<Resolved> = verts.iter().map(resolve).collect();
    let mut batches: Vec<Vec<usize>> = vec![];
    let mut cur: Vec<usize> = vec![];
    let mut bones: HashSet<usize> = HashSet::new();
    for t in tris.chunks(3) {
        if t.len() < 3 {
            break;
        }
        let mut tb: HashSet<usize> = HashSet::new();
        for &i in t {
            tb.insert(resolved[i].0);
            if resolved[i].3 > 0.0 {
                tb.insert(resolved[i].2);
            }
        }
        if bones.union(&tb).count() > 20 && !cur.is_empty() {
            batches.push(std::mem::take(&mut cur));
            bones.clear();
        }
        cur.extend_from_slice(t);
        bones.extend(tb);
    }
    if !cur.is_empty() {
        batches.push(cur);
    }
    let mut out = vec![];
    for batch in batches {
        let mut remap: HashMap<usize, usize> = HashMap::new();
        let mut bv: Vec<Py> = vec![];
        let mut bt = vec![];
        for vi in batch {
            let ni = match remap.get(&vi) {
                Some(&n) => n,
                None => {
                    let n = bv.len();
                    remap.insert(vi, n);
                    let v = &verts[vi];
                    let (b0, w0, b1_raw, w1) = resolved[vi];
                    let b1 = if w1 > 0.0 { b1_raw } else { b0 };
                    bv.push(Py::List(vec![
                        py_round(v.p[0], 5).into(), py_round(v.p[1], 5).into(), py_round(v.p[2], 5).into(), py_round(v.uv[0], 5).into(),
                        py_round(1.0 - v.uv[1], 5).into(), py_round(v.n[0], 5).into(), py_round(v.n[1], 5).into(), py_round(v.n[2], 5).into(),
                        v.c[0].into(), v.c[1].into(), v.c[2].into(), v.c[3].into(), b0.into(), py_round(w0, 4).into(), b1.into(), py_round(w1, 4).into(),
                    ]));
                    n
                }
            };
            bt.push(ni);
        }
        out.push((bv, bt));
    }
    out
}

fn scale_verts(verts: &[Vert], scale: f64) -> Vec<Vert> {
    if (scale - 1.0).abs() < 1e-7 {
        return verts.to_vec();
    }
    verts.iter().map(|v| Vert { p: [v.p[0] * scale, v.p[1] * scale, v.p[2] * scale], ..v.clone() }).collect()
}

fn write_preview_obj(src: &Source, meshes: &[SrcMesh], tex: &[PathBuf], work: &Path) -> R<PathBuf> {
    let obj = work.join("preview.obj");
    let mtl = work.join("preview.mtl");
    let mut ml = vec![];
    for (mi, m) in src.materials.iter().enumerate() {
        ml.push(format!("newmtl {}", m.name));
        ml.push("Ka 0.2 0.2 0.2".into());
        ml.push("Kd 1.0 1.0 1.0".into());
        ml.push(format!("map_Kd {}", tex[mi].file_name().unwrap().to_string_lossy()));
        ml.push(String::new());
    }
    write_text(&mtl, &ml.join("\n"))?;
    let fx = |x: f64| pyrepr::fixed(x, 6);
    let mut ol = vec!["mtllib preview.mtl".to_string()];
    let mut off = 1;
    for m in meshes {
        ol.push(format!("g {}", m.name));
        ol.push(format!("usemtl {}", src.materials[m.material].name));
        for v in &m.verts {
            ol.push(format!("v {} {} {}", fx(v.p[0]), fx(v.p[1]), fx(v.p[2])));
            ol.push(format!("vt {} {}", fx(v.uv[0]), fx(1.0 - v.uv[1])));
            ol.push(format!("vn {} {} {}", fx(v.n[0]), fx(v.n[1]), fx(v.n[2])));
        }
        for t in m.tris.chunks(3) {
            let (a, b, c) = (t[0] + off, t[1] + off, t[2] + off);
            ol.push(format!("f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}"));
        }
        off += m.verts.len();
    }
    write_text(&obj, &ol.join("\n"))?;
    Ok(obj)
}

fn samples(frames: i64) -> Vec<i64> {
    let step = if frames > 2 { 2 } else { 1 };
    let mut s: Vec<i64> = (0..frames.max(0)).step_by(step).collect();
    s.push(frames);
    s.sort();
    s.dedup();
    s
}

/// insertion-ordered curves: bone -> channel -> [[frame, value]]
#[derive(Default)]
struct Curves(Vec<(String, Vec<(String, Vec<Py>)>)>);

impl Curves {
    fn push(&mut self, bone: &str, ch: &str, f: i64, v: f64) {
        let bi = match self.0.iter().position(|(b, _)| b == bone) {
            Some(i) => i,
            None => {
                self.0.push((bone.to_string(), vec![]));
                self.0.len() - 1
            }
        };
        let chans = &mut self.0[bi].1;
        let ci = match chans.iter().position(|(c, _)| c == ch) {
            Some(i) => i,
            None => {
                chans.push((ch.to_string(), vec![]));
                chans.len() - 1
            }
        };
        chans[ci].1.push(Py::List(vec![Py::Int(f), Py::Float(py_round(v, 5))]));
    }
    fn py(self) -> Py {
        Py::Dict(self.0.into_iter().map(|(b, ch)| (b, Py::Dict(ch.into_iter().map(|(c, v)| (c, Py::List(v))).collect()))).collect())
    }
}

fn unwrap3(prev: Option<&[f64; 3]>, r: [f64; 3]) -> [f64; 3] {
    match prev {
        Some(p) => [unwrap_angle(p[0], r[0]), unwrap_angle(p[1], r[1]), unwrap_angle(p[2], r[2])],
        None => r,
    }
}

fn sample_battle(src: &Source, clip: &Clip, frames: i64, scale: f64) -> R<Py> {
    let mut curves = Curves::default();
    let mut prev: HashMap<usize, [f64; 3]> = HashMap::new();
    for fr in samples(frames) {
        let u = if frames > 0 { fr as f64 / frames as f64 } else { 0.0 };
        let worlds = src.sample_world(clip, u, scale)?;
        for (ji, j) in src.joints.iter().enumerate() {
            let local = if j.parent >= 0 { mm(&inv(&worlds[jidx(worlds.len(), j.parent)?])?, &worlds[ji]) } else { worlds[ji] };
            let (t, r, s) = mat4_to_trs(&local);
            let r = unwrap3(prev.get(&ji), r);
            prev.insert(ji, r);
            for (ch, v) in ["tx", "ty", "tz"].iter().zip(t) {
                curves.push(&j.dq_name, ch, fr, v);
            }
            for (ch, v) in ["rx", "ry", "rz"].iter().zip(r) {
                curves.push(&j.dq_name, ch, fr, v);
            }
            for (ch, v) in ["sx", "sy", "sz"].iter().zip(s) {
                curves.push(&j.dq_name, ch, fr, v);
            }
        }
    }
    Ok(curves.py())
}

struct FieldMap<'a> {
    bones: &'a [DonorBone],
    first_mesh: usize,
    c2s: &'a BTreeMap<usize, usize>,
    cps: &'a HashMap<usize, Option<usize>>,
}

fn sample_field(src: &Source, clip: Option<&Clip>, frames: i64, scale: f64, fm: &FieldMap) -> R<Py> {
    let mut curves = Curves::default();
    let mut prev: HashMap<usize, [f64; 3]> = HashMap::new();
    for fr in samples(frames) {
        let u = if frames > 0 { fr as f64 / frames as f64 } else { 0.0 };
        let worlds = match clip {
            Some(c) => src.sample_world(c, u, scale)?,
            None => src.rest_worlds(scale)?,
        };
        for ci in 2..fm.first_mesh {
            let bname = &fm.bones[ci].name;
            let (t, r) = if let Some(&sji) = fm.c2s.get(&ci) {
                let local = match fm.cps.get(&ci).copied().flatten() {
                    Some(p) => mm(&inv(&worlds[p])?, &worlds[sji]),
                    None => worlds[sji],
                };
                let (t, r, _) = mat4_to_trs(&local);
                let r = unwrap3(prev.get(&ci), r);
                prev.insert(ci, r);
                (t, r)
            } else {
                ([0.0; 3], [0.0; 3])
            };
            for (ch, v) in ["tx", "ty", "tz"].iter().zip(t) {
                curves.push(bname, ch, fr, v);
            }
            for (ch, v) in ["rx", "ry", "rz"].iter().zip(r) {
                curves.push(bname, ch, fr, v);
            }
        }
    }
    Ok(curves.py())
}

/// writes the spec, builds it in-process (paths made absolute as BchBuild, run from the project root, saw them)
fn build_spec(root: &Path, spec: &Py, spec_path: &Path, out: &Path, what: &str) -> R<()> {
    let text = json::dumps_compact(spec, true);
    write_text(spec_path, &text)?;
    let fixed = crate::model_tools::abs_spec(root, &text);
    let (bytes, _) = crate::spica::build::build(&fixed).map_err(|e| Exit::Err(format!("BchBuild build {what} failed:\n{e}\n")))?;
    write(out, &bytes)
}

fn stage_pack(retail_pack: &Path, member: &str, replacement: &Path, out_pack: &Path) -> R<()> {
    let built = crate::pack::rebuild(&read(retail_pack)?, member, &read(replacement)?).map_err(Exit::Err)?;
    mkdirs(out_pack.parent().unwrap())?;
    write(out_pack, &built)
}

/// `spec.get(k)` when truthy
fn sget<'a>(spec: &'a Py, k: &str) -> Option<&'a Py> {
    spec.get(k).filter(|v| crate::level_tools::truthy(v))
}
/// `{str(k): str(v) for k, v in (spec.get(k) or {}).items() if v}`
fn str_map(spec: &Py, k: &str) -> Vec<(String, String)> {
    sget(spec, k).map(|d| d.items().iter().filter(|(_, v)| crate::level_tools::truthy(v)).map(|(a, v)| (a.clone(), py_str(v))).collect()).unwrap_or_default()
}
fn spec_path(root: &Path, spec: &Py, k: &str, default: PathBuf) -> PathBuf {
    match sget(spec, k) {
        Some(v) => {
            let p = PathBuf::from(py_str(v));
            if p.is_absolute() { p } else { root.join(p) }
        }
        None => default,
    }
}
fn spec_float(spec: &Py, k: &str, default: f64) -> R<f64> {
    match spec.get(k) {
        None => Ok(default),
        Some(v) => v.as_float().ok_or_else(|| Exit::Err(format!("float() argument must be a string or a real number, not '{}'", py_type(v)))),
    }
}

struct Prepared {
    src: Source,
    meshes: Vec<SrcMesh>,
    tex_paths: Vec<PathBuf>,
    preview: PathBuf,
}

fn prepare(root: &Path, spec: &Py, work: &Path, scale: f64) -> R<Prepared> {
    let source = PathBuf::from(py_str(key(spec, "source")?));
    let source = if source.is_absolute() { source } else { root.join(source) };
    mkdirs(work)?;
    let src = Source::load(&source)?;
    if src.meshes.is_empty() {
        return err("source glTF/GLB contains no triangle meshes");
    }
    if src.joints.is_empty() {
        return err("source glTF/GLB contains no skeleton/nodes");
    }
    let meshes: Vec<SrcMesh> = src.meshes.iter().map(|m| SrcMesh { verts: scale_verts(&m.verts, scale), ..m.clone() }).collect();
    let mut tex_paths = vec![];
    for (mi, m) in src.materials.iter().enumerate() {
        let tp = work.join(format!("tex_{mi}.png"));
        crate::png_out::write_rgba(&tp, m.image.w as u32, m.image.h as u32, &m.image.px, &[]).map_err(Exit::Err)?;
        tex_paths.push(tp);
    }
    let preview = write_preview_obj(&src, &meshes, &tex_paths, work)?;
    Ok(Prepared { src, meshes, tex_paths, preview })
}

/// textures, materials and meshes of a build spec
fn model_parts(p: &Prepared, prefix: &str, donor: &Donor, resolve: &dyn Fn(&Vert) -> Resolved) -> (Py, Py, Py) {
    let textures: Vec<Py> = p
        .tex_paths
        .iter()
        .enumerate()
        .map(|(mi, tp)| {
            let mut d = Py::dict();
            d.set("name", format!("imp_{prefix}_{mi}")).set("png", pstr(tp)).set("format", "RGBA8");
            d
        })
        .collect();
    let materials: Vec<Py> = p
        .src
        .materials
        .iter()
        .enumerate()
        .map(|(mi, m)| {
            let mut d = Py::dict();
            d.set("name", format!("imp_{prefix}_MT_{mi}")).set("template", donor.template_mat.as_str()).set("tex0", format!("imp_{prefix}_{mi}")).set("cull", m.cull);
            if let Some(a) = m.alpha_test {
                d.set("alpha_test", a);
            }
            d
        })
        .collect();
    let mut meshes = vec![];
    for sm in &p.meshes {
        for (bv, bt) in split_for_palette(&sm.verts, &sm.tris, resolve) {
            let mut d = Py::dict();
            d.set("material", format!("imp_{prefix}_MT_{}", sm.material)).set("template_mesh", donor.template_mesh).set("skin", "smooth").set("verts", Py::List(bv)).set("tris", bt);
            meshes.push(d);
        }
    }
    (Py::List(textures), Py::List(materials), Py::List(meshes))
}

fn set_clip(clips: &mut Vec<(String, Py)>, name: &str, v: Py) {
    match clips.iter_mut().find(|(k, _)| k == name) {
        Some(e) => e.1 = v,
        None => clips.push((name.to_string(), v)),
    }
}

fn build_anims(donor: &[u8], body: Py, path: &Path, out: &Path, what: &str) -> R<()> {
    let text = json::dumps_compact(&body, true);
    write_text(path, &text)?;
    let (bytes, _) = crate::spica::build::anims(donor, &text).map_err(|e| Exit::Err(format!("BchBuild anims ({what}) failed:\n{e}\n")))?;
    write(out, &bytes)
}

// ---------------------------------------------------------------------------------------------- monster import

fn monster_import(root: &Path, spec: &Py) -> R<Py> {
    let family = py_str(key(spec, "family")?);
    let variant = sget(spec, "variant").map(py_str).unwrap_or("a".into());
    let btl_fam = sget(spec, "btl_from").map(py_str).unwrap_or(family.clone());
    let scale = spec_float(spec, "scale", 1.0)?;
    let bone_map = str_map(spec, "bone_map");
    let attach_req = str_map(spec, "attach_bones");
    let battle_clip_map = str_map(spec, "battle_clip_map");
    let field_clip_map = str_map(spec, "field_clip_map");
    let add_field_bxon = spec.get("add_field_bxon").map(crate::level_tools::truthy).unwrap_or(true);
    let mod_dir = spec_path(root, spec, "mod_dir", root.join("mod"));
    let work = spec_path(root, spec, "work_dir", root.join("build").join("monster_import").join(format!("{family}{variant}")));
    let p = prepare(root, spec, &work, scale)?;
    let src = &p.src;
    let mut src_by_name: HashMap<&str, usize> = HashMap::new();
    for j in &src.joints {
        src_by_name.insert(&j.name, j.index);
    }
    let mut clip_by_name: HashMap<&str, &Clip> = HashMap::new();
    for c in &src.clips {
        clip_by_name.insert(&c.name, c);
    }
    let mut warnings: Vec<Py> = vec![];
    let mut staged: Vec<Py> = vec![];
    let fv = format!("{family}{variant}");
    let [h, l, btl, fld] = fam_members(root, &family, &variant, &btl_fam)?;
    let (Some(h), Some(l)) = (h, l) else { return err(format!("missing retail model BCH for {fv}")) };
    let dh = parse_donor(&h)?;
    let dl = parse_donor(&l)?;
    let dh_bch = work.join(format!("donor_{fv}_h.bch"));
    let dl_bch = work.join(format!("donor_{fv}_l.bch"));
    write(&dh_bch, &h)?;
    write(&dl_bch, &l)?;
    let models = romfs3d(root).join("model");
    let motions = romfs3d(root).join("motion");
    let mod3d = mod_dir.join("romfs").join("3d");

    // 1. battle model: source bones appended after the donor skeleton
    let first_appended = dh.bones.len();
    let mut append_bones: Vec<Py> = vec![];
    for j in &src.joints {
        let parent = if j.parent >= 0 { src.joints[jidx(src.joints.len(), j.parent)?].dq_name.clone() } else { "N_ALL".into() };
        let mut d = Py::dict();
        d.set("name", j.dq_name.as_str())
            .set("parent", parent)
            .set("t", j.t.iter().map(|c| py_round(c * scale, 5)).collect::<Vec<f64>>())
            .set("r", j.r.iter().map(|c| py_round(*c, 5)).collect::<Vec<f64>>())
            .set("s", j.s.iter().map(|c| py_round(*c, 5)).collect::<Vec<f64>>());
        append_bones.push(d);
    }
    let pick = |k: &str| -> usize { attach_req.iter().find(|(a, _)| a == k).and_then(|(_, n)| src_by_name.get(n.as_str()).copied()).unwrap_or(0) };
    let focus_ji = if attach_req.iter().any(|(a, _)| a == "focus") { pick("focus") } else { pick("head") };
    if dh.has_focus_point {
        let mut d = Py::dict();
        d.set("name", "FocusPoint").set("parent", src.joints[focus_ji].dq_name.as_str()).set("t", vec![0.0, 0.0, 0.0]);
        append_bones.push(d);
    }
    // Optional extra script-referenced attachment bones (e.g. n_buki_r for weapon swing, j_bero_a for dragon breath).
    if let Some(extras) = sget(spec, "extra_bones").and_then(Py::as_list) {
        let mut existing: HashSet<String> = dh.bones.iter().map(|b| b.name.clone()).collect();
        for b in &append_bones {
            if let Some(n) = b.get("name").and_then(Py::as_str) {
                existing.insert(n.to_string());
            }
        }
        for eb in extras {
            let Some(raw_name) = eb.get("name").and_then(Py::as_str) else { continue };
            let name = raw_name.trim();
            if name.is_empty() || existing.contains(name) {
                continue;
            }
            let raw_parent = eb.get("parent").and_then(Py::as_str).unwrap_or("").trim();
            let parent = if raw_parent.is_empty() {
                "N_ALL".to_string()
            } else if let Some(&sji) = src_by_name.get(raw_parent) {
                src.joints[sji].dq_name.clone()
            } else {
                raw_parent.to_string()
            };
            let t = eb
                .get("t")
                .and_then(Py::as_list)
                .filter(|v| v.len() >= 3)
                .map(|v| {
                    vec![
                        py_round(v[0].as_float().unwrap_or(0.0), 5),
                        py_round(v[1].as_float().unwrap_or(0.0), 5),
                        py_round(v[2].as_float().unwrap_or(0.0), 5),
                    ]
                })
                .unwrap_or_else(|| vec![0.0, 0.0, 0.0]);
            let mut d = Py::dict();
            d.set("name", name).set("parent", parent).set("t", t);
            append_bones.push(d);
            existing.insert(name.to_string());
        }
    }
    let (tx, mt, me) = model_parts(&p, &family, &dh, &|v: &Vert| (first_appended + v.b0, v.w0, first_appended + v.b1, v.w1));
    let mut sp = Py::dict();
    sp.set("donor", pstr(&dh_bch)).set("keep_textures", true).set("textures", tx).set("materials", mt).set("meshes", me).set("append_bones", Py::List(append_bones));
    let h_out = work.join(format!("{fv}_h.bch"));
    build_spec(root, &sp, &work.join(format!("{fv}_h_spec.json")), &h_out, &format!("{fv}_h"))?;
    stage_pack(&models.join(format!("{fv}_h.pack")), &format!("{fv}_h.bch"), &h_out, &mod3d.join("model").join(format!("{fv}_h.pack")))?;
    staged.push(format!("3d/model/{fv}_h.pack").into());

    // 2. field model: donor skeleton kept, carriers bones[2..first_mesh] posed from the mapped source joints
    let mut l_bones = dl.bones.clone();
    let first_mesh = first_mesh_index(&l_bones);
    let mut carrier_idx: HashMap<&str, usize> = HashMap::new();
    for i in 2..first_mesh {
        carrier_idx.insert(&dl.bones[i].name, i);
    }
    let mut s2c: HashMap<usize, usize> = HashMap::new();
    let mut c2s: BTreeMap<usize, usize> = BTreeMap::new();
    for (s, c) in &bone_map {
        if let (Some(&sji), Some(&ci)) = (src_by_name.get(s.as_str()), carrier_idx.get(c.as_str()))
            && let std::collections::btree_map::Entry::Vacant(e) = c2s.entry(ci) {
                s2c.insert(sji, ci);
                e.insert(sji);
            }
    }
    if s2c.is_empty() && first_mesh > 2 {
        s2c.insert(0, 2);
        c2s.insert(2, 0);
        warnings.push("no bones were mapped to field carriers; bound whole field model to first donor joint".into());
    }
    let rest = src.rest_worlds(scale)?;
    let mut cps: HashMap<usize, Option<usize>> = HashMap::new();
    for ci in 2..first_mesh {
        if let Some(&sji) = c2s.get(&ci) {
            let mut cur = src.joints[sji].parent;
            let (mut p_ci, mut p_sji) = (1usize, None);
            while cur >= 0 {
                let cu = jidx(src.joints.len(), cur)?;
                if let Some(&c) = s2c.get(&cu) {
                    p_ci = c;
                    p_sji = Some(cu);
                    break;
                }
                cur = src.joints[cu].parent;
            }
            cps.insert(ci, p_sji);
            let local = match p_sji { Some(p) => mm(&inv(&rest[p])?, &rest[sji]), None => rest[sji] };
            let (t, r, s) = mat4_to_trs(&local);
            let b = &mut l_bones[ci];
            b.parent = Py::Int(p_ci as i64);
            b.t = t.iter().map(|x| py_round(*x, 5)).collect();
            b.r = r.iter().map(|x| py_round(*x, 5)).collect();
            b.s = s.iter().map(|x| py_round(*x, 5)).collect();
        } else {
            let b = &mut l_bones[ci];
            b.parent = Py::Int(1);
            b.t = vec![0.0; 3];
            b.r = vec![0.0; 3];
            b.s = vec![1.0; 3];
        }
    }
    let fallback = c2s.keys().next().copied().unwrap_or(if first_mesh > 2 { 2 } else { 1 });
    let carrier_of = |ji: usize| -> usize {
        let mut cur = ji as i64;
        while cur >= 0 {
            if let Some(&c) = s2c.get(&(cur as usize)) {
                return c;
            }
            cur = src.joints[cur as usize].parent;
        }
        fallback
    };
    let field_resolve = |v: &Vert| -> Resolved {
        let (c0, c1) = (carrier_of(v.b0), carrier_of(v.b1));
        if c0 == c1 { (c0, 1.0, c0, 0.0) } else { (c0, v.w0, c1, v.w1) }
    };
    let (tx, mt, me) = model_parts(&p, &family, &dl, &field_resolve);
    let mut sp = Py::dict();
    sp.set("donor", pstr(&dl_bch))
        .set("keep_textures", true)
        .set("textures", tx)
        .set("materials", mt)
        .set("meshes", me)
        .set("skeleton", Py::List(l_bones.iter().map(DonorBone::py).collect()));
    let l_out = work.join(format!("{fv}_l.bch"));
    build_spec(root, &sp, &work.join(format!("{fv}_l_spec.json")), &l_out, &format!("{fv}_l"))?;
    stage_pack(&models.join(format!("{fv}_l.pack")), &format!("{fv}_l.bch"), &l_out, &mod3d.join("model").join(format!("{fv}_l.pack")))?;
    staged.push(format!("3d/model/{fv}_l.pack").into());

    // 3. battle motion
    if let Some(btl) = btl {
        let donor = work.join("donor_motion_btl.bch");
        write(&donor, &btl)?;
        let meta = clips_of_bch(&btl)?;
        let mut clips: Vec<(String, Py)> = vec![];
        for (dq, sc) in &battle_clip_map {
            let (Some(m), Some(c)) = (meta.iter().rev().find(|m| m.name == *dq), clip_by_name.get(sc.as_str())) else { continue };
            set_clip(&mut clips, dq, sample_battle(src, c, m.frames, scale)?);
        }
        let out = if !clips.is_empty() {
            let mut d = Py::dict();
            d.set("clips", Py::Dict(clips));
            let o = work.join("motion_btl.bch");
            build_anims(&btl, d, &work.join(format!("{family}_btl_anims.json")), &o, "battle")?;
            o
        } else {
            donor
        };
        stage_pack(&motions.join(format!("{btl_fam}_btl.pack")), "motion_btl.bch", &out, &mod3d.join("motion").join(format!("{family}_btl.pack")))?;
        staged.push(format!("3d/motion/{family}_btl.pack").into());
    }

    // 4. field motion (in place, rotation + translation)
    if let Some(fld) = fld {
        let donor = work.join("donor_motion_fld.bch");
        write(&donor, &fld)?;
        let fm = FieldMap { bones: &l_bones, first_mesh, c2s: &c2s, cps: &cps };
        let mut clips: Vec<(String, Py)> = vec![];
        for m in clips_of_bch(&fld)? {
            let mapped = field_clip_map.iter().find(|(k, _)| *k == m.name).map(|(_, v)| v.clone());
            let v = match mapped.as_deref().and_then(|s| clip_by_name.get(s)) {
                Some(c) => Some(sample_field(src, Some(c), m.frames, scale, &fm)?),
                None if !field_clip_map.is_empty() => Some(sample_field(src, None, m.frames, scale, &fm)?),
                None => None,
            };
            if let Some(v) = v {
                set_clip(&mut clips, &m.name, v);
            }
        }
        let out = if !clips.is_empty() {
            let mut d = Py::dict();
            d.set("clips", Py::Dict(clips)).set("inplace", true);
            let o = work.join("motion_fld.bch");
            build_anims(&fld, d, &work.join(format!("{family}_fld_anims.json")), &o, "field")?;
            o
        } else {
            donor
        };
        let retail = motions.join(format!("{family}_fld.pack"));
        let pk = crate::pack::Pack::parse(&read(&retail)?).map_err(Exit::Err)?;
        let has_bxon = pk.entries.iter().any(|e| e.name == "field.bxon");
        let base = if has_bxon || !add_field_bxon { retail } else { motions.join("m161_fld.pack") };
        stage_pack(&base, "motion_fld.bch", &out, &mod3d.join("motion").join(format!("{family}_fld.pack")))?;
        staged.push(format!("3d/motion/{family}_fld.pack").into());
    }
    let mut attach = Py::dict();
    attach
        .set("head_bone", src.joints[pick("head")].dq_name.as_str())
        .set("root_bone", src.joints[pick("root")].dq_name.as_str())
        .set("body_bone", src.joints[pick("body")].dq_name.as_str())
        .set("focus_bone", if dh.has_focus_point { "FocusPoint".to_string() } else { src.joints[focus_ji].dq_name.clone() })
        .set("hit_bone", src.joints[pick("hit")].dq_name.as_str());
    let mut out = Py::dict();
    out.set("family", family.as_str())
        .set("variant", variant.as_str())
        .set("staged", Py::List(staged))
        .set("preview_obj", pstr(&p.preview))
        .set("attach_bones", attach)
        .set("warnings", Py::List(warnings));
    Ok(out)
}

// ---------------------------------------------------------------------------------------------- character import

fn res_model3d(root: &Path) -> R<(Vec<String>, HashMap<String, usize>)> {
    let raw = read(&root.join("game_data").join("packs").join("gamecmn").join("res_model3d.bxon"))?;
    let u = |o: usize| crate::level_tools::u32at(&raw, o);
    let (cnt, rel) = (u(0x20)? as usize, u(0x24)? as usize);
    let start = 0x24 + rel;
    let mut names = vec![];
    let mut by = HashMap::new();
    for i in 0..cnt {
        let off = start + i * 12;
        let so = crate::level_tools::wrap(off, u(off)?);
        let end = raw.get(so..).and_then(|r| r.iter().position(|&b| b == 0)).map(|e| so + e).unwrap_or(raw.len());
        let name = crate::pack::ascii_replace(raw.get(so..end).unwrap_or(&[]));
        if !name.is_empty() && !by.contains_key(&name) {
            by.insert(name.clone(), i);
        }
        names.push(name);
    }
    Ok((names, by))
}

fn list_free(root: &Path) -> R<Py> {
    let (names, by) = res_model3d(root)?;
    let mut used = HashSet::new();
    let region = root.join("game_data").join("packs").join("param").join("region");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&region)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with('r')))
                .map(|p| p.join("npc_list.bxon"))
                .filter(|p| p.is_file())
                .collect()
        })
        .unwrap_or_default();
    files.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    for p in files {
        let raw = read(&p)?;
        if raw.len() < 0x2C {
            continue;
        }
        let (cnt, rel) = (crate::level_tools::u32at(&raw, 0x20)? as usize, crate::level_tools::u32at(&raw, 0x24)? as usize);
        let st = 0x24 + rel;
        for i in 0..cnt {
            let row = st + i * 26;
            if row + 26 > raw.len() {
                break;
            }
            let w7 = crate::level_tools::u16at(&raw, row + 14)? as usize;
            let var = (crate::level_tools::u16at(&raw, row + 18)? & 0xFF) as u8;
            if w7 < names.len() && !names[w7].is_empty() && var < 26 {
                used.insert(format!("{}{}", names[w7], (b'a' + var) as char));
            }
        }
    }
    let model_dir = romfs3d(root).join("model");
    let mut packs: Vec<String> = std::fs::read_dir(&model_dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| {
                    let l = n.to_lowercase();
                    l.starts_with("cha") && l.ends_with("_h.pack")
                })
                .collect()
        })
        .unwrap_or_default();
    packs.sort_by_key(|n| n.to_lowercase());
    let mut free: Vec<(String, Py)> = vec![];
    for n in packs {
        let stem = &n[..n.len() - 5];
        let code = &stem[..stem.len() - 2];
        if code.chars().count() < 2 || !model_dir.join(format!("{code}_l.pack")).is_file() || used.contains(code) {
            continue;
        }
        let (base, var) = (&code[..code.len() - 1], &code[code.len() - 1..]);
        let Some(&idx) = by.get(base) else { continue };
        if !("a"..="z").contains(&var) {
            continue;
        }
        let mut d = Py::dict();
        d.set("code", code).set("base", base).set("variant", var).set("res_model3d", idx);
        free.push((code.to_string(), d));
    }
    free.sort_by_key(|(c, _)| (if c == "cha04401c" { 0 } else { 1 }, c.clone()));
    let mut out = Py::dict();
    out.set("free_models", Py::List(free.into_iter().map(|(_, d)| d).collect()));
    Ok(out)
}

fn char_member(root: &Path, code: &str, lod: &str) -> R<Option<Vec<u8>>> {
    let c = format!("{code}_{lod}");
    extract_member(root, &format!("model/{c}.pack"), &format!("model/{c}/{c}.bch"), &format!("{c}.bch"))
}

fn inspect_donor(root: &Path, code: &str) -> R<Py> {
    let h = char_member(root, code, "h")?;
    let l = char_member(root, code, "l")?;
    let dh = h.as_deref().map(parse_donor).transpose()?;
    let dl = l.as_deref().map(parse_donor).transpose()?;
    let Some(r) = dh.as_ref().or(dl.as_ref()) else { return err(format!("character model {code} not found")) };
    let fm = first_mesh_index(&r.bones);
    // Include root bones (Top = 0, N_ALL = 1) so static/rigid props (portals, statues, eggs)
    // can bind directly to Top without inheriting NPC idle breathing sway.
    let names: Vec<Py> = r.bones.get(0..fm.max(1)).unwrap_or(&[]).iter().map(|b| Py::from(b.name.as_str())).collect();
    let top = r.bones.first().filter(|b| !b.s.is_empty()).map(|b| b.s[0]).unwrap_or(1.0);
    let n = code.chars().count();
    let mut out = Py::dict();
    out.set("code", code)
        .set("base", if n > 1 { &code[..code.len() - 1] } else { code })
        .set("variant", if n > 1 { &code[code.len() - 1..] } else { "a" })
        .set("has_h", h.is_some())
        .set("has_l", l.is_some())
        .set("top_scale", py_round(top, 4))
        .set("bones", Py::List(names));
    Ok(out)
}

fn patch_npc_list(root: &Path, region: i64, row: i64, donor: &str, mod_dir: &Path, work: &Path) -> R<()> {
    let (_, by) = res_model3d(root)?;
    let var = donor.chars().last().unwrap_or(' ');
    let base = &donor[..donor.len() - var.len_utf8().min(donor.len())];
    let Some(&m3d) = by.get(base).filter(|_| var.is_ascii_lowercase()) else { return err(format!("donor {} has no res_model3d entry", pyrepr::str_repr(donor))) };
    let rname = format!("r{region:03}");
    let retail = root.join("game_data").join("packs").join("param").join("region").join(&rname).join("npc_list.bxon");
    let mod_pack = mod_dir.join("romfs").join("param").join("region").join(format!("{rname}.pack"));
    let mut raw = if mod_pack.is_file() {
        let pk = crate::pack::Pack::parse(&read(&mod_pack)?).map_err(Exit::Err)?;
        match pk.entries.iter().find(|e| e.name == "npc_list.bxon") {
            Some(e) => pk.data(e).to_vec(),
            None => read(&retail)?,
        }
    } else {
        if !retail.is_file() {
            return err(format!("missing {}", pstr(&retail)));
        }
        read(&retail)?
    };
    let (cnt, rel) = (crate::level_tools::u32at(&raw, 0x20)? as i64, crate::level_tools::u32at(&raw, 0x24)? as usize);
    if !(0..cnt).contains(&row) {
        return err(format!("npc_row {row} out of range for {rname} (count {cnt})"));
    }
    let off = 0x24 + rel + row as usize * 26;
    raw[off + 14..off + 16].copy_from_slice(&(m3d as u16).to_le_bytes());
    let w9 = crate::level_tools::u16at(&raw, off + 18)?;
    raw[off + 18..off + 20].copy_from_slice(&((w9 & 0xFF00) | (var as u16 - b'a' as u16)).to_le_bytes());
    write(&work.join(format!("{rname}_npc_list.bxon")), &raw)?;
    crate::modfs::stage_member(root, &format!("param/region/{rname}.pack"), "npc_list.bxon", &raw, mod_dir, Some(&work.join("staged"))).map_err(Exit::Err)?;
    Ok(())
}

fn character_import(root: &Path, spec: &Py) -> R<Py> {
    let donor = py_str(key(spec, "donor")?);
    let scale = spec_float(spec, "scale", 1.0)?;
    let static_prop = spec.get("static_prop").map(crate::level_tools::truthy).unwrap_or(false);
    let top_scale = spec_float(spec, "top_scale", if static_prop { 1.0 } else { 0.96 })?;
    let bone_map = str_map(spec, "bone_map");
    let region = spec.get("region").map(|v| int(Some(v))).transpose()?.unwrap_or(0);
    let npc_row = spec.get("npc_row").map(|v| int(Some(v))).transpose()?.unwrap_or(-1);
    let update = spec.get("update_npc_list").map(crate::level_tools::truthy).unwrap_or(true);
    let mod_dir = spec_path(root, spec, "mod_dir", root.join("mod"));
    let work = spec_path(root, spec, "work_dir", root.join("build").join("character_import").join(&donor));
    let p = prepare(root, spec, &work, scale)?;
    let src = &p.src;
    let mut staged: Vec<Py> = vec![];
    let mut warnings: Vec<Py> = vec![];
    for lod in ["h", "l"] {
        let code = format!("{donor}_{lod}");
        let Some(bytes) = char_member(root, &donor, lod)? else { return err(format!("missing donor BCH for {code}")) };
        let donor_bch = work.join(format!("donor_{code}.bch"));
        write(&donor_bch, &bytes)?;
        let meta = parse_donor(&bytes)?;
        let mut by: HashMap<&str, usize> = HashMap::new();
        for (i, b) in meta.bones.iter().enumerate() {
            by.insert(&b.name, i);
        }
        let n = meta.bones.len() as i64;
        let last = if 2.min(n - 1) < 0 { (2.min(n - 1) + n).max(0) as usize } else { 2.min(n - 1) as usize };
        let top_idx = by.get("Top").copied().unwrap_or(0);
        let fallback = if static_prop {
            top_idx
        } else {
            by.get("Spine02").or(by.get("Hips")).copied().unwrap_or(last)
        };
        let mut s2d: HashMap<usize, usize> = HashMap::new();
        if !static_prop {
            for (ji, j) in src.joints.iter().enumerate() {
                let mapped = bone_map.iter().find(|(k, _)| *k == j.name).map(|(_, v)| v.as_str()).unwrap_or("");
                if let Some(&d) = by.get(mapped) {
                    s2d.insert(ji, d);
                }
            }
            if s2d.is_empty() && lod == "h" {
                let name = meta.bones.get(fallback).map(|b| b.name.clone()).ok_or_else(|| Exit::Err("list index out of range".into()))?;
                warnings.push(format!("no source bones matched donor skeleton; skinned to {name}").into());
            }
        }
        let donor_of = |ji: usize| -> usize {
            if static_prop {
                return top_idx;
            }
            let mut cur = ji as i64;
            while cur >= 0 {
                if let Some(&d) = s2d.get(&(cur as usize)) {
                    return d;
                }
                cur = src.joints[cur as usize].parent;
            }
            fallback
        };
        let resolve = |v: &Vert| -> Resolved {
            let (d0, d1) = (donor_of(v.b0), donor_of(v.b1));
            if d0 == d1 { (d0, 1.0, d0, 0.0) } else { (d0, v.w0, d1, v.w1) }
        };
        let (tx, mt, me) = model_parts(&p, &donor, &meta, &resolve);
        let mut bs = Py::dict();
        bs.set("Top", top_scale);
        let mut sp = Py::dict();
        sp.set("donor", pstr(&donor_bch)).set("keep_textures", true).set("bone_scale", bs).set("textures", tx).set("materials", mt).set("meshes", me);
        let out = work.join(format!("{code}.bch"));
        build_spec(root, &sp, &work.join(format!("{code}_spec.json")), &out, &code)?;
        stage_pack(&romfs3d(root).join("model").join(format!("{code}.pack")), &format!("{code}.bch"), &out, &mod_dir.join("romfs").join("3d").join("model").join(format!("{code}.pack")))?;
        staged.push(format!("3d/model/{code}.pack").into());
    }
    let mut npc_updated = false;
    if update && region >= 1 && npc_row >= 0 {
        patch_npc_list(root, region, npc_row, &donor, &mod_dir, &work)?;
        staged.push(format!("param/region/r{region:03}.pack").into());
        npc_updated = true;
    }
    let mut out = Py::dict();
    out.set("donor", donor.as_str())
        .set("staged", Py::List(staged))
        .set("preview_obj", pstr(&p.preview))
        .set("npc_list_updated", npc_updated)
        .set("region", region)
        .set("npc_row", npc_row)
        .set("warnings", Py::List(warnings));
    Ok(out)
}

// ---------------------------------------------------------------------------------------------- commands

fn spec_arg(root: &Path, a: &crate::level_tools::Args, stdin: Option<&str>) -> R<Py> {
    let Some(s) = a.opt("--spec") else { return Err(Exit::Usage("the following arguments are required: --spec".into())) };
    let text = if s == "-" {
        stdin.unwrap_or("").to_string()
    } else {
        let p = crate::level_tools::abs(root, s);
        String::from_utf8(read(&p)?).map_err(|e| Exit::Err(e.to_string()))?
    };
    json::loads(&text).map_err(Exit::Err)
}

/// `main`: `except Exception as exc: print(f"error: {exc}", file=sys.stderr); return 1`, else `print(json.dumps(res))`
fn finish(r: R<Py>) -> R<String> {
    match r {
        Ok(v) => Ok(json::dumps_compact(&v, true) + "\n"),
        Err(Exit::Err(m)) | Err(Exit::Sys(m)) => Err(Exit::Sys(format!("error: {m}"))),
        Err(e) => Err(e),
    }
}

/// `python -m tools.monster_import inspect-source SRC | inspect-family FAM [--variant V] [--btl-from F] | import --spec S`
pub fn cmd_monster_import(root: &Path, args: &[String], stdin: Option<&str>) -> R<String> {
    let a = crate::level_tools::Args::parse(args, &[("--variant", 1), ("--btl-from", 1), ("--spec", 1)], &[])?;
    let cmd = a.choice(0, "cmd", &["inspect-source", "inspect-family", "import"])?;
    let need = |name: &str| a.pos.get(1).cloned().ok_or_else(|| Exit::Usage(format!("the following arguments are required: {name}")));
    match cmd.as_str() {
        "inspect-source" => {
            let s = need("source")?;
            finish(inspect_source(root, &s))
        }
        "inspect-family" => {
            let fam = need("family")?;
            finish(inspect_family(root, &fam, a.opt("--variant").unwrap_or("a"), a.opt("--btl-from")))
        }
        _ => {
            let spec = spec_arg(root, &a, stdin)?;
            finish(monster_import(root, &spec))
        }
    }
}

/// `python -m tools.character_import list-free | inspect-donor CODE | import --spec S`
pub fn cmd_character_import(root: &Path, args: &[String], stdin: Option<&str>) -> R<String> {
    let a = crate::level_tools::Args::parse(args, &[("--spec", 1)], &[])?;
    let cmd = a.choice(0, "cmd", &["list-free", "inspect-donor", "import"])?;
    match cmd.as_str() {
        "list-free" => finish(list_free(root)),
        "inspect-donor" => {
            let code = a.pos.get(1).cloned().ok_or_else(|| Exit::Usage("the following arguments are required: code".into()))?;
            finish(inspect_donor(root, &code))
        }
        _ => {
            let spec = spec_arg(root, &a, stdin)?;
            finish(character_import(root, &spec))
        }
    }
}

#[path = "outfit_model.rs"]
pub mod outfit_model;

#[cfg(test)]
mod numpy_tests {
    use super::*;

    fn hx(s: &str) -> Vec<f64> {
        s.split(',').map(|h| f64::from_le_bytes(u64::from_str_radix(h, 16).unwrap().swap_bytes().to_le_bytes())).collect()
    }
    fn m4(v: &[f64]) -> M4 { m4_of(v) }
    fn m3(v: &[f64]) -> M3 { [[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]]] }
    fn flat4(m: &M4) -> Vec<f64> { m.iter().flatten().copied().collect() }
    fn flat3(m: &M3) -> Vec<f64> { m.iter().flatten().copied().collect() }
    fn same(a: &[f64], b: &[f64]) -> bool { a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits()) }

    /// numpy 2.1 / OpenBLAS 0.3.27 results recorded in build/rp/gltf/numpy_cases.txt (skipped when missing)
    #[test]
    fn matches_numpy() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../build/rp/gltf/numpy_cases.txt");
        let Ok(text) = std::fs::read_to_string(&p) else { return };
        let mut bad: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for line in text.lines() {
            let (op, rest) = line.split_once(' ').unwrap();
            let f: Vec<&str> = rest.split(';').collect();
            let ok = match op {
                "mm" => same(&flat4(&mm(&m4(&hx(f[0])), &m4(&hx(f[1])))), &hx(f[2])),
                "mv" => { let v = hx(f[1]); same(&mv(&m4(&hx(f[0])), [v[0], v[1], v[2], v[3]]), &hx(f[2])) }
                "inv" => match (inv(&m4(&hx(f[0]))), f[1]) { (Err(_), "ERR") => true, (Ok(r), e) if e != "ERR" => same(&flat4(&r), &hx(e)), _ => false },
                "inv3" => inv(&m3(&hx(f[0]))).map(|r| same(&flat3(&r), &hx(f[1]))).unwrap_or(false),
                "invt" => {
                    let iv = inv(&m3(&hx(f[0]))).unwrap();
                    let nl = hx(f[1]);
                    let mut o = [0.0; 3];
                    for i in 0..3 {
                        let mut s = iv[0][i] * nl[0];
                        s = iv[1][i].mul_add(nl[1], s);
                        o[i] = iv[2][i].mul_add(nl[2], s);
                    }
                    same(&o, &hx(f[2]))
                }
                "norm" | "norm4" => same(&[norm(&hx(f[0]))], &hx(f[1])),
                "det" => { let d = hx(f[1])[0]; (det3(&m3(&hx(f[0]))) < 0.0) == (d < 0.0) }
                "dot" => { let (a, b) = (hx(f[0]), hx(f[1])); let mut d = 0.0; for k in 0..4 { d = a[k].mul_add(b[k], d); } same(&[d], &hx(f[2])) }
                "chain" => { let w = m4(&hx(f[0])); let l = m4(&hx(f[1])); inv(&w).map(|iw| same(&flat4(&mm(&iw, &mm(&w, &l))), &hx(f[2]))).unwrap_or(false) }
                _ => true,
            };
            let e = bad.entry(op).or_default();
            e.1 += 1;
            if !ok { e.0 += 1; }
        }
        let msg: Vec<String> = bad.iter().map(|(k, (b, n))| format!("{k}: {b} of {n} differ")).collect();
        assert!(bad.values().all(|(b, _)| *b == 0), "{}", msg.join("\n"));
    }

    /// Regression test for black-mesh bug on per-vertex-color donors like m163a_h:
    /// parse_donor must prefer a smooth mesh with `fixed [Color=X: 0.5 ...]` over mesh 0.
    #[test]
    fn parse_donor_prefers_fixed_color_mesh() {
        let bch = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game_data/packs/3d/model/m163a_h/m163a_h.bch");
        let Ok(bytes) = std::fs::read(&bch) else { return };
        let donor = parse_donor(&bytes).expect("parse m163a_h");
        assert_eq!(donor.template_mesh, 1, "m163a_h mesh 0 has per-vertex Color; must pick mesh 1 with fixed Color");
    }
}
