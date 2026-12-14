//! The few Pillow 11 image operations `tools/level_map_image.py` uses, written to give the same pixels:
//! polygon fill and wide lines (ImageDraw), MaxFilter, GaussianBlur, ImageChops subtract / lighter / multiply,
//! alpha_composite, putalpha, and LANCZOS resize (premultiplied for RGBA). Checked against Pillow on random
//! inputs by `tools/parity_level_tools.py pil`.

/// An 8-bit image: `bands` = 1 (L) or 4 (RGBA), rows top to bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct Img {
    pub w: usize,
    pub h: usize,
    pub bands: usize,
    pub px: Vec<u8>,
}

impl Img {
    pub fn new(w: usize, h: usize, bands: usize, fill: &[u8]) -> Img {
        let mut px = Vec::with_capacity(w * h * bands);
        for _ in 0..w * h {
            px.extend_from_slice(&fill[..bands]);
        }
        Img { w, h, bands, px }
    }
    pub fn rgba(w: usize, h: usize, px: Vec<u8>) -> Img {
        Img { w, h, bands: 4, px }
    }
    fn set(&mut self, x: usize, y: usize, ink: &[u8]) {
        let o = (y * self.w + x) * self.bands;
        self.px[o..o + self.bands].copy_from_slice(&ink[..self.bands]);
    }
}

// ---------------------------------------------------------------------------------------------- drawing

/// `ROUND_UP` / `ROUND_DOWN` of draw.c (half away from zero / half toward zero).
fn round_up(f: f64) -> i32 {
    if f >= 0.0 { (f + 0.5).floor() as i32 } else { -((f.abs() + 0.5).floor() as i32) }
}
fn round_down(f: f64) -> i32 {
    if f >= 0.0 { (f - 0.5).ceil() as i32 } else { -((f.abs() - 0.5).ceil() as i32) }
}
fn round_up_f32(f: f32) -> i32 {
    if f >= 0.0 { ((f + 0.5f32) as f64).floor() as i32 } else { -(((f.abs() + 0.5f32) as f64).floor() as i32) }
}
fn round_down_f32(f: f32) -> i32 {
    if f >= 0.0 { ((f - 0.5f32) as f64).ceil() as i32 } else { -(((f.abs() - 0.5f32) as f64).ceil() as i32) }
}

#[derive(Clone, Copy, Debug)]
struct Edge {
    x0: i32,
    y0: i32,
    xmin: i32,
    ymin: i32,
    xmax: i32,
    ymax: i32,
    dx: f32,
}

fn edge(x0: i32, y0: i32, x1: i32, y1: i32) -> Edge {
    let (xmin, xmax) = if x0 <= x1 { (x0, x1) } else { (x1, x0) };
    let (ymin, ymax) = if y0 <= y1 { (y0, y1) } else { (y1, y0) };
    let dx = if y0 == y1 { 0.0 } else { (x1 - x0) as f32 / (y1 - y0) as f32 };
    Edge { x0, y0, xmin, ymin, xmax, ymax, dx }
}

fn hline(im: &mut Img, x0: i32, y0: i32, x1: i32, ink: &[u8]) {
    if y0 < 0 || y0 >= im.h as i32 {
        return;
    }
    let mut x0 = x0;
    let mut x1 = x1;
    if x0 < 0 {
        x0 = 0;
    } else if x0 >= im.w as i32 {
        return;
    }
    if x1 < 0 {
        return;
    } else if x1 >= im.w as i32 {
        x1 = im.w as i32 - 1;
    }
    while x0 <= x1 {
        im.set(x0 as usize, y0 as usize, ink);
        x0 += 1;
    }
}

/// draw.c `polygon_generic` without the alpha-blending variant.
fn fill_edges(im: &mut Img, e: &[Edge], ink: &[u8]) {
    if e.is_empty() {
        return;
    }
    let mut ymin = im.h as i32 - 1;
    let mut ymax = 0;
    let mut table: Vec<Edge> = vec![];
    for ed in e {
        ymin = ymin.min(ed.ymin);
        ymax = ymax.max(ed.ymax);
        if ed.ymin == ed.ymax {
            hline(im, ed.xmin, ed.ymin, ed.xmax, ink);
            continue;
        }
        table.push(*ed);
    }
    if ymin < 0 {
        ymin = 0;
    }
    if ymax > im.h as i32 {
        ymax = im.h as i32;
    }
    let mut xx: Vec<f32> = vec![0.0; table.len() * 2];
    let mut y = ymin;
    while y <= ymax {
        let mut j = 0;
        for i in 0..table.len() {
            let cur = table[i];
            if y >= cur.ymin && y <= cur.ymax {
                xx[j] = (y - cur.y0) as f32 * cur.dx + cur.x0 as f32;
                j += 1;
                if y == cur.ymax && y < ymax {
                    xx[j] = xx[j - 1];
                    j += 1;
                } else if cur.dx != 0.0 && xx[j - 1].round() == xx[j - 1] {
                    // connect discontiguous corners: two edges starting (or ending) on this row at the same x
                    for k in 0..i {
                        let other = table[k];
                        if (cur.dx > 0.0 && other.dx <= 0.0) || (cur.dx < 0.0 && other.dx >= 0.0) {
                            continue;
                        }
                        let joined = (y == cur.ymin && y == other.ymin) || (y == cur.ymax && y == other.ymax);
                        if joined && xx[j - 1] == (y - other.y0) as f32 * other.dx + other.x0 as f32 {
                            let offset = if y == cur.ymax { -1 } else { 1 };
                            let a = (y + offset - cur.y0) as f32 * cur.dx + cur.x0 as f32;
                            let b = (y + offset - other.y0) as f32 * other.dx + other.x0 as f32;
                            if y == cur.ymax {
                                xx[k] = if cur.dx > 0.0 { a.max(b) + 1.0 } else { a.min(b) - 1.0 };
                            } else {
                                xx[k] = if cur.dx > 0.0 { a.min(b) } else { a.max(b) + 1.0 };
                            }
                            break;
                        }
                    }
                }
            }
        }
        let s = &mut xx[..j];
        s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut i = 1;
        while i < j {
            hline(im, round_up_f32(xx[i - 1]), y, round_down_f32(xx[i]), ink);
            i += 2;
        }
        y += 1;
    }
}

/// `ImageDraw.polygon(xy, fill=ink)`.
pub fn polygon(im: &mut Img, xy: &[(f64, f64)], ink: &[u8]) {
    // `_draw_polygon` casts the vertices with (int): truncation toward zero
    let pts: Vec<(i32, i32)> = xy.iter().map(|&(x, y)| (x as i32, y as i32)).collect();
    let n = pts.len();
    if n == 0 {
        return;
    }
    if n == 1 {
        let (x, y) = pts[0];
        if x >= 0 && y >= 0 && (x as usize) < im.w && (y as usize) < im.h {
            im.set(x as usize, y as usize, ink);
        }
        return;
    }
    let mut e: Vec<Edge> = vec![];
    let mut i = 0;
    while i < n - 1 {
        let (x0, y0) = pts[i];
        let (x1, y1) = pts[i + 1];
        if y0 == y1 && i != 0 && y0 == pts[i - 1].1 {
            let px = pts[i - 1].0;
            let last = e.last_mut().unwrap();
            if x1 > x0 && x0 > px {
                last.xmax = x1;
                i += 1;
                continue;
            } else if x1 < x0 && x0 < px {
                last.xmin = x1;
                i += 1;
                continue;
            }
        }
        e.push(edge(x0, y0, x1, y1));
        i += 1;
    }
    if pts[n - 1] != pts[0] {
        e.push(edge(pts[n - 1].0, pts[n - 1].1, pts[0].0, pts[0].1));
    }
    fill_edges(im, &e, ink);
}

/// `ImagingDrawWideLine` of one segment.
fn wide_line(im: &mut Img, x0: i32, y0: i32, x1: i32, y1: i32, ink: &[u8], width: i32) {
    let (dx, dy) = (x1 - x0, y1 - y0);
    if dx == 0 && dy == 0 {
        if x0 >= 0 && y0 >= 0 && (x0 as usize) < im.w && (y0 as usize) < im.h {
            im.set(x0 as usize, y0 as usize, ink);
        }
        return;
    }
    let big = (dx as f64).hypot(dy as f64);
    let small = (width - 1) as f64 / 2.0;
    let ratio_max = round_up(small) as f64 / big;
    let ratio_min = round_down(small) as f64 / big;
    let dxmin = round_down(ratio_min * dy as f64);
    let dxmax = round_down(ratio_max * dy as f64);
    let dymin = round_down(ratio_min * dx as f64);
    let dymax = round_down(ratio_max * dx as f64);
    let v = [(x0 - dxmin, y0 + dymax), (x1 - dxmin, y1 + dymax), (x1 + dxmax, y1 - dymin), (x0 + dxmax, y0 - dymin)];
    let e = [edge(v[0].0, v[0].1, v[1].0, v[1].1), edge(v[1].0, v[1].1, v[2].0, v[2].1), edge(v[2].0, v[2].1, v[3].0, v[3].1), edge(v[3].0, v[3].1, v[0].0, v[0].1)];
    fill_edges(im, &e, ink);
}

/// `ImageDraw.line(xy, fill=ink, width=width)` for width > 1 (no joints).
pub fn lines(im: &mut Img, xy: &[(f64, f64)], ink: &[u8], width: i32) {
    for s in xy.windows(2) {
        let (a, b) = (s[0], s[1]);
        wide_line(im, a.0 as i32, a.1 as i32, b.0 as i32, b.1 as i32, ink, width);
    }
}

// ---------------------------------------------------------------------------------------------- filters (L images)

/// `MaxFilter(size)`: the largest value in a size x size window, edges extended.
pub fn max_filter(im: &Img, size: usize) -> Img {
    assert_eq!(im.bands, 1);
    let r = (size / 2) as i64;
    let (w, h) = (im.w as i64, im.h as i64);
    let at = |x: i64, y: i64| im.px[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
    // separable: max over rows, then over columns
    let mut tmp = vec![0u8; im.px.len()];
    for y in 0..h {
        for x in 0..w {
            let mut m = 0;
            for k in -r..=r {
                m = m.max(at(x + k, y));
            }
            tmp[(y * w + x) as usize] = m;
        }
    }
    let mut out = vec![0u8; im.px.len()];
    for y in 0..h {
        for x in 0..w {
            let mut m = 0;
            for k in -r..=r {
                m = m.max(tmp[((y + k).clamp(0, h - 1) * w + x) as usize]);
            }
            out[(y * w + x) as usize] = m;
        }
    }
    Img { w: im.w, h: im.h, bands: 1, px: out }
}

fn gaussian_radius(radius: f32, passes: i32) -> f32 {
    let sigma2 = radius * radius / passes as f32;
    let l_big = (12.0f64 * sigma2 as f64 + 1.0).sqrt() as f32;
    let l = ((l_big as f64 - 1.0) / 2.0).floor() as f32;
    let mut a = (2.0 * l + 1.0) * (l * (l + 1.0) - 3.0 * sigma2);
    a /= 6.0 * (sigma2 - (l + 1.0) * (l + 1.0));
    l + a
}

fn box_blur_line(out: &mut [u8], line: &[u8], radius: i32, ww: u32, fw: u32) {
    let lastx = line.len() as i32 - 1;
    let edge_a = (radius + 1).min(line.len() as i32);
    let edge_b = (line.len() as i32 - radius - 1).max(0);
    let px = |i: i32| line[i as usize] as u32;
    let mut acc: u32 = px(0) * (radius as u32 + 1);
    for x in 0..edge_a - 1 {
        acc = acc.wrapping_add(px(x));
    }
    acc = acc.wrapping_add(px(lastx).wrapping_mul((radius - edge_a + 1) as u32));
    let save = |bulk: u32| ((bulk as u64 + (1 << 23)) >> 24) as u8;
    let mv = |acc: &mut u32, sub: i32, add: i32| *acc = acc.wrapping_add(px(add)).wrapping_sub(px(sub));
    if edge_a <= edge_b {
        for x in 0..edge_a {
            mv(&mut acc, 0, x + radius);
            let bulk = acc.wrapping_mul(ww).wrapping_add((px(0) + px(x + radius + 1)).wrapping_mul(fw));
            out[x as usize] = save(bulk);
        }
        for x in edge_a..edge_b {
            mv(&mut acc, x - radius - 1, x + radius);
            let bulk = acc.wrapping_mul(ww).wrapping_add((px(x - radius - 1) + px(x + radius + 1)).wrapping_mul(fw));
            out[x as usize] = save(bulk);
        }
        for x in edge_b..=lastx {
            mv(&mut acc, x - radius - 1, lastx);
            let bulk = acc.wrapping_mul(ww).wrapping_add((px(x - radius - 1) + px(lastx)).wrapping_mul(fw));
            out[x as usize] = save(bulk);
        }
    } else {
        for x in 0..edge_b {
            mv(&mut acc, 0, x + radius);
            let bulk = acc.wrapping_mul(ww).wrapping_add((px(0) + px(x + radius + 1)).wrapping_mul(fw));
            out[x as usize] = save(bulk);
        }
        for x in edge_b..edge_a {
            mv(&mut acc, 0, lastx);
            let bulk = acc.wrapping_mul(ww).wrapping_add((px(0) + px(lastx)).wrapping_mul(fw));
            out[x as usize] = save(bulk);
        }
        for x in edge_a..=lastx {
            mv(&mut acc, x - radius - 1, lastx);
            let bulk = acc.wrapping_mul(ww).wrapping_add((px(x - radius - 1) + px(lastx)).wrapping_mul(fw));
            out[x as usize] = save(bulk);
        }
    }
}

fn hbox(px: &mut [u8], w: usize, h: usize, fradius: f32) {
    let radius = fradius as i32;
    let ww = ((1u32 << 24) as f32 / (fradius * 2.0 + 1.0)) as u32;
    let fw = ((1u32 << 24) - (radius as u32 * 2 + 1) * ww) / 2;
    let mut out = vec![0u8; w];
    for y in 0..h {
        box_blur_line(&mut out, &px[y * w..(y + 1) * w], radius, ww, fw);
        px[y * w..(y + 1) * w].copy_from_slice(&out);
    }
}

fn transpose(px: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; px.len()];
    for y in 0..h {
        for x in 0..w {
            out[x * h + y] = px[y * w + x];
        }
    }
    out
}

/// `GaussianBlur(radius)` (three box blur passes).
pub fn gaussian_blur(im: &Img, radius: f32) -> Img {
    assert_eq!(im.bands, 1);
    let r = gaussian_radius(radius, 3);
    let mut px = im.px.clone();
    if r != 0.0 {
        for _ in 0..3 {
            hbox(&mut px, im.w, im.h, r);
        }
        let mut t = transpose(&px, im.w, im.h);
        for _ in 0..3 {
            hbox(&mut t, im.h, im.w, r);
        }
        px = transpose(&t, im.h, im.w);
    }
    Img { w: im.w, h: im.h, bands: 1, px }
}

pub fn subtract(a: &Img, b: &Img) -> Img {
    Img { px: a.px.iter().zip(&b.px).map(|(&x, &y)| x.saturating_sub(y)).collect(), ..a.clone() }
}
pub fn lighter(a: &Img, b: &Img) -> Img {
    Img { px: a.px.iter().zip(&b.px).map(|(&x, &y)| x.max(y)).collect(), ..a.clone() }
}
pub fn multiply(a: &Img, b: &Img) -> Img {
    Img { px: a.px.iter().zip(&b.px).map(|(&x, &y)| (x as u32 * y as u32 / 255) as u8).collect(), ..a.clone() }
}
/// `im.point(lambda v: ...)` of an L image.
pub fn point(a: &Img, f: impl Fn(u8) -> u8) -> Img {
    let lut: Vec<u8> = (0..=255u8).map(&f).collect();
    Img { px: a.px.iter().map(|&v| lut[v as usize]).collect(), ..a.clone() }
}

/// `rgba.putalpha(l)`.
pub fn putalpha(rgba: &mut Img, alpha: &Img) {
    for (i, a) in alpha.px.iter().enumerate() {
        rgba.px[i * 4 + 3] = *a;
    }
}

/// `dst.alpha_composite(src)` (AlphaComposite.c, 7 bits of extra precision).
pub fn alpha_composite(dst: &mut Img, src: &Img) {
    const P: u32 = 7;
    let div = |a: u32| ((a >> 8) + a) >> 8;
    for (d, s) in dst.px.chunks_exact_mut(4).zip(src.px.chunks_exact(4)) {
        let sa = s[3] as u32;
        if sa == 0 {
            continue;
        }
        let blend = d[3] as u32 * (255 - sa);
        let outa255 = sa * 255 + blend;
        let coef1 = sa * 255 * 255 * (1 << P) / outa255;
        let coef2 = 255 * (1 << P) - coef1;
        for c in 0..3 {
            let t = s[c] as u32 * coef1 + d[c] as u32 * coef2;
            d[c] = (div(t + (0x80 << P)) >> P) as u8;
        }
        d[3] = div(outa255 + 0x80) as u8;
    }
}

// ---------------------------------------------------------------------------------------------- resize

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        return 1.0;
    }
    let x = x * std::f64::consts::PI;
    x.sin() / x
}

fn lanczos(x: f64) -> f64 {
    if (-3.0..3.0).contains(&x) { sinc(x) * sinc(x / 3.0) } else { 0.0 }
}

fn bilinear(x: f64) -> f64 {
    let x = if x < 0.0 { -x } else { x };
    if x < 1.0 { 1.0 - x } else { 0.0 }
}

/// Pillow's bicubic (a = -0.5)
fn bicubic(x: f64) -> f64 {
    let a = -0.5;
    let x = if x < 0.0 { -x } else { x };
    if x < 1.0 {
        ((a + 2.0) * x - (a + 3.0)) * x * x + 1.0
    } else if x < 2.0 {
        (((x - 5.0) * x + 8.0) * x - 4.0) * a
    } else {
        0.0
    }
}

/// a Pillow resampling filter: its function and support
#[derive(Clone, Copy)]
struct Filter(fn(f64) -> f64, f64);
const LANCZOS: Filter = Filter(lanczos, 3.0);
const BILINEAR: Filter = Filter(bilinear, 1.0);
const BICUBIC: Filter = Filter(bicubic, 2.0);

const PREC: u32 = 22;

/// (ksize, bounds [(xmin, n)], fixed-point coefficients)
fn coeffs(in_size: usize, out_size: usize, f: Filter) -> (usize, Vec<(usize, usize)>, Vec<i32>) {
    let scale = in_size as f64 / out_size as f64;
    let filterscale = if scale < 1.0 { 1.0 } else { scale };
    let support = f.1 * filterscale;
    let ksize = support.ceil() as usize * 2 + 1;
    let mut bounds = vec![];
    let mut kk = vec![0i32; out_size * ksize];
    for xx in 0..out_size {
        let center = (xx as f64 + 0.5) * scale;
        let ss = 1.0 / filterscale;
        let xmin = ((center - support + 0.5) as i64).max(0) as usize;
        let xmax = ((center + support + 0.5) as i64).min(in_size as i64) as usize - xmin;
        let mut k = vec![0f64; xmax];
        let mut ww = 0.0;
        for (x, kx) in k.iter_mut().enumerate() {
            let w = (f.0)((x as f64 + xmin as f64 - center + 0.5) * ss);
            *kx = w;
            ww += w;
        }
        for (x, kx) in k.iter().enumerate() {
            let v = if ww != 0.0 { kx / ww } else { *kx };
            kk[xx * ksize + x] = if v < 0.0 { (-0.5 + v * (1u32 << PREC) as f64) as i32 } else { (0.5 + v * (1u32 << PREC) as f64) as i32 };
        }
        bounds.push((xmin, xmax));
    }
    (ksize, bounds, kk)
}

fn clip8(v: i32) -> u8 {
    if v >= (1 << PREC << 8) {
        255
    } else if v <= 0 {
        0
    } else {
        (v >> PREC) as u8
    }
}

/// resize of 8-bit bands with a filter (no premultiplication).
fn resample(im: &Img, w: usize, h: usize, f: Filter) -> Img {
    let b = im.bands;
    let mut cur = im.clone();
    if w != im.w {
        let (ks, bounds, kk) = coeffs(im.w, w, f);
        // only the rows the vertical pass reads (all of them for a full-image resize)
        let mut px = vec![0u8; w * cur.h * b];
        for y in 0..cur.h {
            for (xx, &(xmin, n)) in bounds.iter().enumerate() {
                for c in 0..b {
                    let mut ss: i32 = 1 << (PREC - 1);
                    for x in 0..n {
                        ss = ss.wrapping_add(cur.px[(y * cur.w + x + xmin) * b + c] as i32 * kk[xx * ks + x]);
                    }
                    px[(y * w + xx) * b + c] = clip8(ss);
                }
            }
        }
        cur = Img { w, h: cur.h, bands: b, px };
    }
    if h != cur.h {
        let (ks, bounds, kk) = coeffs(cur.h, h, f);
        let mut px = vec![0u8; cur.w * h * b];
        for (yy, &(ymin, n)) in bounds.iter().enumerate() {
            for x in 0..cur.w {
                for c in 0..b {
                    let mut ss: i32 = 1 << (PREC - 1);
                    for y in 0..n {
                        ss = ss.wrapping_add(cur.px[((y + ymin) * cur.w + x) * b + c] as i32 * kk[yy * ks + y]);
                    }
                    px[(yy * cur.w + x) * b + c] = clip8(ss);
                }
            }
        }
        cur = Img { w: cur.w, h, bands: b, px };
    }
    cur
}

/// `Image.resize((w, h), Image.LANCZOS)`; RGBA goes through premultiplied RGBa like Pillow.
pub fn resize_lanczos(im: &Img, w: usize, h: usize) -> Img {
    resize_filter(im, w, h, LANCZOS)
}

/// `Image.resize((w, h), Image.BILINEAR)`; RGBA premultiplied like Pillow.
pub fn resize_bilinear(im: &Img, w: usize, h: usize) -> Img {
    resize_filter(im, w, h, BILINEAR)
}

/// `Image.resize((w, h), Image.BICUBIC)`; RGBA premultiplied like Pillow.
pub fn resize_bicubic(im: &Img, w: usize, h: usize) -> Img {
    resize_filter(im, w, h, BICUBIC)
}

/// The size `Image.thumbnail((max_w, max_h))` gives: the aspect kept, each side rounded (floor or ceil) to the
/// value closest to the aspect, at least 1. None when the image already fits.
pub fn thumbnail_size(w: usize, h: usize, max_w: usize, max_h: usize) -> Option<(usize, usize)> {
    if max_w >= w && max_h >= h {
        return None;
    }
    let (x, y) = (max_w as f64, max_h as f64);
    let aspect = w as f64 / h as f64;
    // min(floor, ceil, key=...): the first (floor) wins a tie
    let round_aspect = |n: f64, key: &dyn Fn(f64) -> f64| {
        let (lo, hi) = (n.floor(), n.ceil());
        (if key(hi) < key(lo) { hi } else { lo }).max(1.0) as usize
    };
    Some(if x / y >= aspect {
        (round_aspect(y * aspect, &|n| (aspect - n / y).abs()), max_h)
    } else {
        (max_w, round_aspect(x / aspect, &|n| if n == 0.0 { 0.0 } else { (aspect - x / n).abs() }))
    })
}

/// `Image.thumbnail((max_w, max_h))` of an RGBA image (bicubic; Pillow skips the reducing step for RGBA).
pub fn thumbnail(im: &Img, max_w: usize, max_h: usize) -> Option<Img> {
    let (w, h) = thumbnail_size(im.w, im.h, max_w, max_h)?;
    Some(resize_bicubic(im, w, h))
}

fn resize_filter(im: &Img, w: usize, h: usize, f: Filter) -> Img {
    if im.w == w && im.h == h {
        return im.clone();
    }
    if im.bands != 4 {
        return resample(im, w, h, f);
    }
    let mul = |a: u32, b: u32| {
        let t = a * b + 128;
        (((t >> 8) + t) >> 8) as u8
    };
    let mut pre = im.clone();
    for p in pre.px.chunks_exact_mut(4) {
        let a = p[3] as u32;
        for c in 0..3 {
            p[c] = mul(p[c] as u32, a);
        }
    }
    let mut out = resample(&pre, w, h, f);
    for p in out.px.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a != 255 && a != 0 {
            for c in 0..3 {
                p[c] = ((255 * p[c] as u32) / a).min(255) as u8;
            }
        }
    }
    out
}

/// `canvas.paste(img, (x, y))` without a mask (clipped).
pub fn paste(dst: &mut Img, src: &Img, x: i64, y: i64) {
    for sy in 0..src.h as i64 {
        let dy = y + sy;
        if dy < 0 || dy >= dst.h as i64 {
            continue;
        }
        for sx in 0..src.w as i64 {
            let dx = x + sx;
            if dx < 0 || dx >= dst.w as i64 {
                continue;
            }
            let s = ((sy as usize) * src.w + sx as usize) * src.bands;
            let d = ((dy as usize) * dst.w + dx as usize) * dst.bands;
            dst.px[d..d + dst.bands].copy_from_slice(&src.px[s..s + dst.bands]);
        }
    }
}

/// `Image.resize((w, h), Image.NEAREST)`: Pillow's ImagingScaleAffine (source x = COORD(0.5 * sx + k * sx), the
/// position stepped by repeated addition in double precision).
pub fn resize_nearest(im: &Img, w: usize, h: usize) -> Img {
    if im.w == w && im.h == h {
        return im.clone();
    }
    let coord = |v: f64| if v < 0.0 { -1i64 } else { v as i64 };
    let (ax, ay) = (im.w as f64 / w as f64, im.h as f64 / h as f64);
    let mut xs = Vec::with_capacity(w);
    let mut xo = ax * 0.5;
    for _ in 0..w {
        xs.push(coord(xo));
        xo += ax;
    }
    let mut out = Img::new(w, h, im.bands, &[0, 0, 0, 0]);
    let mut yo = ay * 0.5;
    for y in 0..h {
        let yi = coord(yo);
        yo += ay;
        if yi < 0 || yi >= im.h as i64 {
            continue;
        }
        for (x, &xi) in xs.iter().enumerate() {
            if xi < 0 || xi >= im.w as i64 {
                continue;
            }
            let s = (yi as usize * im.w + xi as usize) * im.bands;
            let d = (y * w + x) * im.bands;
            out.px[d..d + im.bands].copy_from_slice(&im.px[s..s + im.bands]);
        }
    }
    out
}

#[cfg(test)]
mod resize_tests {
    /// NEAREST / LANCZOS resizes recorded with Pillow 11 (build/rp/model_tools/nearest, skipped when missing)
    #[test]
    fn resize_matches_pillow() {
        let d = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../build/rp/model_tools/nearest");
        let Ok(cases) = std::fs::read_to_string(d.join("cases.txt")) else { return };
        let rd = |n: String| {
            let (w, h, px) = crate::texture_write::read_png_rgba(&d.join(n)).unwrap();
            super::Img::rgba(w, h, px)
        };
        for c in cases.lines() {
            let v: Vec<&str> = c.split(' ').collect();
            let (w, h): (usize, usize) = (v[1].parse().unwrap(), v[2].parse().unwrap());
            let im = rd(format!("{}_in.png", v[0]));
            assert!(super::resize_nearest(&im, w, h) == rd(format!("{}_near.png", v[0])), "nearest case {c}");
            assert!(super::resize_lanczos(&im, w, h) == rd(format!("{}_lz.png", v[0])), "lanczos case {c}");
            if let Ok(bl) = std::fs::metadata(d.join(format!("{}_bl.png", v[0]))) {
                let _ = bl;
                assert!(super::resize_bilinear(&im, w, h) == rd(format!("{}_bl.png", v[0])), "bilinear case {c}");
            }
        }
    }
}
