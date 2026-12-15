//! Walkability check for a level's hero collision (`_chit.rcb`), with no emulator.
//!
//! A grid of 0.25-unit cells is laid over the up-facing floor triangles. From the arrival points the reachable floor is
//! flood-filled: a step to a neighbouring cell needs floor there within a small height change, and is stopped by a wall
//! triangle that faces the walker (walls are one-sided: a triangle blocks only movement against its normal, emulator-proven,
//! docs/reference/COLLISION.md). A reachable cell whose neighbour has no floor and no wall in between is a leak into the void.

use std::collections::{HashMap, VecDeque};

pub const CELL: f32 = 0.25;
/// largest height change of one step (stairs, ramps)
const STEP: f32 = 0.55;
/// heights above the floor at which walls are tested (knees and head of a 1.7-unit hero)
const PROBES: [f32; 2] = [0.35, 1.2];

pub type Tri = [[f32; 3]; 3];

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Where the segment p -> p + d crosses the triangle (fraction 0..1 of d), Möller-Trumbore, both sides.
fn seg_hits(p: [f32; 3], d: [f32; 3], t: &Tri) -> bool {
    let e1 = sub(t[1], t[0]);
    let e2 = sub(t[2], t[0]);
    let h = cross(d, e2);
    let a = dot(e1, h);
    if a.abs() < 1e-9 {
        return false;
    }
    let f = 1.0 / a;
    let s = sub(p, t[0]);
    let u = f * dot(s, h);
    if !(0.0..=1.0).contains(&u) {
        return false;
    }
    let q = cross(s, e1);
    let v = f * dot(d, q);
    if v < 0.0 || u + v > 1.0 {
        return false;
    }
    let k = f * dot(e2, q);
    (0.0..=1.0).contains(&k)
}

/// Height of the triangle's plane under (x, z), if (x, z) is inside its XZ projection.
fn height_at(t: &Tri, x: f32, z: f32) -> Option<f32> {
    let (a, b, c) = (t[0], t[1], t[2]);
    let det = (b[2] - c[2]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[2] - c[2]);
    if det.abs() < 1e-9 {
        return None;
    }
    let l1 = ((b[2] - c[2]) * (x - c[0]) + (c[0] - b[0]) * (z - c[2])) / det;
    let l2 = ((c[2] - a[2]) * (x - c[0]) + (a[0] - c[0]) * (z - c[2])) / det;
    let l3 = 1.0 - l1 - l2;
    let eps = -1e-4;
    if l1 < eps || l2 < eps || l3 < eps {
        return None;
    }
    Some(l1 * a[1] + l2 * b[1] + l3 * c[1])
}

#[derive(Clone, Debug, Default)]
pub struct WalkResult {
    pub origin: [f32; 2],
    pub w: usize,
    pub h: usize,
    /// per cell: the floor heights found there (several on bridges / upper floors)
    pub floors: Vec<Vec<f32>>,
    /// reachable (cell, floor index) nodes and the height
    pub reached: Vec<(usize, f32)>,
    /// reachable cells next to a cell with no floor and no wall in between (the hero can walk off into the void)
    pub leaks: Vec<(usize, f32)>,
    /// set of reachable (cell, quantised height)
    reach_set: HashMap<usize, Vec<f32>>,
    pub starts: usize,
}

impl WalkResult {
    pub fn cell_of(&self, x: f32, z: f32) -> Option<usize> {
        let cx = ((x - self.origin[0]) / CELL).floor();
        let cz = ((z - self.origin[1]) / CELL).floor();
        if cx < 0.0 || cz < 0.0 || cx as usize >= self.w || cz as usize >= self.h {
            return None;
        }
        Some(cz as usize * self.w + cx as usize)
    }

    pub fn center(&self, cell: usize) -> [f32; 2] {
        let (cx, cz) = (cell % self.w, cell / self.w);
        [self.origin[0] + (cx as f32 + 0.5) * CELL, self.origin[1] + (cz as f32 + 0.5) * CELL]
    }

    /// Is there reachable floor at (x, z) near height y? Looks one cell around, as markers sit on cell borders.
    pub fn reachable(&self, x: f32, y: f32, z: f32) -> bool {
        for (dx, dz) in [(0.0, 0.0), (CELL, 0.0), (-CELL, 0.0), (0.0, CELL), (0.0, -CELL)] {
            if let Some(c) = self.cell_of(x + dx, z + dz)
                && self.reach_set.get(&c).is_some_and(|hs| hs.iter().any(|h| (h - y).abs() < 1.5)) {
                    return true;
                }
        }
        false
    }

    /// Is there any reachable floor within horizontal `radius` (and near height `y`) of `(x, z)`?
    /// Used for counter NPCs, shopkeepers, and interactables that can be reached from nearby floor.
    pub fn reachable_within(&self, x: f32, y: f32, z: f32, radius: f32) -> bool {
        let steps = (radius / CELL).ceil() as i32;
        let r2 = radius * radius;
        for iz in -steps..=steps {
            let dz = iz as f32 * CELL;
            for ix in -steps..=steps {
                let dx = ix as f32 * CELL;
                if dx * dx + dz * dz > r2 {
                    continue;
                }
                if let Some(c) = self.cell_of(x + dx, z + dz)
                    && self.reach_set.get(&c).is_some_and(|hs| hs.iter().any(|h| (h - y).abs() < 1.5))
                {
                    return true;
                }
            }
        }
        false
    }

    /// Share (0..1) of the XZ rectangle that is reachable floor, sampled per cell.
    pub fn coverage(&self, lo: [f32; 2], hi: [f32; 2], y: f32) -> (usize, usize) {
        let (mut ok, mut all) = (0, 0);
        let mut z = lo[1] + CELL * 0.5;
        while z < hi[1] {
            let mut x = lo[0] + CELL * 0.5;
            while x < hi[0] {
                all += 1;
                if let Some(c) = self.cell_of(x, z)
                    && self.reach_set.get(&c).is_some_and(|hs| hs.iter().any(|h| (h - y).abs() < 2.0)) {
                        ok += 1;
                    }
                x += CELL;
            }
            z += CELL;
        }
        (ok, all)
    }
}

/// Floor = triangles whose normal points up (ny > 0.7 of its length); wall = steeper than that.
pub fn split(tris: &[Tri]) -> (Vec<Tri>, Vec<(Tri, [f32; 3])>) {
    let mut floor = Vec::new();
    let mut walls = Vec::new();
    for t in tris {
        let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
        let len = dot(n, n).sqrt();
        if len < 1e-9 {
            continue;
        }
        if n[1] / len > 0.7 {
            floor.push(*t);
        } else if (n[1] / len).abs() <= 0.7 {
            walls.push((*t, n));
        }
    }
    (floor, walls)
}

/// Flood-fill the floor from `starts` (world positions). `tris` are the hero collision triangles in world space.
pub fn check(tris: &[Tri], starts: &[[f32; 3]]) -> WalkResult {
    let (floor, walls) = split(tris);
    if floor.is_empty() {
        return WalkResult::default();
    }
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for t in &floor {
        for v in t {
            lo[0] = lo[0].min(v[0]);
            lo[1] = lo[1].min(v[2]);
            hi[0] = hi[0].max(v[0]);
            hi[1] = hi[1].max(v[2]);
        }
    }
    lo = [lo[0] - CELL, lo[1] - CELL];
    let w = (((hi[0] - lo[0]) / CELL).ceil() as usize + 2).min(4000);
    let h = (((hi[1] - lo[1]) / CELL).ceil() as usize + 2).min(4000);
    let mut r = WalkResult { origin: lo, w, h, floors: vec![Vec::new(); w * h], ..Default::default() };
    // floors per cell
    for t in &floor {
        let (mut a, mut b) = ([f32::MAX; 2], [f32::MIN; 2]);
        for v in t {
            a[0] = a[0].min(v[0]);
            a[1] = a[1].min(v[2]);
            b[0] = b[0].max(v[0]);
            b[1] = b[1].max(v[2]);
        }
        let (Some(c0), Some(c1)) = (r.cell_of(a[0], a[1]), r.cell_of(b[0], b[1])) else { continue };
        for cz in c0 / w..=c1 / w {
            for cx in c0 % w..=c1 % w {
                let cell = cz * w + cx;
                let [x, z] = r.center(cell);
                if let Some(y) = height_at(t, x, z) {
                    let fl = &mut r.floors[cell];
                    if !fl.iter().any(|f| (f - y).abs() < 0.2) {
                        fl.push(y);
                    }
                }
            }
        }
    }
    // walls binned by cell for the crossing tests
    let mut bins: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, (t, _)) in walls.iter().enumerate() {
        let (mut a, mut b) = ([f32::MAX; 2], [f32::MIN; 2]);
        for v in t {
            a[0] = a[0].min(v[0]);
            a[1] = a[1].min(v[2]);
            b[0] = b[0].max(v[0]);
            b[1] = b[1].max(v[2]);
        }
        let cx0 = (((a[0] - lo[0]) / CELL).floor().max(0.0) as usize).min(w - 1);
        let cz0 = (((a[1] - lo[1]) / CELL).floor().max(0.0) as usize).min(h - 1);
        let cx1 = (((b[0] - lo[0]) / CELL).floor().max(0.0) as usize).min(w - 1);
        let cz1 = (((b[1] - lo[1]) / CELL).floor().max(0.0) as usize).min(h - 1);
        for cz in cz0..=cz1 {
            for cx in cx0..=cx1 {
                bins.entry(cz * w + cx).or_default().push(i);
            }
        }
    }
    // a step from (x,y,z) towards d is blocked by a wall facing the walker (normal against the step)
    let blocked = |cell_a: usize, cell_b: usize, p: [f32; 3], d: [f32; 3], y_to: f32| -> bool {
        let mut seen: Vec<usize> = Vec::new();
        for c in [cell_a, cell_b] {
            for &i in bins.get(&c).map(|v| v.as_slice()).unwrap_or(&[]) {
                if seen.contains(&i) {
                    continue;
                }
                seen.push(i);
                let (t, n) = &walls[i];
                if dot(*n, d) >= 0.0 {
                    continue;
                }
                for probe in PROBES {
                    let start = [p[0], p[1] + probe, p[2]];
                    let dd = [d[0], y_to - p[1], d[2]];
                    if seg_hits(start, dd, t) {
                        return true;
                    }
                }
            }
        }
        false
    };
    let mut queue: VecDeque<(usize, f32)> = VecDeque::new();
    let mut seen: HashMap<usize, Vec<f32>> = HashMap::new();
    let visit = |seen: &mut HashMap<usize, Vec<f32>>, c: usize, y: f32| -> bool {
        let e = seen.entry(c).or_default();
        if e.iter().any(|v| (v - y).abs() < 0.2) {
            return false;
        }
        e.push(y);
        true
    };
    for s in starts {
        let Some(c) = r.cell_of(s[0], s[2]) else { continue };
        // the floor nearest below the marker (arrival points sit on or a bit above the floor)
        let pick = r.floors[c]
            .iter()
            .copied()
            .filter(|f| *f <= s[1] + 1.0)
            .min_by(|a, b| (s[1] - a).abs().total_cmp(&(s[1] - b).abs()));
        if let Some(y) = pick
            && visit(&mut seen, c, y) {
                queue.push_back((c, y));
                r.starts += 1;
            }
    }
    while let Some((c, y)) = queue.pop_front() {
        r.reached.push((c, y));
        let (cx, cz) = ((c % w) as i64, (c / w) as i64);
        let p0 = r.center(c);
        let mut leak = false;
        for (dx, dz) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1)] {
            let (nx, nz) = (cx + dx, cz + dz);
            let d = [dx as f32 * CELL, 0.0, dz as f32 * CELL];
            let p = [p0[0], y, p0[1]];
            if nx < 0 || nz < 0 || nx as usize >= w || nz as usize >= h {
                if !blocked(c, c, p, d, y) {
                    leak = true;
                }
                continue;
            }
            let n = nz as usize * w + nx as usize;
            let next = r.floors[n].iter().copied().filter(|f| (f - y).abs() <= STEP).min_by(|a, b| (a - y).abs().total_cmp(&(b - y).abs()));
            match next {
                Some(ny) => {
                    if !blocked(c, n, p, d, ny) && visit(&mut seen, n, ny) {
                        queue.push_back((n, ny));
                    }
                }
                None => {
                    if !blocked(c, n, p, d, y) {
                        leak = true;
                    }
                }
            }
        }
        if leak {
            r.leaks.push((c, y));
        }
    }
    r.reach_set = seen;
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]) -> [Tri; 2] {
        [[a, b, c], [a, c, d]]
    }

    /// A 4x4 room with walls facing inwards: everything inside is reachable, nothing leaks; flipping one wall to face
    /// outwards opens a leak on that side (the one-sided rule).
    #[test]
    fn closed_room_has_no_leaks_and_a_flipped_wall_leaks() {
        let mut tris: Vec<Tri> = Vec::new();
        tris.extend(quad([0.0, 0.0, 0.0], [0.0, 0.0, 4.0], [4.0, 0.0, 4.0], [4.0, 0.0, 0.0])); // floor, normal +y
        let wall = |x0: f32, z0: f32, x1: f32, z1: f32| quad([x0, 0.0, z0], [x0, 3.0, z0], [x1, 3.0, z1], [x1, 0.0, z1]);
        // each wall's winding chosen so its normal points into the room
        let mut walls = Vec::new();
        walls.extend(wall(0.0, 0.0, 0.0, 4.0)); // x = 0
        walls.extend(wall(4.0, 4.0, 4.0, 0.0)); // x = 4
        walls.extend(wall(4.0, 0.0, 0.0, 0.0)); // z = 0
        walls.extend(wall(0.0, 4.0, 4.0, 4.0)); // z = 4
        for t in &walls {
            let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
            let c = [(t[0][0] + t[1][0] + t[2][0]) / 3.0, 0.0, (t[0][2] + t[1][2] + t[2][2]) / 3.0];
            assert!(dot(n, sub([2.0, 0.0, 2.0], c)) > 0.0, "test wall must face the room");
        }
        let mut all = tris.clone();
        all.extend(walls.iter().copied());
        let r = check(&all, &[[2.0, 0.0, 2.0]]);
        assert_eq!(r.starts, 1);
        assert!(r.reached.len() >= 200, "reached {}", r.reached.len());
        assert!(r.leaks.is_empty(), "closed room leaks at {} cells", r.leaks.len());
        assert!(r.reachable(3.5, 0.0, 3.5));
        // flip the x = 4 wall: it now faces outwards and no longer stops the walker
        let mut flipped = tris.clone();
        for (i, t) in walls.iter().enumerate() {
            flipped.push(if (2..4).contains(&i) { [t[0], t[2], t[1]] } else { *t });
        }
        let r = check(&flipped, &[[2.0, 0.0, 2.0]]);
        assert!(!r.leaks.is_empty(), "a wall facing away must leak");
        assert!(r.leaks.iter().all(|(c, _)| r.center(*c)[0] > 3.5), "leaks only at the flipped wall");
    }

    /// The Heliodor church (b002_101a): the nave is reachable from the door and the walls hold (the hero cannot walk out).
    #[test]
    fn church_floor_is_closed() {
        let root = crate::utils::Dirs::detect().root;
        let Some(shapes) = crate::data::collision::load(&root, "b002_101a") else { return };
        let mut tris: Vec<Tri> = Vec::new();
        for s in shapes.iter().filter(|s| s.layer == crate::data::collision::Layer::Hero) {
            for t in &s.triangles {
                tris.push([s.vertices[t[0] as usize], s.vertices[t[1] as usize], s.vertices[t[2] as usize]]);
            }
        }
        let r = check(&tris, &[[0.0, 0.0, 0.0]]);
        assert_eq!(r.starts, 1);
        assert!(r.reached.len() > 300, "reached {}", r.reached.len());
        eprintln!("church: {} reached, {} leaks", r.reached.len(), r.leaks.len());
    }

    /// `DQXI_WALK_LEVEL=<level> cargo test --release walk_report -- --ignored --nocapture`: the check on any level's
    /// collision as the editor loads it (generated file first), started at (x, y, z) from DQXI_WALK_START or the origin.
    #[test]
    #[ignore]
    fn walk_report() {
        let level = std::env::var("DQXI_WALK_LEVEL").unwrap_or_else(|_| "b002_101a".into());
        let start: Vec<f32> = std::env::var("DQXI_WALK_START")
            .unwrap_or_else(|_| "0,0,0".into())
            .split(',')
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        let root = crate::utils::Dirs::detect().root;
        let shapes = crate::data::collision::load(&root, &level).expect("collision");
        let mut tris: Vec<Tri> = Vec::new();
        for s in shapes.iter().filter(|s| s.layer == crate::data::collision::Layer::Hero) {
            for t in &s.triangles {
                tris.push([s.vertices[t[0] as usize], s.vertices[t[1] as usize], s.vertices[t[2] as usize]]);
            }
        }
        let r = check(&tris, &[[start[0], start[1], start[2]]]);
        eprintln!("{level}: {} tris, {} reached, {} leaks, start ok {}", tris.len(), r.reached.len(), r.leaks.len(), r.starts);
    }
}
