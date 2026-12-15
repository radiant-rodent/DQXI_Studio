//! Collision shapes of a level (docs/reference/COLLISION.md, tools/rcb_tool.py):
//! * `3d/bg/<level>/<level>_chit.rcb`: the hero's collision, walls and walkable floor;
//! * `3d/bg/<level>/<level>_yhit.rcb`: a simplified wall set that roaming monster symbols collide with (emulator, custom
//!   dungeon level: a yhit without walls let symbols walk into the rock). It is NOT a floor file.
//!
//! Triangles are one-sided: one blocks only from the side its normal `(b - a) x (c - a)` faces (emulator-proven).

use std::path::Path;

/// Which collision file a shape comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layer {
    /// `_chit.rcb`: the hero
    #[default]
    Hero,
    /// `_yhit.rcb`: roaming monster symbols
    Monster,
}

impl Layer {
    /// File suffix used in the project file and by tools/asset_replace.py.
    pub fn file(self) -> &'static str {
        match self {
            Layer::Hero => "chit",
            Layer::Monster => "yhit",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Layer::Hero => "Hero",
            Layer::Monster => "Monster",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Shape {
    /// file the shape is in, and its index there (what Save to mod refers to)
    pub layer: Layer,
    pub index: usize,
    pub name: String,
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<[u16; 3]>,
    /// surface attribute of the first triangle (0 = wall, 688 / 691 = floor in the church)
    pub attribute: u16,
}

impl Shape {
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for v in &self.vertices {
            for a in 0..3 {
                min[a] = min[a].min(v[a]);
                max[a] = max[a].max(v[a]);
            }
        }
        (min, max)
    }
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(o..o + 2)?.try_into().ok()?))
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

fn f32_at(d: &[u8], o: usize) -> Option<f32> {
    Some(f32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

/// Parses an `rcbl` file; `None` if it does not look like one.
pub fn parse(d: &[u8]) -> Option<Vec<Shape>> {
    if d.get(0..4)? != b"rcbl" {
        return None;
    }
    let count = u32_at(d, 0x30)? as usize;
    let names = u16_at(d, 0x36)? as usize;
    let table = u32_at(d, 0x48)? as usize;
    let mut labels = Vec::new();
    for n in 0..names {
        let at = u32_at(d, table + 4 * n)? as usize;
        let end = d.get(at..)?.iter().position(|b| *b == 0)? + at;
        labels.push(String::from_utf8_lossy(&d[at..end]).to_string());
    }
    let mut out = Vec::new();
    for i in 0..count.min(4096) {
        let o = 0x54 + 96 * i;
        let id = u32_at(d, o)? as usize & 0xFFFF;
        let counts = u32_at(d, o + 4)?;
        let (nv, nt) = ((counts >> 16) as usize, (counts & 0xFFFF) as usize);
        let va = u32_at(d, o + 8)? as usize;
        let ia = u32_at(d, o + 12)? as usize;
        let mut shape = Shape { index: i, name: labels.get(id).cloned().unwrap_or_default(), ..Default::default() };
        for k in 0..nv {
            let p = va + 12 * k;
            shape.vertices.push([f32_at(d, p)?, f32_at(d, p + 4)?, f32_at(d, p + 8)?]);
        }
        for k in 0..nt {
            let p = ia + 8 * k;
            let tri = [u16_at(d, p)?, u16_at(d, p + 2)?, u16_at(d, p + 4)?];
            if tri.iter().all(|v| (*v as usize) < nv) {
                if shape.triangles.is_empty() {
                    shape.attribute = u16_at(d, p + 6)?;
                }
                shape.triangles.push(tri);
            }
        }
        out.push(shape);
    }
    Some(out)
}

/// The collision of a level, hero shapes (`_chit.rcb`) first, then monster shapes (`_yhit.rcb`). Variants without their own
/// background pack use the `a` pack.
pub fn generated(root: &Path, level: &str) -> bool {
    let name = if root.join("game_data/packs/3d/bg").join(level).is_dir() || level.is_empty() {
        level.to_string()
    } else {
        format!("{}a", &level[..level.len() - 1])
    };
    root.join("game_assets/maps").join(&name).join(format!("{name}_chit.generated.rcb")).is_file()
}

pub fn load(root: &Path, level: &str) -> Option<Vec<Shape>> {
    let bg = root.join("game_data/packs/3d/bg");
    let mut names = vec![level.to_string()];
    if level.len() > 1 {
        names.push(format!("{}a", &level[..level.len() - 1]));
    }
    // a collision generated from a model (tools/collision_gen.py) is what Save to mod builds on, so it is what the editor shows
    let read = |name: &str, kind: &str| {
        std::fs::read(root.join("game_assets/maps").join(name).join(format!("{name}_{kind}.generated.rcb")))
            .or_else(|_| std::fs::read(bg.join(name).join(format!("{name}_{kind}.rcb"))))
    };
    for name in names {
        let Ok(bytes) = read(&name, "chit") else { continue };
        let Some(mut shapes) = parse(&bytes) else { continue };
        if let Some(monster) = read(&name, "yhit").ok().and_then(|b| parse(&b)) {
            shapes.extend(monster.into_iter().map(|s| Shape { layer: Layer::Monster, ..s }));
        }
        return Some(shapes);
    }
    None
}

/// Normal of a triangle, `(b - a) x (c - a)` (not normalised); the side a collision triangle blocks from.
pub fn normal(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f32; 3] {
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The church nave's right wall (x = 6.5) faces the room (-x), like every retail wall faces the walkable side.
    #[test]
    fn church_walls_face_the_room() {
        let root = crate::utils::Dirs::detect().root;
        let Some(shapes) = load(&root, "b002_101a") else {
            eprintln!("skipping: church collision not extracted");
            return;
        };
        assert!(shapes.iter().any(|s| s.layer == Layer::Monster), "yhit shapes load too");
        let wall = shapes
            .iter()
            .filter(|s| s.layer == Layer::Hero)
            .flat_map(|s| s.triangles.iter().map(move |t| (s, t)))
            .find(|(s, t)| t.iter().all(|k| (s.vertices[*k as usize][0] - 6.5).abs() < 1e-3))
            .expect("a triangle on the wall x = 6.5");
        let (s, t) = wall;
        let n = normal(s.vertices[t[0] as usize], s.vertices[t[1] as usize], s.vertices[t[2] as usize]);
        assert!(n[0] < 0.0, "x = 6.5 wall faces -x, got {n:?}");
    }
}
