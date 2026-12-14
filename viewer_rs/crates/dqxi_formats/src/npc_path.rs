//! NPC walk paths of level records (found 2026-12-05 by reading the retail files; not emulator-tested yet).
//!
//! **3D** (`level3d`, actor record `+0x1F0[100]`): the descriptor at actor `+0x10` (`u32 count`, self-relative `i32`
//! pointer) lists 8-byte path headers (`count` 0 or 1). A header is another descriptor: `u32 point count`, pointer to
//! 40-byte points. 264 retail characters have one (2 to 23 points; point 1 is the character's own position on 244).
//!
//! | point | meaning |
//! |---|---|
//! | +0x00 / +0x04 | descriptor of a per-point action list (12 retail points; kept as it is) |
//! | +0x08 | position x, y, z |
//! | +0x14 | rotation x, y, z (y = facing while it stands at the point) |
//! | +0x20 | f32 pause at the point (0, 1, 2, 3, 5 ...; read as seconds) |
//! | +0x24 | u16 motion played at the point (0xFFFF = none) |
//! | +0x26 | two bytes kept as they are (0x00 0x40 on most) |
//!
//! **2D** (`level2d`, actor record 60 bytes): the descriptor at actor `+0x10` lists 16-byte headers (`u32 point count`,
//! pointer to 24-byte points, then 8 bytes kept as they are: `00000000 00404040` on all 283 retail paths).
//!
//! | point | meaning |
//! |---|---|
//! | +0x00 / +0x04 | per-point action list descriptor (kept) |
//! | +0x08 / +0x0A | i16 x, y offset in cells (8 px) from the character's own cell (b001_102c: 130 x 38 cells here, 66 x 20 units in its 3D twin, the map's own ratio) |
//! | +0x0C | four bytes kept as they are (`02 00 01 00` on all but one) |
//! | +0x10 | f32 pause at the point (0.15 .. 0.6 in retail) |
//! | +0x14 | u16 motion (0xFFFF = none) |
//! | +0x16 | u8 facing while it stands there: 0, 2, 4, 6 (8 directions), 0xFF = keep |
//! | +0x17 | u8 kept |
//!
//! Writing appends a new header block and a new point block at the end of the file (the scheme `level_records` uses
//! for grown arrays) and re-aims the actor's `+0x10` descriptor; the old blocks stay in place, unreferenced.

use serde::{Deserialize, Serialize};

use crate::level_records::Level;

pub const PATH_FIELD: usize = 0x10;
pub const POINT_3D: usize = 40;
pub const POINT_2D: usize = 24;
pub const HEADER_3D: usize = 8;
pub const HEADER_2D: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Dim {
    D3,
    D2,
}

impl Dim {
    fn point(self) -> usize {
        match self {
            Dim::D3 => POINT_3D,
            Dim::D2 => POINT_2D,
        }
    }
    fn header(self) -> usize {
        match self {
            Dim::D3 => HEADER_3D,
            Dim::D2 => HEADER_2D,
        }
    }
}

/// One point of a walk path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PathPoint {
    /// 3D: world position. 2D: x, y offset in cells (8 px) from the character's cell in [0], [1] ([2] unused).
    pub pos: [f32; 3],
    /// 3D: facing (rotation about the vertical axis) while it stands at the point. 2D: unused.
    #[serde(default)]
    pub facing: f32,
    /// 2D: direction byte (0..7, 0xFF = keep the walking direction). 3D: unused.
    #[serde(default = "keep_dir")]
    pub dir: u8,
    /// pause at the point
    #[serde(default)]
    pub wait: f32,
    /// motion played at the point (0xFFFF = none)
    #[serde(default = "no_motion")]
    pub motion: u16,
    /// the bytes of the record that are not decoded, kept as they are (whole point, original layout)
    #[serde(default)]
    pub raw: Vec<u8>,
    /// absolute offset of this point's action list in the ORIGINAL file and its count (kept on a rewrite)
    #[serde(default)]
    pub action: Option<(u32, usize)>,
}

fn keep_dir() -> u8 {
    0xFF
}
fn no_motion() -> u16 {
    0xFFFF
}

impl PathPoint {
    /// A new point: a template that matches the retail records.
    pub fn new(dim: Dim, pos: [f32; 3]) -> PathPoint {
        let mut raw = vec![0u8; dim.point()];
        match dim {
            Dim::D3 => raw[0x24..0x28].copy_from_slice(&[0xFF, 0xFF, 0x00, 0x40]),
            Dim::D2 => {
                raw[0x0C..0x10].copy_from_slice(&[0x02, 0x00, 0x01, 0x00]);
                raw[0x14..0x18].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0x00]);
            }
        }
        PathPoint { pos, facing: 0.0, dir: 0xFF, wait: 0.0, motion: 0xFFFF, raw, action: None }
    }
}

/// A character's walk path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NpcPath {
    pub points: Vec<PathPoint>,
    /// 2D header bytes +8..+16 (kept)
    #[serde(default)]
    pub header_tail: Vec<u8>,
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()))
}
fn f32_at(d: &[u8], o: usize) -> Option<f32> {
    u32_at(d, o).map(f32::from_bits)
}
fn target(field: usize, rel: u32) -> usize {
    (field as u64).wrapping_add(rel as i32 as i64 as u64) as usize
}

/// The walk path of the actor record at `rec` (None: the actor has none or the data does not fit).
pub fn read(raw: &[u8], rec: usize, dim: Dim) -> Option<NpcPath> {
    let count = u32_at(raw, rec + PATH_FIELD)?;
    if count != 1 {
        return None;
    }
    let head = target(rec + PATH_FIELD + 4, u32_at(raw, rec + PATH_FIELD + 4)?);
    let n = u32_at(raw, head)? as usize;
    if n == 0 || n > 256 {
        return None;
    }
    let pts = target(head + 4, u32_at(raw, head + 4)?);
    let size = dim.point();
    if pts.checked_add(n * size)? > raw.len() {
        return None;
    }
    let mut points = Vec::with_capacity(n);
    for k in 0..n {
        let e = pts + k * size;
        let bytes = raw[e..e + size].to_vec();
        let ac = u32_at(raw, e)?;
        let action = (ac != 0).then(|| (ac, target(e + 4, u32_at(raw, e + 4).unwrap_or(0))));
        let p = match dim {
            Dim::D3 => PathPoint {
                pos: [f32_at(raw, e + 8)?, f32_at(raw, e + 12)?, f32_at(raw, e + 16)?],
                facing: f32_at(raw, e + 0x18)?,
                dir: 0xFF,
                wait: f32_at(raw, e + 0x20)?,
                motion: u16::from_le_bytes([raw[e + 0x24], raw[e + 0x25]]),
                raw: bytes,
                action,
            },
            Dim::D2 => PathPoint {
                pos: [i16::from_le_bytes([raw[e + 8], raw[e + 9]]) as f32, i16::from_le_bytes([raw[e + 10], raw[e + 11]]) as f32, 0.0],
                facing: 0.0,
                dir: raw[e + 0x16],
                wait: f32_at(raw, e + 0x10)?,
                motion: u16::from_le_bytes([raw[e + 0x14], raw[e + 0x15]]),
                raw: bytes,
                action,
            },
        };
        if !p.pos.iter().chain([p.wait].iter()).all(|v| v.is_finite() && v.abs() < 1e6) {
            return None;
        }
        points.push(p);
    }
    let header_tail = match dim {
        Dim::D2 => raw.get(head + 8..head + 16).map(<[u8]>::to_vec).unwrap_or_default(),
        Dim::D3 => vec![],
    };
    Some(NpcPath { points, header_tail })
}

fn put_u32(d: &mut [u8], o: usize, v: u32) {
    d[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn rel(field: usize, target: usize) -> u32 {
    (target as u64).wrapping_sub(field as u64) as u32
}

/// The bytes of one point (the action list pointer is filled in by `write`).
fn point_bytes(p: &PathPoint, dim: Dim) -> Vec<u8> {
    let size = dim.point();
    let mut b = if p.raw.len() == size { p.raw.clone() } else { PathPoint::new(dim, p.pos).raw };
    b[0..8].fill(0);
    match dim {
        Dim::D3 => {
            for a in 0..3 {
                b[8 + 4 * a..12 + 4 * a].copy_from_slice(&p.pos[a].to_le_bytes());
            }
            b[0x18..0x1C].copy_from_slice(&p.facing.to_le_bytes());
            b[0x20..0x24].copy_from_slice(&p.wait.to_le_bytes());
            b[0x24..0x26].copy_from_slice(&p.motion.to_le_bytes());
        }
        Dim::D2 => {
            let c = |v: f32| (v.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16).to_le_bytes();
            b[8..10].copy_from_slice(&c(p.pos[0]));
            b[10..12].copy_from_slice(&c(p.pos[1]));
            b[0x10..0x14].copy_from_slice(&p.wait.to_le_bytes());
            b[0x14..0x16].copy_from_slice(&p.motion.to_le_bytes());
            b[0x16] = p.dir;
        }
    }
    b
}

/// Give the actor record at `rec` (an offset of the file the level was opened from; moved records are followed)
/// the walk path `path` (None or no points: no path). Appends the new blocks; the level decodes afterwards.
pub fn write(level: &mut Level, rec: usize, path: Option<&NpcPath>, dim: Dim) -> Result<(), String> {
    let rec = level.resolve_offset(rec);
    if rec + PATH_FIELD + 8 > level.raw.len() {
        return Err(format!("walk path: record 0x{rec:X} is outside the file"));
    }
    let field = rec + PATH_FIELD;
    let points = path.map(|p| p.points.as_slice()).unwrap_or(&[]);
    if points.is_empty() {
        put_u32(&mut level.raw, field, 0);
        put_u32(&mut level.raw, field + 4, 0);
        level.known.remove(&(field + 4));
        level.finish()?;
        return Ok(());
    }
    // the points first, then the header that points at them
    let mut payload = Vec::with_capacity(points.len() * dim.point());
    for p in points {
        payload.extend_from_slice(&point_bytes(p, dim));
    }
    let pts = level.append_raw_block(&payload);
    for (k, p) in points.iter().enumerate() {
        if let Some((count, to)) = p.action {
            let e = pts + k * dim.point();
            put_u32(&mut level.raw, e, count);
            let to = level.resolve_offset(to);
            put_u32(&mut level.raw, e + 4, rel(e + 4, to));
            level.known.insert(e + 4);
        }
    }
    let mut header = vec![0u8; dim.header()];
    header[0..4].copy_from_slice(&(points.len() as u32).to_le_bytes());
    if dim == Dim::D2 {
        let tail = path.map(|p| p.header_tail.clone()).filter(|t| t.len() == 8).unwrap_or_else(|| vec![0, 0, 0, 0, 0x00, 0x40, 0x40, 0x40]);
        header[8..16].copy_from_slice(&tail);
    }
    let head = level.append_raw_block(&header);
    put_u32(&mut level.raw, head + 4, rel(head + 4, pts));
    level.known.insert(head + 4);
    put_u32(&mut level.raw, field, 1);
    put_u32(&mut level.raw, field + 4, rel(field + 4, head));
    level.known.insert(field + 4);
    level.finish()?;
    level.decoder()?.decode().map_err(|e| format!("the level does not decode after the walk path edit: {e}"))?;
    match read(&level.raw, rec, dim) {
        Some(back) if back.points.len() == points.len() => Ok(()),
        _ => Err(format!("walk path of 0x{rec:X} did not read back")),
    }
}

/// `{"op": "npc_path", "offset": "0x..", "path": NpcPath | null}` from a project file.
pub fn path_of(op: &crate::json::Py) -> Result<Option<NpcPath>, String> {
    match op.get("path") {
        None | Some(crate::json::Py::Null) => Ok(None),
        Some(p) => serde_json::from_str::<NpcPath>(&crate::json::dumps_compact(p, false)).map(Some).map_err(|e| format!("walk path: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level_file(dim: Dim) -> Option<(Vec<u8>, usize)> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        match dim {
            // b002_001a 0x90FC: a five-point loop round the square
            Dim::D3 => std::fs::read(root.join("game_data/packs/level3d/b002_001a/level3d.bxon")).ok().map(|r| (r, 0x90FC)),
            // b001_102c 0x162C: a four-point rectangle
            Dim::D2 => std::fs::read(root.join("game_data/packs/level2d/b001_102c/level2d.bxon")).ok().map(|r| (r, 0x162C)),
        }
    }

    #[test]
    fn retail_paths_read_and_rewrite() {
        for dim in [Dim::D3, Dim::D2] {
            let Some((raw, rec)) = level_file(dim) else { continue };
            let path = read(&raw, rec, dim).expect("retail path");
            assert!(path.points.len() >= 4);
            let mut level = Level::new(&raw).unwrap();
            let mut edited = path.clone();
            edited.points.push(PathPoint::new(dim, [3.0, 0.0, 4.0]));
            edited.points[0].wait = 2.5;
            write(&mut level, rec, Some(&edited), dim).unwrap();
            let back = read(&level.raw, rec, dim).unwrap();
            assert_eq!(back.points.len(), path.points.len() + 1);
            assert_eq!(back.points[0].wait, 2.5);
            assert_eq!(back.points[1].pos, path.points[1].pos);
            assert_eq!(back.points.last().unwrap().pos[0], 3.0);
            // removing it again
            write(&mut level, rec, None, dim).unwrap();
            assert!(read(&level.raw, rec, dim).is_none());
        }
    }
}

#[cfg(test)]
mod all_levels {
    use super::*;

    /// `cargo test --release -p dqxi_formats npc_path_all -- --ignored --nocapture`: every retail path reads, and a
    /// rewrite with one more point decodes and reads back (3D and 2D).
    #[test]
    #[ignore]
    fn npc_path_all() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game_data/packs");
        for (dim, pack, size) in [(Dim::D3, "level3d", 100usize), (Dim::D2, "level2d", 60)] {
            let (mut paths, mut levels) = (0, 0);
            for e in std::fs::read_dir(root.join(pack)).unwrap().flatten() {
                let Ok(raw) = std::fs::read(e.path().join(format!("{pack}.bxon"))) else { continue };
                let Ok(level) = Level::new(&raw) else { continue };
                let recs: Vec<usize> = level
                    .arrays
                    .iter()
                    .filter(|a| a.esize == size)
                    .flat_map(|a| (0..a.count).map(move |i| a.block + i * a.esize))
                    .filter(|&r| read(&raw, r, dim).is_some())
                    .collect();
                if recs.is_empty() {
                    continue;
                }
                levels += 1;
                let mut level = level;
                for r in recs {
                    let mut p = read(&raw, r, dim).unwrap();
                    p.points.push(PathPoint::new(dim, [1.0, 0.0, 1.0]));
                    write(&mut level, r, Some(&p), dim).unwrap_or_else(|err| panic!("{:?} 0x{r:X}: {err}", e.path()));
                    paths += 1;
                }
            }
            eprintln!("{pack}: {paths} paths in {levels} levels rewritten");
        }
    }
}

#[cfg(test)]
mod save_ops {
    use super::*;

    /// The project file's ops as the editor writes them, through the same functions Save to mod runs.
    #[test]
    fn project_ops_write_paths() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        if let Ok(raw) = std::fs::read(root.join("game_data/packs/level3d/b002_001a/level3d.bxon")) {
            // a new 3-point path on a character that has none (0x4C1C) and a removed one (0x90FC)
            let ops = crate::json::loads(
                r#"[{"op": "npc_path", "offset": "0x4C1C", "path": {"points": [{"pos": [1.5, 0.0, 37.0]}, {"pos": [4.0, 0.0, 37.0], "wait": 2.0}, {"pos": [4.0, 0.0, 40.0]}]}},
                    {"op": "npc_path", "offset": "0x90FC", "path": null}]"#,
            )
            .unwrap();
            let (out, _) = crate::level_records::apply_ops(&root, &raw, ops.as_list().unwrap()).unwrap();
            let p = read(&out, 0x4C1C, Dim::D3).unwrap();
            assert_eq!(p.points.len(), 3);
            assert_eq!(p.points[1].wait, 2.0);
            assert_eq!(p.points[2].pos, [4.0, 0.0, 40.0]);
            assert!(read(&out, 0x90FC, Dim::D3).is_none());
        }
        if let Ok(raw) = std::fs::read(root.join("game_data/packs/level2d/b002_001a/level2d.bxon")) {
            let section = crate::json::loads(
                r#"{"edits": [], "ops": [{"op": "npc_path", "offset": "0x2ecc", "path": {"points": [{"pos": [0, 0, 0]}, {"pos": [24, 0, 0], "dir": 2}]}}]}"#,
            )
            .unwrap();
            let (out, _) = crate::level_write::apply_level2d(&root, &raw, &section).unwrap();
            let p = read(&out, 0x2ECC, Dim::D2).unwrap();
            assert_eq!(p.points[1].pos[0], 24.0);
            assert_eq!(p.points[1].dir, 2);
            assert_eq!(p.header_tail, vec![0, 0, 0, 0, 0, 0x40, 0x40, 0x40]);
        }
    }
}
