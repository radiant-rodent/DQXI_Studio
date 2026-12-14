//! Interactive 3D Collision Editor for the Level Editor.
//!
//! Supports:
//! - Primitive presets (Box, Floor slab, Wall, Ramp/Wedge) placed at the camera target with optional snap
//! - Direct 3D viewport Move / Rotate / Scale gizmos for existing collision shapes, added primitives,
//!   and individual vertices or vertex groups
//! - Vertex / vertex-group selection via viewport click, Shift+click, box-select, or quick face buttons
//! - Coincident-vertex welding (toggleable) so shared corners move together cleanly
//! - Persistence to/from `editor_projects/<level>.json` (`collision`, `collision_meshes`)

use std::collections::BTreeMap;
use std::path::Path;

use eframe::egui;

use super::*;
use crate::data::collision::Layer;

/// A user-added collision primitive mesh (box, floor slab, wall, ramp, etc.).
#[derive(Clone, Debug, PartialEq)]
pub struct CollisionMesh {
    pub name: String,
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<[u16; 3]>,
    /// Surface attribute: `0` = wall, `688` = walkable floor.
    pub attribute: u16,
    /// Write to `_chit.rcb` (hero collision).
    pub hero: bool,
    /// Write to `_yhit.rcb` (monster symbol walls).
    pub monster: bool,
}

impl CollisionMesh {
    /// Solid axis-aligned box from `lo` to `hi` (8 vertices, 12 outward-wound triangles).
    pub fn from_box(lo: [f32; 3], hi: [f32; 3], name: impl Into<String>, attribute: u16) -> Self {
        let mut vertices = Vec::with_capacity(8);
        for x in [lo[0], hi[0]] {
            for y in [lo[1], hi[1]] {
                for z in [lo[2], hi[2]] {
                    vertices.push([x, y, z]);
                }
            }
        }
        // Same outward CCW winding as `tools/rcb_tool.py::add_box`.
        let triangles = vec![
            [0, 1, 2], [1, 3, 2],
            [4, 6, 5], [5, 6, 7],
            [0, 4, 1], [1, 4, 5],
            [2, 3, 6], [3, 7, 6],
            [0, 2, 4], [2, 6, 4],
            [1, 5, 3], [3, 5, 7],
        ];
        Self { name: name.into(), vertices, triangles, attribute, hero: true, monster: true }
    }

    pub fn box_preset(center: [f32; 3], idx: usize) -> Self {
        let lo = [center[0] - 1.0, center[1], center[2] - 1.0];
        let hi = [center[0] + 1.0, center[1] + 2.0, center[2] + 1.0];
        Self::from_box(lo, hi, format!("Box {}", idx + 1), 0)
    }

    pub fn floor_preset(center: [f32; 3], idx: usize) -> Self {
        let lo = [center[0] - 2.0, center[1] - 0.2, center[2] - 2.0];
        let hi = [center[0] + 2.0, center[1], center[2] + 2.0];
        Self::from_box(lo, hi, format!("Floor {}", idx + 1), 688)
    }

    pub fn wall_preset(center: [f32; 3], idx: usize) -> Self {
        let lo = [center[0] - 2.0, center[1], center[2] - 0.15];
        let hi = [center[0] + 2.0, center[1] + 3.0, center[2] + 0.15];
        Self::from_box(lo, hi, format!("Wall {}", idx + 1), 0)
    }

    /// 2m wide × 2m high × 4m long wedge ramp ascending toward -Z (6 vertices, 8 outward triangles).
    pub fn ramp_preset(center: [f32; 3], idx: usize) -> Self {
        let x0 = center[0] - 1.0;
        let x1 = center[0] + 1.0;
        let y0 = center[1];
        let y1 = center[1] + 2.0;
        let z0 = center[2] - 2.0; // high end
        let z1 = center[2] + 2.0; // low end
        // 0: (-x, y0, z0) back-left bottom
        // 1: (+x, y0, z0) back-right bottom
        // 2: (-x, y1, z0) back-left top
        // 3: (+x, y1, z0) back-right top
        // 4: (-x, y0, z1) front-left bottom
        // 5: (+x, y0, z1) front-right bottom
        let vertices = vec![
            [x0, y0, z0],
            [x1, y0, z0],
            [x0, y1, z0],
            [x1, y1, z0],
            [x0, y0, z1],
            [x1, y0, z1],
        ];
        // Outward CCW normals:
        // slope (+Y, +Z): (2,4,5), (2,5,3)
        // back (-Z):      (0,2,3), (0,3,1)
        // bottom (-Y):    (0,1,5), (0,5,4)
        // left (-X):      (0,4,2)
        // right (+X):     (1,3,5)
        let triangles = vec![
            [2, 4, 5], [2, 5, 3],
            [0, 2, 3], [0, 3, 1],
            [0, 1, 5], [0, 5, 4],
            [0, 4, 2],
            [1, 3, 5],
        ];
        Self { name: format!("Ramp {}", idx + 1), vertices, triangles, attribute: 688, hero: true, monster: true }
    }

    pub fn flip_normals(&mut self) {
        for tri in &mut self.triangles {
            tri.swap(1, 2);
        }
    }

    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        for v in &self.vertices {
            for a in 0..3 {
                lo[a] = lo[a].min(v[a]);
                hi[a] = hi[a].max(v[a]);
            }
        }
        if self.vertices.is_empty() {
            ([0.0; 3], [0.0; 3])
        } else {
            (lo, hi)
        }
    }
}

/// Which collision element is currently selected in the editor.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CollisionPick {
    /// Existing shape from `_chit.rcb` / `_yhit.rcb` (index into `EditorPanel::collision`).
    Shape(usize),
    /// User-added primitive mesh (index into `EditorPanel::collision_meshes`).
    Added(usize),
}

/// Active 3D viewport gizmo drag on a collision shape, added mesh, or vertex group.
#[derive(Clone)]
pub struct CollisionGizmoDrag {
    pub pick: CollisionPick,
    /// Selected vertex indices; empty means transform the whole shape/mesh.
    pub verts: Vec<usize>,
    pub tool: Tool,
    pub axis: usize,
    pub pivot: [f32; 3],
    pub pointer: egui::Pos2,
    /// Accumulated screen-space drag vector (keeps growing via raw mouse motion even when clamped at screen edge).
    pub accum: egui::Vec2,
    /// Starting world positions of all affected vertices `(vertex_idx, world_pos)`.
    pub start_verts: Vec<(usize, [f32; 3])>,
    /// Starting whole-shape move offset (used when moving an entire `Shape`).
    pub start_move: [f32; 3],
}

/// Undo snapshot for collision edits.
pub type CollisionSnapshot = (
    Vec<[f32; 3]>,
    Vec<bool>,
    Vec<BTreeMap<usize, [f32; 3]>>,
    Vec<CollisionMesh>,
);

pub fn snapshot(p: &EditorPanel) -> CollisionSnapshot {
    (
        p.collision_moves.clone(),
        p.collision_dropped.clone(),
        p.collision_vertex_deltas.clone(),
        p.collision_meshes.clone(),
    )
}

pub fn restore_snapshot(p: &mut EditorPanel, snap: CollisionSnapshot) {
    p.collision_moves = snap.0;
    p.collision_dropped = snap.1;
    p.collision_vertex_deltas = snap.2;
    p.collision_meshes = snap.3;
    p.collision_verts.clear();
    if let Some(CollisionPick::Added(mi)) = p.collision_pick
        && mi >= p.collision_meshes.len()
    {
        p.collision_pick = None;
    }
    p.dirty = true;
}

pub fn push_undo(p: &mut EditorPanel) {
    let before = snapshot(p);
    p.collision_undo.push(before);
    if p.collision_undo.len() > 100 {
        p.collision_undo.remove(0);
    }
}

pub fn undo(p: &mut EditorPanel) -> bool {
    if let Some(prev) = p.collision_undo.pop() {
        restore_snapshot(p, prev);
        true
    } else {
        false
    }
}

/// Set the active collision selection, keeping legacy `collision_sel` synced and clearing scene object selection.
pub fn select_pick(p: &mut EditorPanel, pick: Option<CollisionPick>) {
    if p.collision_pick != pick {
        p.collision_verts.clear();
    }
    p.collision_pick = pick;
    p.collision_sel = match pick {
        Some(CollisionPick::Shape(si)) => Some(si),
        _ => None,
    };
    if pick.is_some() {
        p.selected_object = None;
        p.multi.clear();
        p.show_collision = true;
    }
}

/// Effective world position of vertex `vi` on `pick`.
pub fn effective_vertex(p: &EditorPanel, pick: CollisionPick, vi: usize) -> Option<[f32; 3]> {
    match pick {
        CollisionPick::Shape(si) => {
            let base = *p.collision.get(si)?.vertices.get(vi)?;
            let mv = p.collision_moves.get(si).copied().unwrap_or([0.0; 3]);
            let vd = p.collision_vertex_deltas.get(si).and_then(|m| m.get(&vi)).copied().unwrap_or([0.0; 3]);
            Some([base[0] + mv[0] + vd[0], base[1] + mv[1] + vd[1], base[2] + mv[2] + vd[2]])
        }
        CollisionPick::Added(mi) => p.collision_meshes.get(mi)?.vertices.get(vi).copied(),
    }
}

pub fn vertex_count(p: &EditorPanel, pick: CollisionPick) -> usize {
    match pick {
        CollisionPick::Shape(si) => p.collision.get(si).map(|s| s.vertices.len()).unwrap_or(0),
        CollisionPick::Added(mi) => p.collision_meshes.get(mi).map(|m| m.vertices.len()).unwrap_or(0),
    }
}

/// Set vertex `vi` of `pick` to world position `world_pos`.
pub fn set_vertex_world(p: &mut EditorPanel, pick: CollisionPick, vi: usize, world_pos: [f32; 3]) {
    match pick {
        CollisionPick::Shape(si) => {
            let Some(base) = p.collision.get(si).and_then(|s| s.vertices.get(vi)).copied() else { return };
            let mv = p.collision_moves.get(si).copied().unwrap_or([0.0; 3]);
            let delta = [
                world_pos[0] - base[0] - mv[0],
                world_pos[1] - base[1] - mv[1],
                world_pos[2] - base[2] - mv[2],
            ];
            if p.collision_vertex_deltas.len() <= si {
                p.collision_vertex_deltas.resize_with(si + 1, BTreeMap::new);
            }
            if delta.iter().all(|v| v.abs() < 1e-6) {
                p.collision_vertex_deltas[si].remove(&vi);
            } else {
                p.collision_vertex_deltas[si].insert(vi, delta);
            }
            p.dirty = true;
        }
        CollisionPick::Added(mi) => {
            if let Some(v) = p.collision_meshes.get_mut(mi).and_then(|m| m.vertices.get_mut(vi)) {
                *v = world_pos;
                p.dirty = true;
            }
        }
    }
}

/// All vertex indices on `pick` sharing the same world position (within 1mm) as `vi`.
pub fn coincident_verts(p: &EditorPanel, pick: CollisionPick, vi: usize) -> Vec<usize> {
    let Some(target) = effective_vertex(p, pick, vi) else { return Vec::new() };
    let n = vertex_count(p, pick);
    let mut out = Vec::new();
    for k in 0..n {
        if let Some(pos) = effective_vertex(p, pick, k) {
            let d2 = (pos[0] - target[0]).powi(2) + (pos[1] - target[1]).powi(2) + (pos[2] - target[2]).powi(2);
            if d2 < 1e-6 {
                out.push(k);
            }
        }
    }
    out
}

/// Centroid of the currently selected vertex group (if any), else bounding-box center of the picked shape/mesh.
pub fn active_pivot(p: &EditorPanel) -> Option<[f32; 3]> {
    let pick = p.collision_pick?;
    let indices: Vec<usize> = if !p.collision_verts.is_empty() {
        p.collision_verts.clone()
    } else {
        (0..vertex_count(p, pick)).collect()
    };
    if indices.is_empty() {
        return None;
    }
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    let mut any = false;
    for vi in indices {
        if let Some(v) = effective_vertex(p, pick, vi) {
            any = true;
            for a in 0..3 {
                lo[a] = lo[a].min(v[a]);
                hi[a] = hi[a].max(v[a]);
            }
        }
    }
    if !any {
        return None;
    }
    Some([(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (lo[2] + hi[2]) * 0.5])
}

/// Center the camera on the currently selected vertex, vertex group, or collision shape/mesh
/// so LMB-drag orbits smoothly around it.
pub fn focus_selection(p: &mut EditorPanel) -> bool {
    let Some(pick) = p.collision_pick else { return false };
    let indices: Vec<usize> = if !p.collision_verts.is_empty() {
        p.collision_verts.clone()
    } else {
        (0..vertex_count(p, pick)).collect()
    };
    if indices.is_empty() {
        return false;
    }
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    let mut any = false;
    for vi in indices {
        if let Some(v) = effective_vertex(p, pick, vi) {
            any = true;
            for a in 0..3 {
                lo[a] = lo[a].min(v[a]);
                hi[a] = hi[a].max(v[a]);
            }
        }
    }
    if !any {
        return false;
    }
    let cx = (lo[0] + hi[0]) * 0.5;
    let cy = (lo[1] + hi[1]) * 0.5;
    let cz = (lo[2] + hi[2]) * 0.5;
    let rx = (hi[0] - lo[0]) * 0.5;
    let ry = (hi[1] - lo[1]) * 0.5;
    let rz = (hi[2] - lo[2]) * 0.5;
    let radius = (rx * rx + ry * ry + rz * rz).sqrt();
    p.camera.target = Vec3::new(cx, cy, cz);
    if radius < 0.05 {
        // Single vertex or welded corner: bring camera in close so orbiting around it feels crisp.
        p.camera.distance = p.camera.distance.clamp(1.5, 4.0).min(3.5);
        p.status = format!("Focused vertex ({cx:.2}, {cy:.2}, {cz:.2})");
    } else {
        p.camera.distance = (radius * 2.8).clamp(3.0, 24.0);
        p.status = "Focused collision selection".into();
    }
    true
}

/// Whether retail shape `si` is currently visible according to the per-layer toggles.
pub fn shape_visible(p: &EditorPanel, si: usize) -> bool {
    let Some(shape) = p.collision.get(si) else { return false };
    if p.collision_dropped.get(si).copied().unwrap_or(false) {
        return false;
    }
    if p.collision_pick == Some(CollisionPick::Shape(si)) {
        return true;
    }
    match shape.layer {
        Layer::Monster => p.show_monster_walls,
        Layer::Hero => {
            if shape.attribute == 0 {
                p.show_coll_walls
            } else {
                p.show_coll_floors
            }
        }
    }
}

/// Effective gizmo tool for collision editing: whenever a collision shape or added primitive
/// is selected in Select mode (`1`), automatically show the Move gizmo so you can move it immediately.
pub fn active_gizmo_tool(p: &EditorPanel) -> Tool {
    if p.tool == Tool::Select && p.collision_pick.is_some() {
        Tool::Move
    } else {
        p.tool
    }
}

/// Promote a retail collision shape into an editable `CollisionMesh` (baking its current move & vertex deltas
/// and marking the original shape dropped) so vertices/triangles can be added or deleted cleanly on export.
fn promote_shape_to_mesh(p: &mut EditorPanel, si: usize) -> Option<usize> {
    let s = p.collision.get(si)?;
    let mv = p.collision_moves.get(si).copied().unwrap_or([0.0; 3]);
    let deltas = p.collision_vertex_deltas.get(si);
    let vertices: Vec<[f32; 3]> = s
        .vertices
        .iter()
        .enumerate()
        .map(|(vi, &v)| {
            let d = deltas.and_then(|m| m.get(&vi)).copied().unwrap_or([0.0; 3]);
            [v[0] + mv[0] + d[0], v[1] + mv[1] + d[1], v[2] + mv[2] + d[2]]
        })
        .collect();
    let triangles: Vec<[u16; 3]> = s
        .triangles
        .iter()
        .filter_map(|&[a, b, c]| {
            if (a as usize) < vertices.len() && (b as usize) < vertices.len() && (c as usize) < vertices.len() {
                Some([a, b, c])
            } else {
                None
            }
        })
        .collect();
    let name = if s.name.is_empty() {
        format!("Shape {}", s.index)
    } else {
        s.name.clone()
    };
    let (hero, monster) = match s.layer {
        Layer::Hero => (true, false),
        Layer::Monster => (false, true),
    };
    if let Some(slot) = p.collision_dropped.get_mut(si) {
        *slot = true;
    }
    let mi = p.collision_meshes.len();
    p.collision_meshes.push(CollisionMesh {
        name,
        vertices,
        triangles,
        attribute: s.attribute,
        hero,
        monster,
    });
    p.collision_pick = Some(CollisionPick::Added(mi));
    p.collision_sel = None;
    Some(mi)
}

/// Add a new vertex to the selected collision shape/mesh (subdividing the selected edge, splitting the selected
/// triangle, or subdividing the longest edge incident to the selected vertex) and select the new vertex.
pub fn add_vertex_to_selected(p: &mut EditorPanel) -> bool {
    let Some(pick) = p.collision_pick else { return false };
    push_undo(p);
    let mi = match pick {
        CollisionPick::Added(mi) => mi,
        CollisionPick::Shape(si) => {
            let Some(new_mi) = promote_shape_to_mesh(p, si) else { return false };
            new_mi
        }
    };
    let Some(m) = p.collision_meshes.get_mut(mi) else { return false };
    if m.triangles.is_empty() || m.vertices.len() >= u16::MAX as usize - 1 {
        return false;
    }

    let sel: Vec<usize> = p.collision_verts.iter().copied().filter(|&v| v < m.vertices.len()).collect();

    // Helper: subdivide edge (e0, e1) across every triangle sharing that edge (preserving outward winding).
    let subdivide_edge = |m: &mut CollisionMesh, e0: u16, e1: u16| -> usize {
        let a = m.vertices[e0 as usize];
        let b = m.vertices[e1 as usize];
        let mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5, (a[2] + b[2]) * 0.5];
        let nv = m.vertices.len() as u16;
        m.vertices.push(mid);
        let mut new_tris = Vec::with_capacity(m.triangles.len() + 4);
        for &[t0, t1, t2] in &m.triangles {
            if (t0 == e0 && t1 == e1) || (t0 == e1 && t1 == e0) {
                new_tris.push([t0, nv, t2]);
                new_tris.push([nv, t1, t2]);
            } else if (t1 == e0 && t2 == e1) || (t1 == e1 && t2 == e0) {
                new_tris.push([t0, t1, nv]);
                new_tris.push([t0, nv, t2]);
            } else if (t2 == e0 && t0 == e1) || (t2 == e1 && t0 == e0) {
                new_tris.push([t0, t1, nv]);
                new_tris.push([nv, t1, t2]);
            } else {
                new_tris.push([t0, t1, t2]);
            }
        }
        m.triangles = new_tris;
        nv as usize
    };

    let dist2 = |u: [f32; 3], v: [f32; 3]| (u[0] - v[0]).powi(2) + (u[1] - v[1]).powi(2) + (u[2] - v[2]).powi(2);

    // 1. If 2+ vertices are selected and two of them share an edge, subdivide that edge
    let mut shared_edge: Option<(u16, u16)> = None;
    if sel.len() == 2 {
        let (u, v) = (sel[0] as u16, sel[1] as u16);
        let shares = m.triangles.iter().any(|&[a, b, c]| {
            (a == u || b == u || c == u) && (a == v || b == v || c == v)
        });
        if shares {
            shared_edge = Some((u, v));
        }
    }

    let new_vi = if let Some((e0, e1)) = shared_edge {
        subdivide_edge(m, e0, e1)
    } else if sel.len() >= 3 {
        // 2. If 3+ vertices are selected, split the first triangle covered by the selection at its centroid
        if let Some(ti) = m.triangles.iter().position(|&[a, b, c]| {
            sel.contains(&(a as usize)) && sel.contains(&(b as usize)) && sel.contains(&(c as usize))
        }) {
            let [a, b, c] = m.triangles.remove(ti);
            let (va, vb, vc) = (m.vertices[a as usize], m.vertices[b as usize], m.vertices[c as usize]);
            let ctr = [(va[0] + vb[0] + vc[0]) / 3.0, (va[1] + vb[1] + vc[1]) / 3.0, (va[2] + vb[2] + vc[2]) / 3.0];
            let nv = m.vertices.len() as u16;
            m.vertices.push(ctr);
            m.triangles.push([a, b, nv]);
            m.triangles.push([b, c, nv]);
            m.triangles.push([c, a, nv]);
            nv as usize
        } else {
            // Fallback: subdivide longest edge incident to sel[0]
            let v0 = sel[0] as u16;
            let mut best: Option<(u16, f32)> = None;
            for &[a, b, c] in &m.triangles {
                for &(x, y) in &[(a, b), (b, c), (c, a)] {
                    let other = if x == v0 { Some(y) } else if y == v0 { Some(x) } else { None };
                    if let Some(o) = other {
                        let d = dist2(m.vertices[v0 as usize], m.vertices[o as usize]);
                        if best.is_none_or(|(_, bd)| d > bd) {
                            best = Some((o, d));
                        }
                    }
                }
            }
            if let Some((other, _)) = best {
                subdivide_edge(m, v0, other)
            } else {
                return false;
            }
        }
    } else if let Some(&v0_usize) = sel.first() {
        // 3. Single vertex selected: subdivide the longest edge connected to it
        let v0 = v0_usize as u16;
        let mut best: Option<(u16, f32)> = None;
        for &[a, b, c] in &m.triangles {
            for &(x, y) in &[(a, b), (b, c), (c, a)] {
                let other = if x == v0 { Some(y) } else if y == v0 { Some(x) } else { None };
                if let Some(o) = other {
                    let d = dist2(m.vertices[v0 as usize], m.vertices[o as usize]);
                    if best.is_none_or(|(_, bd)| d > bd) {
                        best = Some((o, d));
                    }
                }
            }
        }
        if let Some((other, _)) = best {
            subdivide_edge(m, v0, other)
        } else {
            return false;
        }
    } else {
        // 4. No vertex selected: split the largest triangle at its centroid
        let mut best_ti = 0usize;
        let mut best_area2 = -1.0f32;
        for (ti, &[a, b, c]) in m.triangles.iter().enumerate() {
            let (va, vb, vc) = (m.vertices[a as usize], m.vertices[b as usize], m.vertices[c as usize]);
            let e1 = Vec3::new(vb[0] - va[0], vb[1] - va[1], vb[2] - va[2]);
            let e2 = Vec3::new(vc[0] - va[0], vc[1] - va[1], vc[2] - va[2]);
            let cr = e1.cross(e2);
            let a2 = cr.x * cr.x + cr.y * cr.y + cr.z * cr.z;
            if a2 > best_area2 {
                best_area2 = a2;
                best_ti = ti;
            }
        }
        let [a, b, c] = m.triangles.remove(best_ti);
        let (va, vb, vc) = (m.vertices[a as usize], m.vertices[b as usize], m.vertices[c as usize]);
        let ctr = [(va[0] + vb[0] + vc[0]) / 3.0, (va[1] + vb[1] + vc[1]) / 3.0, (va[2] + vb[2] + vc[2]) / 3.0];
        let nv = m.vertices.len() as u16;
        m.vertices.push(ctr);
        m.triangles.push([a, b, nv]);
        m.triangles.push([b, c, nv]);
        m.triangles.push([c, a, nv]);
        nv as usize
    };

    p.collision_verts = vec![new_vi];
    p.dirty = true;
    p.status = format!("Added vertex #{new_vi} to {}", p.collision_meshes[mi].name);
    true
}

/// Delete the currently selected vertex(es) and any triangles referencing them from the picked collision shape/mesh.
pub fn delete_selected_vertices(p: &mut EditorPanel) -> bool {
    let Some(pick) = p.collision_pick else { return false };
    if p.collision_verts.is_empty() {
        return false;
    }
    // Validate that at least 1 triangle remains before mutating
    let to_remove: std::collections::HashSet<usize> = p.collision_verts.iter().copied().collect();
    let remaining_tris = match pick {
        CollisionPick::Added(mi) => p
            .collision_meshes
            .get(mi)
            .map(|m| {
                m.triangles
                    .iter()
                    .filter(|&&[a, b, c]| {
                        !to_remove.contains(&(a as usize))
                            && !to_remove.contains(&(b as usize))
                            && !to_remove.contains(&(c as usize))
                    })
                    .count()
            })
            .unwrap_or(0),
        CollisionPick::Shape(si) => p
            .collision
            .get(si)
            .map(|s| {
                s.triangles
                    .iter()
                    .filter(|&&[a, b, c]| {
                        !to_remove.contains(&(a as usize))
                            && !to_remove.contains(&(b as usize))
                            && !to_remove.contains(&(c as usize))
                    })
                    .count()
            })
            .unwrap_or(0),
    };
    if remaining_tris == 0 {
        p.status = "Cannot delete: a collision shape needs at least 1 remaining triangle.".into();
        return false;
    }

    push_undo(p);
    let mi = match pick {
        CollisionPick::Added(mi) => mi,
        CollisionPick::Shape(si) => {
            let Some(new_mi) = promote_shape_to_mesh(p, si) else { return false };
            new_mi
        }
    };
    let Some(m) = p.collision_meshes.get_mut(mi) else { return false };
    let mut remap: Vec<Option<u16>> = vec![None; m.vertices.len()];
    let mut new_verts = Vec::with_capacity(m.vertices.len());
    for (old_i, v) in m.vertices.iter().enumerate() {
        if !to_remove.contains(&old_i) {
            remap[old_i] = Some(new_verts.len() as u16);
            new_verts.push(*v);
        }
    }
    let mut new_tris = Vec::with_capacity(m.triangles.len());
    for &[a, b, c] in &m.triangles {
        if let (Some(na), Some(nb), Some(nc)) = (
            remap.get(a as usize).copied().flatten(),
            remap.get(b as usize).copied().flatten(),
            remap.get(c as usize).copied().flatten(),
        ) {
            new_tris.push([na, nb, nc]);
        }
    }
    let removed_count = m.vertices.len() - new_verts.len();
    m.vertices = new_verts;
    m.triangles = new_tris;
    p.collision_verts.clear();
    p.dirty = true;
    p.status = format!("Deleted {removed_count} vertex(es) from {}", m.name);
    true
}

/// Select all vertices on the min or max side of `axis` (0=X, 1=Y, 2=Z) of the currently picked shape/mesh.
pub fn select_face_verts(p: &mut EditorPanel, axis: usize, max_side: bool) {
    let Some(pick) = p.collision_pick else { return };
    let n = vertex_count(p, pick);
    if n == 0 {
        return;
    }
    let mut extreme = if max_side { f32::MIN } else { f32::MAX };
    let mut verts = Vec::with_capacity(n);
    for vi in 0..n {
        if let Some(v) = effective_vertex(p, pick, vi) {
            extreme = if max_side { extreme.max(v[axis]) } else { extreme.min(v[axis]) };
            verts.push((vi, v[axis]));
        }
    }
    let tol = 0.05;
    p.collision_verts = verts
        .into_iter()
        .filter(|(_, val)| (*val - extreme).abs() <= tol)
        .map(|(vi, _)| vi)
        .collect();
}

/// Count how many collision edits differ from the retail file: `(shape_edits, added_meshes)`.
pub fn edit_counts(p: &EditorPanel) -> (usize, usize) {
    let shape_edits = (0..p.collision.len())
        .filter(|&i| {
            p.collision_dropped.get(i).copied().unwrap_or(false)
                || p.collision_moves.get(i).is_some_and(|d| d.iter().any(|v| v.abs() > 1e-6))
                || p.collision_vertex_deltas.get(i).is_some_and(|m| !m.is_empty())
        })
        .count();
    (shape_edits, p.collision_meshes.len())
}

/// Raycast downward from `(x, y + 0.5, z)` onto existing walkable hero floor triangles (excluding `skip_pick`)
/// and return the highest floor Y at or below `y + 2.0`.
pub fn floor_y_below(p: &EditorPanel, x: f32, y: f32, z: f32, skip_pick: Option<CollisionPick>) -> Option<f32> {
    let mut best: Option<f32> = None;
    let mut test_tri = |v0: [f32; 3], v1: [f32; 3], v2: [f32; 3]| {
        let n = crate::data::collision::normal(v0, v1, v2);
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len < 1e-6 || (n[1] / len) < 0.5 {
            return; // not an upward-facing floor/slope
        }
        // 2D barycentric test in XZ
        let (ax, az) = (v0[0], v0[2]);
        let (bx, bz) = (v1[0], v1[2]);
        let (cx, cz) = (v2[0], v2[2]);
        let denom = (bz - cz) * (ax - cx) + (cx - bx) * (az - cz);
        if denom.abs() < 1e-6 {
            return;
        }
        let w0 = ((bz - cz) * (x - cx) + (cx - bx) * (z - cz)) / denom;
        let w1 = ((cz - az) * (x - cx) + (ax - cx) * (z - cz)) / denom;
        let w2 = 1.0 - w0 - w1;
        if w0 >= -1e-4 && w1 >= -1e-4 && w2 >= -1e-4 {
            let hy = w0 * v0[1] + w1 * v1[1] + w2 * v2[1];
            if hy <= y + 2.0 && best.is_none_or(|b| hy > b) {
                best = Some(hy);
            }
        }
    };
    for (si, s) in p.collision.iter().enumerate() {
        if s.layer != Layer::Hero || p.collision_dropped.get(si).copied().unwrap_or(false) {
            continue;
        }
        let pick = CollisionPick::Shape(si);
        if skip_pick == Some(pick) {
            continue;
        }
        for t in &s.triangles {
            if let (Some(v0), Some(v1), Some(v2)) = (
                effective_vertex(p, pick, t[0] as usize),
                effective_vertex(p, pick, t[1] as usize),
                effective_vertex(p, pick, t[2] as usize),
            ) {
                test_tri(v0, v1, v2);
            }
        }
    }
    for (mi, m) in p.collision_meshes.iter().enumerate() {
        if !m.hero || skip_pick == Some(CollisionPick::Added(mi)) {
            continue;
        }
        for t in &m.triangles {
            if let (Some(&v0), Some(&v1), Some(&v2)) = (
                m.vertices.get(t[0] as usize),
                m.vertices.get(t[1] as usize),
                m.vertices.get(t[2] as usize),
            ) {
                test_tri(v0, v1, v2);
            }
        }
    }
    best
}

/// Drop the currently selected collision shape or added mesh so its lowest vertex rests on the floor below it.
pub fn snap_selected_to_floor(p: &mut EditorPanel) -> bool {
    let Some(pick) = p.collision_pick else { return false };
    let n = vertex_count(p, pick);
    if n == 0 {
        return false;
    }
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for vi in 0..n {
        if let Some(v) = effective_vertex(p, pick, vi) {
            for a in 0..3 {
                lo[a] = lo[a].min(v[a]);
                hi[a] = hi[a].max(v[a]);
            }
        }
    }
    let cx = (lo[0] + hi[0]) * 0.5;
    let cz = (lo[2] + hi[2]) * 0.5;
    let Some(fy) = floor_y_below(p, cx, hi[1], cz, Some(pick)) else {
        p.status = "No walkable floor found below selection".into();
        return false;
    };
    let dy = fy - lo[1];
    if dy.abs() < 1e-5 {
        return false;
    }
    push_undo(p);
    match pick {
        CollisionPick::Shape(si) => {
            if let Some(slot) = p.collision_moves.get_mut(si) {
                slot[1] += dy;
            }
        }
        CollisionPick::Added(mi) => {
            if let Some(m) = p.collision_meshes.get_mut(mi) {
                for v in &mut m.vertices {
                    v[1] += dy;
                }
            }
        }
    }
    p.dirty = true;
    p.status = format!("Snapped bottom to floor (y = {fy:.2})");
    true
}

/// Place a preset primitive at the camera target (snapped to `snap_step` if Snap is enabled) and select it.
pub fn add_preset(p: &mut EditorPanel, kind: &str) {
    push_undo(p);
    let mut c = [p.camera.target.x, p.camera.target.y, p.camera.target.z];
    if let Some(fy) = floor_y_below(p, c[0], c[1] + 2.0, c[2], None) {
        c[1] = fy;
    }
    if p.snap {
        let step = p.snap_step.max(0.001);
        for v in &mut c {
            *v = (*v / step).round() * step;
        }
    }
    let idx = p.collision_meshes.len();
    let mesh = match kind {
        "floor" => CollisionMesh::floor_preset(c, idx),
        "wall" => CollisionMesh::wall_preset(c, idx),
        "ramp" => CollisionMesh::ramp_preset(c, idx),
        _ => CollisionMesh::box_preset(c, idx),
    };
    let name = mesh.name.clone();
    p.collision_meshes.push(mesh);
    select_pick(p, Some(CollisionPick::Added(idx)));
    if p.tool == Tool::Select {
        p.tool = Tool::Move;
    }
    p.dirty = true;
    p.status = format!("Added collision {name}");
}

/// Duplicate the currently selected added collision mesh (offset +1m on X) or do nothing for retail shapes.
pub fn duplicate_selected(p: &mut EditorPanel) -> bool {
    let Some(CollisionPick::Added(mi)) = p.collision_pick else { return false };
    let Some(mut copy) = p.collision_meshes.get(mi).cloned() else { return false };
    push_undo(p);
    copy.name = format!("{} copy", copy.name);
    for v in &mut copy.vertices {
        v[0] += 1.0;
    }
    let next = p.collision_meshes.len();
    p.collision_meshes.push(copy);
    select_pick(p, Some(CollisionPick::Added(next)));
    p.dirty = true;
    true
}

/// Delete the selected added mesh, or toggle drop/restore on the selected retail shape.
pub fn delete_selected(p: &mut EditorPanel) -> bool {
    let Some(pick) = p.collision_pick else { return false };
    match pick {
        CollisionPick::Added(mi) if mi < p.collision_meshes.len() => {
            push_undo(p);
            p.collision_meshes.remove(mi);
            select_pick(p, None);
            p.dirty = true;
            true
        }
        CollisionPick::Shape(si) if si < p.collision_dropped.len() => {
            push_undo(p);
            p.collision_dropped[si] = !p.collision_dropped[si];
            p.dirty = true;
            true
        }
        _ => false,
    }
}

/// Hit-test the collision gizmo at `active_pivot(p)` when no scene object is selected.
/// In Move mode, also hit-tests the center orb (axis `4`) to free-move the entire shape/primitive or vertex group!
pub fn gizmo_hit(p: &EditorPanel, camera: &Camera, rect: egui::Rect, ptr: egui::Pos2) -> Option<usize> {
    if !p.show_collision || p.selected_object.is_some() {
        return None;
    }
    let pivot = active_pivot(p)?;
    let c = Vec3::new(pivot[0], pivot[1], pivot[2]);
    let tool = active_gizmo_tool(p);
    if tool == Tool::Move && rect.width() > 1.0 {
        let mvp = camera.mvp(rect.width() / rect.height());
        if let Some(origin) = project(mvp, c, rect)
            && ptr.distance(origin) <= 10.0
        {
            return Some(4); // free camera-plane move of whole object or selected vertex group
        }
    }
    super::gizmo_hit_at(tool, c, true, &[0, 1, 2], camera, rect, ptr)
}

/// Start dragging a collision gizmo handle.
pub fn begin_gizmo_drag(p: &mut EditorPanel, axis: usize, pointer: egui::Pos2) -> bool {
    let Some(pick) = p.collision_pick else { return false };
    let Some(pivot) = active_pivot(p) else { return false };
    let tool = active_gizmo_tool(p);
    push_undo(p);
    let verts = p.collision_verts.clone();
    let affected: Vec<usize> = if !verts.is_empty() {
        verts.clone()
    } else {
        (0..vertex_count(p, pick)).collect()
    };
    let start_verts: Vec<(usize, [f32; 3])> = affected
        .into_iter()
        .filter_map(|vi| effective_vertex(p, pick, vi).map(|pos| (vi, pos)))
        .collect();
    let start_move = match pick {
        CollisionPick::Shape(si) => p.collision_moves.get(si).copied().unwrap_or([0.0; 3]),
        CollisionPick::Added(_) => [0.0; 3],
    };
    p.collision_gizmo = Some(CollisionGizmoDrag {
        pick,
        verts,
        tool,
        axis,
        pivot,
        pointer,
        accum: egui::Vec2::ZERO,
        start_verts,
        start_move,
    });
    true
}

/// Start a free-plane drag directly on a hovered collision vertex (or its selected vertex group).
pub fn begin_vertex_drag(p: &mut EditorPanel, vi: usize, pointer: egui::Pos2) -> bool {
    let Some(pick) = p.collision_pick else { return false };
    if !p.collision_verts.contains(&vi) {
        p.collision_verts = if p.collision_weld { coincident_verts(p, pick, vi) } else { vec![vi] };
    }
    let Some(pivot) = active_pivot(p) else { return false };
    push_undo(p);
    let verts = p.collision_verts.clone();
    let start_verts: Vec<(usize, [f32; 3])> = verts
        .iter()
        .filter_map(|&k| effective_vertex(p, pick, k).map(|pos| (k, pos)))
        .collect();
    let start_move = match pick {
        CollisionPick::Shape(si) => p.collision_moves.get(si).copied().unwrap_or([0.0; 3]),
        CollisionPick::Added(_) => [0.0; 3],
    };
    p.collision_gizmo = Some(CollisionGizmoDrag {
        pick,
        verts,
        tool: Tool::Move,
        axis: 4, // free camera-plane drag
        pivot,
        pointer,
        accum: egui::Vec2::ZERO,
        start_verts,
        start_move,
    });
    true
}

/// Update an active collision gizmo drag (axis 0..=2 = axis arrow, 3 = uniform scale, 4 = free camera-plane drag).
/// Accumulates delta with raw hardware mouse motion fallback so dragging continues infinitely past screen edges.
pub fn update_gizmo_drag(p: &mut EditorPanel, camera: &Camera, rect: egui::Rect, ptr: egui::Pos2, frame_delta: egui::Vec2) {
    if rect.width() <= 1.0 {
        return;
    }
    if let Some(g) = p.collision_gizmo.as_mut() {
        g.accum += frame_delta;
    }
    let Some(g) = p.collision_gizmo.clone() else { return };
    let sd = g.accum;
    let snap = p.snap;
    let step = p.snap_step.max(0.001);
    let snap_v = |v: f32| if snap { (v / step).round() * step } else { v };

    if g.axis == 4 {
        // Free camera-plane drag: keeps the dragged whole shape/primitive or vertex(es) pixel-locked under the cursor.
        let eye = camera.eye();
        let fwd = camera.target.sub(eye).normalized();
        let right = fwd.cross(Vec3::new(0.0, 1.0, 0.0)).normalized();
        let up = right.cross(fwd).normalized();
        let depth = Vec3::new(g.pivot[0], g.pivot[1], g.pivot[2]).sub(eye).dot(fwd).max(0.1);
        let units_per_px = (2.0 * depth * (camera.fov.to_radians() * 0.5).tan()) / rect.height().max(1.0);
        let d = right.scale(sd.x * units_per_px).add(up.scale(-sd.y * units_per_px));
        let delta = [snap_v(d.x), snap_v(d.y), snap_v(d.z)];
        if g.verts.is_empty() && matches!(g.pick, CollisionPick::Shape(_)) {
            if let CollisionPick::Shape(si) = g.pick
                && let Some(slot) = p.collision_moves.get_mut(si)
            {
                *slot = [g.start_move[0] + delta[0], g.start_move[1] + delta[1], g.start_move[2] + delta[2]];
                p.dirty = true;
            }
        } else {
            for &(vi, start_pos) in &g.start_verts {
                set_vertex_world(
                    p,
                    g.pick,
                    vi,
                    [start_pos[0] + delta[0], start_pos[1] + delta[1], start_pos[2] + delta[2]],
                );
            }
        }
        return;
    }

    let mvp = camera.mvp(rect.width() / rect.height());
    let c = Vec3::new(g.pivot[0], g.pivot[1], g.pivot[2]);
    let Some(o) = project(mvp, c, rect) else { return };
    let len = gizmo_length(camera);

    match g.tool {
        Tool::Move => {
            let Some(tip) = project(mvp, c.add(AXES[g.axis].scale(len)), rect) else { return };
            let screen_axis = tip - o;
            let px = screen_axis.length_sq();
            if px <= 1.0 {
                return;
            }
            let raw = sd.dot(screen_axis) / px * len;
            let delta_a = snap_v(raw);
            if g.verts.is_empty() && matches!(g.pick, CollisionPick::Shape(_)) {
                if let CollisionPick::Shape(si) = g.pick
                    && let Some(slot) = p.collision_moves.get_mut(si)
                {
                    let mut mv = g.start_move;
                    mv[g.axis] += delta_a;
                    *slot = mv;
                    p.dirty = true;
                }
            } else {
                for &(vi, mut pos) in &g.start_verts {
                    pos[g.axis] += delta_a;
                    set_vertex_world(p, g.pick, vi, pos);
                }
            }
        }
        Tool::Scale => {
            let factor = if g.axis == 3 {
                let raw = 1.0 + sd.x * 0.01;
                if snap { (raw / 0.1).round() * 0.1 } else { raw }.clamp(0.05, 50.0)
            } else {
                let Some(tip) = project(mvp, c.add(AXES[g.axis].scale(len)), rect) else { return };
                let screen_axis = tip - o;
                let px = screen_axis.length_sq();
                if px <= 1.0 {
                    return;
                }
                let raw = 1.0 + sd.dot(screen_axis) / px;
                if snap { (raw / 0.1).round() * 0.1 } else { raw }.clamp(0.05, 50.0)
            };
            for &(vi, start_pos) in &g.start_verts {
                let mut pos = start_pos;
                if g.axis == 3 {
                    for a in 0..3 {
                        pos[a] = g.pivot[a] + (start_pos[a] - g.pivot[a]) * factor;
                    }
                } else {
                    pos[g.axis] = g.pivot[g.axis] + (start_pos[g.axis] - g.pivot[g.axis]) * factor;
                }
                set_vertex_world(p, g.pick, vi, pos);
            }
        }
        Tool::Rotate => {
            let a0 = (g.pointer.y - o.y).atan2(g.pointer.x - o.x);
            let a1 = (ptr.y - o.y).atan2(ptr.x - o.x);
            let turn = a1 - a0;
            let angle = if snap { (turn / 0.261_799_4).round() * 0.261_799_4 } else { turn };
            let (s, cs) = angle.sin_cos();
            for &(vi, start_pos) in &g.start_verts {
                let rx = start_pos[0] - g.pivot[0];
                let ry = start_pos[1] - g.pivot[1];
                let rz = start_pos[2] - g.pivot[2];
                let (nx, ny, nz) = match g.axis {
                    0 => (rx, ry * cs - rz * s, ry * s + rz * cs),
                    1 => (rx * cs + rz * s, ry, -rx * s + rz * cs),
                    _ => (rx * cs - ry * s, rx * s + ry * cs, rz),
                };
                set_vertex_world(p, g.pick, vi, [g.pivot[0] + nx, g.pivot[1] + ny, g.pivot[2] + nz]);
            }
        }
        Tool::Select => {}
    }
}

/// Hit-test a vertex dot of the currently picked collision shape/mesh.
pub fn vertex_hit(p: &EditorPanel, camera: &Camera, rect: egui::Rect, ptr: egui::Pos2) -> Option<usize> {
    if !p.show_collision || p.selected_object.is_some() || rect.width() <= 1.0 {
        return None;
    }
    let pick = p.collision_pick?;
    let mvp = camera.mvp(rect.width() / rect.height());
    let n = vertex_count(p, pick);
    let mut best: Option<(usize, f32)> = None;
    for vi in 0..n {
        let Some(v) = effective_vertex(p, pick, vi) else { continue };
        let Some(sp) = project(mvp, Vec3::new(v[0], v[1], v[2]), rect) else { continue };
        let d = sp.distance(ptr);
        if d < 9.0 && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((vi, d));
        }
    }
    best.map(|(vi, _)| vi)
}

/// Box-select vertices of the currently picked collision shape/mesh inside `sel_rect`.
pub fn marquee_select_verts(p: &mut EditorPanel, camera: &Camera, rect: egui::Rect, sel_rect: egui::Rect, additive: bool) -> bool {
    if !p.show_collision || p.selected_object.is_some() || rect.width() <= 1.0 {
        return false;
    }
    let Some(pick) = p.collision_pick else { return false };
    let mvp = camera.mvp(rect.width() / rect.height());
    let n = vertex_count(p, pick);
    let mut hits = Vec::new();
    for vi in 0..n {
        if let Some(v) = effective_vertex(p, pick, vi)
            && let Some(sp) = project(mvp, Vec3::new(v[0], v[1], v[2]), rect)
            && sel_rect.contains(sp)
        {
            hits.push(vi);
        }
    }
    if !additive {
        p.collision_verts.clear();
    }
    for vi in hits {
        if p.collision_weld {
            for cv in coincident_verts(p, pick, vi) {
                if !p.collision_verts.contains(&cv) {
                    p.collision_verts.push(cv);
                }
            }
        } else if !p.collision_verts.contains(&vi) {
            p.collision_verts.push(vi);
        }
    }
    p.status = format!("Selected {} collision vertex(es)", p.collision_verts.len());
    true
}

/// Handle a click on a vertex handle (selecting or Shift-toggling a vertex / welded vertex group).
pub fn click_vertex(p: &mut EditorPanel, vi: usize, shift: bool) {
    let Some(pick) = p.collision_pick else { return };
    let group = if p.collision_weld { coincident_verts(p, pick, vi) } else { vec![vi] };
    if shift {
        let already = group.iter().all(|k| p.collision_verts.contains(k));
        if already {
            p.collision_verts.retain(|k| !group.contains(k));
        } else {
            for k in group {
                if !p.collision_verts.contains(&k) {
                    p.collision_verts.push(k);
                }
            }
        }
    } else {
        p.collision_verts = group;
    }
    p.status = format!("Selected {} collision vertex(es)", p.collision_verts.len());
}

/// Hit-test a collision shape or added mesh in the 3D viewport (edge proximity + point-in-triangle).
pub fn shape_hit(p: &EditorPanel, camera: &Camera, rect: egui::Rect, ptr: egui::Pos2) -> Option<CollisionPick> {
    if !p.show_collision || rect.width() <= 1.0 {
        return None;
    }
    let mvp = camera.mvp(rect.width() / rect.height());
    let point_in_tri_2d = |pt: egui::Pos2, a: egui::Pos2, b: egui::Pos2, c: egui::Pos2| -> bool {
        let cross = |u: egui::Pos2, v: egui::Pos2, w: egui::Pos2| (v.x - u.x) * (w.y - u.y) - (v.y - u.y) * (w.x - u.x);
        let d1 = cross(pt, a, b);
        let d2 = cross(pt, b, c);
        let d3 = cross(pt, c, a);
        let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
        let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
        !(has_neg && has_pos)
    };
    let best_for = |pick: CollisionPick, tris: &[[u16; 3]]| -> Option<f32> {
        let mut best_d: Option<f32> = None;
        for tri in tris {
            let pts: Vec<Option<egui::Pos2>> = tri
                .iter()
                .map(|k| effective_vertex(p, pick, *k as usize).and_then(|v| project(mvp, Vec3::new(v[0], v[1], v[2]), rect)))
                .collect();
            for (a, b) in [(0usize, 1usize), (1, 2), (2, 0)] {
                if let (Some(pa), Some(pb)) = (pts[a], pts[b]) {
                    let d = dist_to_segment(ptr, pa, pb);
                    if d < 7.0 && best_d.is_none_or(|bd| d < bd) {
                        best_d = Some(d);
                    }
                }
            }
            if let (Some(pa), Some(pb), Some(pc)) = (pts[0], pts[1], pts[2])
                && point_in_tri_2d(ptr, pa, pb, pc)
                && best_d.is_none_or(|bd| 6.5 < bd)
            {
                best_d = Some(6.5);
            }
        }
        best_d
    };
    let mut best: Option<(CollisionPick, f32)> = None;
    // Prefer added meshes first so newly placed primitives are easy to grab.
    if p.show_coll_added {
        for (mi, mesh) in p.collision_meshes.iter().enumerate() {
            let pick = CollisionPick::Added(mi);
            if let Some(d) = best_for(pick, &mesh.triangles)
                && best.is_none_or(|(_, bd)| d < bd)
            {
                best = Some((pick, d));
            }
        }
        if best.is_some() {
            return best.map(|(pick, _)| pick);
        }
    }
    for (si, shape) in p.collision.iter().enumerate() {
        if !shape_visible(p, si) {
            continue;
        }
        let pick = CollisionPick::Shape(si);
        if let Some(d) = best_for(pick, &shape.triangles)
            && best.is_none_or(|(_, bd)| d < bd)
        {
            best = Some((pick, d));
        }
    }
    best.map(|(pick, _)| pick)
}

/// Colours of a retail shape's lines: (front, wall seen from behind), RGBA 0..1.
fn shape_colors(shape: &crate::data::collision::Shape) -> ([f32; 4], [f32; 4]) {
    let c = |r: u8, g: u8, b: u8, a: u8| [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0];
    let front = if shape.layer == Layer::Monster {
        c(0xb0, 0x7c, 0xff, 130)
    } else if shape.attribute == 0 {
        c(0xf0, 0x5a, 0x4b, 150)
    } else {
        c(0x4d, 0xd0, 0xb8, 90)
    };
    (front, c(0xff, 0xd0, 0x40, 170))
}

/// Line list for the GPU collision overlay: every visible retail shape except the picked one
/// (that one stays in the egui overlay, drawn thicker in the accent colour). Cached on the panel
/// and rebuilt only when the shapes, their edits, the layer toggles or the pick change, so an
/// animated scene no longer re-projects tens of thousands of edges every frame.
pub fn gpu_lines(p: &mut EditorPanel) -> Option<(u64, Arc<Vec<f32>>)> {
    use std::hash::{Hash, Hasher};
    if !p.show_collision || p.collision.is_empty() {
        return None;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (Arc::as_ptr(&p.collision) as usize).hash(&mut h);
    p.collision.len().hash(&mut h);
    (p.show_coll_walls, p.show_coll_floors, p.show_monster_walls).hash(&mut h);
    match p.collision_pick {
        Some(CollisionPick::Shape(si)) => (1u8, si).hash(&mut h),
        Some(CollisionPick::Added(mi)) => (2u8, mi).hash(&mut h),
        None => 0u8.hash(&mut h),
    }
    p.collision_dropped.hash(&mut h);
    for m in &p.collision_moves {
        m.map(f32::to_bits).hash(&mut h);
    }
    for (si, deltas) in p.collision_vertex_deltas.iter().enumerate() {
        if deltas.is_empty() {
            continue;
        }
        si.hash(&mut h);
        for (vi, d) in deltas {
            vi.hash(&mut h);
            d.map(f32::to_bits).hash(&mut h);
        }
    }
    let key = h.finish() | 1;
    if let Some((k, lines)) = &p.collision_gpu
        && *k == key
    {
        return Some((key, lines.clone()));
    }
    let mut out: Vec<f32> = Vec::new();
    for (si, shape) in p.collision.iter().enumerate() {
        if !shape_visible(p, si) || p.collision_pick == Some(CollisionPick::Shape(si)) {
            continue;
        }
        let (front, back) = shape_colors(shape);
        let pick = CollisionPick::Shape(si);
        for tri in &shape.triangles {
            let (Some(w0), Some(w1), Some(w2)) = (
                effective_vertex(p, pick, tri[0] as usize),
                effective_vertex(p, pick, tri[1] as usize),
                effective_vertex(p, pick, tri[2] as usize),
            ) else {
                continue;
            };
            let n = crate::data::collision::normal(w0, w1, w2);
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            let centre = [(w0[0] + w1[0] + w2[0]) / 3.0, (w0[1] + w1[1] + w2[1]) / 3.0, (w0[2] + w1[2] + w2[2]) / 3.0];
            let wall = len > 1e-6 && (n[1] / len).abs() < 0.7;
            // floors never switch to the "seen from behind" colour: a zero normal keeps the front one
            let normal = if wall { n } else { [0.0; 3] };
            let mut push = |v: [f32; 3]| {
                out.extend_from_slice(&v);
                out.extend_from_slice(&front);
                out.extend_from_slice(&back);
                out.extend_from_slice(&normal);
                out.extend_from_slice(&centre);
            };
            for (a, b) in [(w0, w1), (w1, w2), (w2, w0)] {
                push(a);
                push(b);
            }
            if wall {
                let s = 0.4 / len;
                push(centre);
                push([centre[0] + n[0] * s, centre[1] + n[1] * s, centre[2] + n[2] * s]);
            }
        }
    }
    let lines = Arc::new(out);
    p.collision_gpu = Some((key, lines.clone()));
    Some((key, lines))
}

/// Draw all collision shapes, added meshes, vertex handles, and the collision gizmo in the 3D viewport.
pub fn draw_overlay(
    p: &EditorPanel,
    painter: &egui::Painter,
    camera: &Camera,
    mvp: crate::math::Mat4,
    rect: egui::Rect,
    hover: Option<egui::Pos2>,
    hot_gizmo: Option<usize>,
) {
    if !p.show_collision {
        return;
    }
    let eye = camera.eye();
    let mut budget = 30000usize;

    // 1. Existing retail shapes: the GPU draws them (`gpu_lines`); only the picked one is drawn here
    for (si, shape) in p.collision.iter().enumerate() {
        if p.collision_pick != Some(CollisionPick::Shape(si)) || !shape_visible(p, si) {
            continue;
        }
        let monster = shape.layer == Layer::Monster;
        let picked = p.collision_pick == Some(CollisionPick::Shape(si));
        let color = if picked {
            theme::ACCENT
        } else if monster {
            egui::Color32::from_rgba_unmultiplied(0xb0, 0x7c, 0xff, 130)
        } else if shape.attribute == 0 {
            egui::Color32::from_rgba_unmultiplied(0xf0, 0x5a, 0x4b, 150)
        } else {
            egui::Color32::from_rgba_unmultiplied(0x4d, 0xd0, 0xb8, 90)
        };
        let back = egui::Color32::from_rgba_unmultiplied(0xff, 0xd0, 0x40, 170);
        for tri in &shape.triangles {
            if budget == 0 {
                break;
            }
            budget -= 1;
            let w: [Option<[f32; 3]>; 3] = [
                effective_vertex(p, CollisionPick::Shape(si), tri[0] as usize),
                effective_vertex(p, CollisionPick::Shape(si), tri[1] as usize),
                effective_vertex(p, CollisionPick::Shape(si), tri[2] as usize),
            ];
            let (Some(w0), Some(w1), Some(w2)) = (w[0], w[1], w[2]) else { continue };
            let n = crate::data::collision::normal(w0, w1, w2);
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            let centre = Vec3::new((w0[0] + w1[0] + w2[0]) / 3.0, (w0[1] + w1[1] + w2[1]) / 3.0, (w0[2] + w1[2] + w2[2]) / 3.0);
            let wall = len > 1e-6 && (n[1] / len).abs() < 0.7;
            let facing_away = wall && Vec3::new(n[0], n[1], n[2]).dot(eye.sub(centre)) < 0.0;
            let stroke = egui::Stroke::new(if picked { 2.0 } else { 1.0 }, if facing_away && !picked { back } else { color });
            let pts = [
                project(mvp, Vec3::new(w0[0], w0[1], w0[2]), rect),
                project(mvp, Vec3::new(w1[0], w1[1], w1[2]), rect),
                project(mvp, Vec3::new(w2[0], w2[1], w2[2]), rect),
            ];
            for (a, b) in [(0usize, 1usize), (1, 2), (2, 0)] {
                if let (Some(pa), Some(pb)) = (pts[a], pts[b]) {
                    painter.line_segment([pa, pb], stroke);
                }
            }
            if wall {
                let tip = centre.add(Vec3::new(n[0], n[1], n[2]).scale(0.4 / len));
                if let (Some(pa), Some(pb)) = (project(mvp, centre, rect), project(mvp, tip, rect)) {
                    painter.line_segment([pa, pb], stroke);
                }
            }
        }
    }

    // 2. User-added collision meshes (boxes, floors, walls, ramps)
    for (mi, mesh) in p.collision_meshes.iter().enumerate() {
        let picked = p.collision_pick == Some(CollisionPick::Added(mi));
        if !p.show_coll_added && !picked {
            continue;
        }
        let col = if picked {
            theme::ACCENT
        } else if mesh.attribute == 0 {
            egui::Color32::from_rgb(0x9b, 0xe5, 0x6a)
        } else {
            egui::Color32::from_rgb(0x52, 0xe0, 0xc4)
        };
        let stroke = egui::Stroke::new(if picked { 2.2 } else { 1.5 }, col);
        for tri in &mesh.triangles {
            let (Some(&w0), Some(&w1), Some(&w2)) = (
                mesh.vertices.get(tri[0] as usize),
                mesh.vertices.get(tri[1] as usize),
                mesh.vertices.get(tri[2] as usize),
            ) else {
                continue;
            };
            let pts = [
                project(mvp, Vec3::new(w0[0], w0[1], w0[2]), rect),
                project(mvp, Vec3::new(w1[0], w1[1], w1[2]), rect),
                project(mvp, Vec3::new(w2[0], w2[1], w2[2]), rect),
            ];
            for (a, b) in [(0usize, 1usize), (1, 2), (2, 0)] {
                if let (Some(pa), Some(pb)) = (pts[a], pts[b]) {
                    painter.line_segment([pa, pb], stroke);
                }
            }
            let n = crate::data::collision::normal(w0, w1, w2);
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if len > 1e-6 && (n[1] / len).abs() < 0.7 {
                let centre = Vec3::new((w0[0] + w1[0] + w2[0]) / 3.0, (w0[1] + w1[1] + w2[1]) / 3.0, (w0[2] + w1[2] + w2[2]) / 3.0);
                let tip = centre.add(Vec3::new(n[0], n[1], n[2]).scale(0.35 / len));
                if let (Some(pa), Some(pb)) = (project(mvp, centre, rect), project(mvp, tip, rect)) {
                    painter.line_segment([pa, pb], egui::Stroke::new(1.0, col.gamma_multiply(0.8)));
                }
            }
        }
    }

    // 3. Vertex handles & gizmo for the currently picked collision shape/mesh
    if let Some(pick) = p.collision_pick
        && p.selected_object.is_none()
    {
        let hot_vert = hover.and_then(|pt| vertex_hit(p, camera, rect, pt));
        let n = vertex_count(p, pick);
        for vi in 0..n {
            let Some(v) = effective_vertex(p, pick, vi) else { continue };
            let Some(sp) = project(mvp, Vec3::new(v[0], v[1], v[2]), rect) else { continue };
            let is_sel = p.collision_verts.contains(&vi);
            let is_hot = hot_vert == Some(vi);
            let radius = if is_sel { 4.8 } else if is_hot { 4.2 } else { 3.0 };
            let fill = if is_sel {
                egui::Color32::from_rgb(0xff, 0xd8, 0x4d)
            } else if is_hot {
                egui::Color32::WHITE
            } else {
                egui::Color32::from_rgba_unmultiplied(0x88, 0xd8, 0xff, 210)
            };
            painter.circle_filled(sp, radius, fill);
            if is_sel || is_hot {
                painter.circle_stroke(sp, radius + 1.5, egui::Stroke::new(1.2, egui::Color32::from_rgb(0x11, 0x13, 0x1a)));
            }
        }
        if let Some(pivot) = active_pivot(p) {
            let tool = active_gizmo_tool(p);
            let c = Vec3::new(pivot[0], pivot[1], pivot[2]);
            super::draw_gizmo_at(painter, tool, c, true, &[0, 1, 2], camera, rect, hot_gizmo);
            if tool == Tool::Move
                && let Some(origin) = project(mvp, c, rect)
            {
                let hot4 = hot_gizmo == Some(4);
                painter.circle_filled(origin, if hot4 { 7.5 } else { 5.5 }, if hot4 { theme::ACCENT } else { egui::Color32::WHITE });
                painter.circle_stroke(origin, if hot4 { 9.0 } else { 6.5 }, egui::Stroke::new(1.5, egui::Color32::from_rgb(0x11, 0x13, 0x1a)));
            }
        }
    }
}

/// Restore saved collision edits (`collision`, `collision_boxes`, `collision_meshes`) from `editor_projects/<level>.json`.
pub fn load_saved(root: &Path, level: &str, p: &mut EditorPanel) {
    let path = root.join("editor_projects").join(format!("{level}.json"));
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let Ok(doc) = serde_json::from_str::<serde_json::Value>(&text) else { return };

    if let Some(arr) = doc.get("collision").and_then(|v| v.as_array()) {
        for item in arr {
            let file = item.get("file").and_then(|v| v.as_str()).unwrap_or("chit");
            let idx = item.get("shape").and_then(|v| v.as_u64()).unwrap_or(usize::MAX as u64) as usize;
            let Some(si) = p.collision.iter().position(|s| s.layer.file() == file && s.index == idx) else { continue };
            if let Some(d) = item.get("delta").and_then(|v| v.as_array())
                && d.len() == 3
            {
                let mv = [
                    d[0].as_f64().unwrap_or(0.0) as f32,
                    d[1].as_f64().unwrap_or(0.0) as f32,
                    d[2].as_f64().unwrap_or(0.0) as f32,
                ];
                if let Some(slot) = p.collision_moves.get_mut(si) {
                    *slot = mv;
                }
            }
            if item.get("drop").and_then(|v| v.as_bool()).unwrap_or(false)
                && let Some(slot) = p.collision_dropped.get_mut(si)
            {
                *slot = true;
            }
            if let Some(vds) = item.get("vertex_deltas").and_then(|v| v.as_object()) {
                let mut map = BTreeMap::new();
                for (k, val) in vds {
                    if let (Ok(vi), Some(a)) = (k.parse::<usize>(), val.as_array())
                        && a.len() == 3
                    {
                        map.insert(
                            vi,
                            [
                                a[0].as_f64().unwrap_or(0.0) as f32,
                                a[1].as_f64().unwrap_or(0.0) as f32,
                                a[2].as_f64().unwrap_or(0.0) as f32,
                            ],
                        );
                    }
                }
                if !map.is_empty() && si < p.collision_vertex_deltas.len() {
                    p.collision_vertex_deltas[si] = map;
                }
            }
        }
    }

    // Legacy `collision_boxes` -> convert to editable `CollisionMesh`
    if let Some(arr) = doc.get("collision_boxes").and_then(|v| v.as_array()) {
        for (i, b) in arr.iter().enumerate() {
            if let (Some(lo), Some(hi)) = (b.get("lo").and_then(|v| v.as_array()), b.get("hi").and_then(|v| v.as_array()))
                && lo.len() == 3
                && hi.len() == 3
            {
                let lo = [lo[0].as_f64().unwrap_or(0.0) as f32, lo[1].as_f64().unwrap_or(0.0) as f32, lo[2].as_f64().unwrap_or(0.0) as f32];
                let hi = [hi[0].as_f64().unwrap_or(0.0) as f32, hi[1].as_f64().unwrap_or(0.0) as f32, hi[2].as_f64().unwrap_or(0.0) as f32];
                let mut m = CollisionMesh::from_box(lo, hi, format!("Box {}", i + 1), 0);
                if let Some(files) = b.get("files").and_then(|v| v.as_array()) {
                    m.hero = files.iter().any(|f| f.as_str() == Some("chit"));
                    m.monster = files.iter().any(|f| f.as_str() == Some("yhit"));
                }
                p.collision_meshes.push(m);
            }
        }
    }

    if let Some(arr) = doc.get("collision_meshes").and_then(|v| v.as_array()) {
        for (i, cm) in arr.iter().enumerate() {
            let name = cm.get("name").and_then(|v| v.as_str()).map(|s| s.to_string()).unwrap_or_else(|| format!("Mesh {}", i + 1));
            let verts: Vec<[f32; 3]> = cm
                .get("verts")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|p| p.as_array().filter(|q| q.len() == 3))
                        .map(|q| [q[0].as_f64().unwrap_or(0.0) as f32, q[1].as_f64().unwrap_or(0.0) as f32, q[2].as_f64().unwrap_or(0.0) as f32])
                        .collect()
                })
                .unwrap_or_default();
            let tris: Vec<[u16; 3]> = cm
                .get("tris")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|t| t.as_array().filter(|q| q.len() == 3))
                        .map(|q| [q[0].as_u64().unwrap_or(0) as u16, q[1].as_u64().unwrap_or(0) as u16, q[2].as_u64().unwrap_or(0) as u16])
                        .collect()
                })
                .unwrap_or_default();
            if verts.is_empty() || tris.is_empty() {
                continue;
            }
            let attribute = cm.get("attribute").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
            let files = cm.get("files").and_then(|v| v.as_array());
            let hero = files.map(|f| f.iter().any(|x| x.as_str() == Some("chit"))).unwrap_or(true);
            let monster = files.map(|f| f.iter().any(|x| x.as_str() == Some("yhit"))).unwrap_or(true);
            p.collision_meshes.push(CollisionMesh { name, vertices: verts, triangles: tris, attribute, hero, monster });
        }
    }
}

/// Wraps any collision inspector UI block with automatic undo grouping (without double-pushing
/// if an explicit action like `add_preset` / `delete_selected` already pushed an undo step).
fn with_undo_wrap(app: &mut ViewerApp, ui: &mut egui::Ui, body: impl FnOnce(&mut ViewerApp, &mut egui::Ui)) {
    let before = snapshot(&app.panels.editor);
    let undo_len_before = app.panels.editor.collision_undo.len();
    body(app, ui);
    let after = snapshot(&app.panels.editor);
    let down = ui.input(|i| i.pointer.any_down());
    let p = &mut app.panels.editor;
    let already_pushed = p.collision_undo.len() != undo_len_before;
    if after != before && !already_pushed {
        if !(down && p.collision_undo_open) {
            p.collision_undo.push(before);
            if p.collision_undo.len() > 100 {
                p.collision_undo.remove(0);
            }
        }
        p.collision_undo_open = down;
    } else if !down {
        p.collision_undo_open = false;
    }
}

/// Top-of-Inspector view shown when a collision shape or added primitive is actively selected
/// (mirrors the clean carded layout of a selected scene object).
pub fn selected_inspector_ui(app: &mut ViewerApp, ui: &mut egui::Ui) {
    with_undo_wrap(app, ui, |app, ui| {
        let Some(pick) = app.panels.editor.collision_pick else { return };
        let shapes = app.panels.editor.collision.clone();

        // Header bar (title + quick actions + Close)
        let title = match pick {
            CollisionPick::Shape(si) => shapes
                .get(si)
                .map(|s| {
                    if s.name.is_empty() {
                        format!("{} Collision #{}", s.layer.label(), s.index)
                    } else {
                        format!("{} · {}", s.layer.label(), s.name)
                    }
                })
                .unwrap_or_else(|| "Collision Shape".into()),
            CollisionPick::Added(mi) => app
                .panels
                .editor
                .collision_meshes
                .get(mi)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| "Collision Mesh".into()),
        };

        ui.horizontal(|ui| {
            ui.label(theme::heading(&title));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Back to level  (Esc)").clicked() {
                    select_pick(&mut app.panels.editor, None);
                }
                if !app.panels.editor.collision_undo.is_empty()
                    && crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Undo, true, "Undo collision edit  (Ctrl+Z)").clicked()
                {
                    undo(&mut app.panels.editor);
                }
            });
        });

        let subtitle = match pick {
            CollisionPick::Shape(si) => shapes
                .get(si)
                .map(|s| format!("{} · shape {} · {} verts / {} tris", s.layer.label(), s.index, s.vertices.len(), s.triangles.len()))
                .unwrap_or_default(),
            CollisionPick::Added(mi) => app
                .panels
                .editor
                .collision_meshes
                .get(mi)
                .map(|m| format!("Added primitive · {} verts / {} tris", m.vertices.len(), m.triangles.len()))
                .unwrap_or_default(),
        };
        ui.label(theme::faint_label(subtitle));
        ui.add_space(6.0);

        // Card 1: Transform & Properties
        let mut deleted_now = false;
        crate::ui::widgets::section_card(ui, "collision_transform", "Transform", true, |ui| {
            match pick {
                CollisionPick::Shape(si) if si < shapes.len() => {
                    let mut d = app.panels.editor.collision_moves.get(si).copied().unwrap_or([0.0; 3]);
                    let before_d = d;
                    ui.horizontal(|ui| {
                        ui.label(theme::dim_label("Offset"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if d.iter().any(|v| v.abs() > 1e-6)
                                && crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Ghost, "reset", None, None, false, true, true).clicked()
                            {
                                d = [0.0; 3];
                            }
                        });
                    });
                    crate::ui::widgets::vec3_drag(ui, &mut d, 0.05, " m");
                    if d != before_d {
                        if let Some(slot) = app.panels.editor.collision_moves.get_mut(si) {
                            *slot = d;
                        }
                        app.panels.editor.dirty = true;
                    }
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Secondary, "Snap to floor", None, None, false, true, true)
                            .on_hover_text("Drop this shape so its bottom rests on the walkable floor below it")
                            .clicked()
                        {
                            snap_selected_to_floor(&mut app.panels.editor);
                        }
                        let gone = app.panels.editor.collision_dropped.get(si).copied().unwrap_or(false);
                        if crate::ui::widgets::button(
                            ui,
                            if gone { crate::ui::widgets::BtnKind::Secondary } else { crate::ui::widgets::BtnKind::Destructive },
                            if gone { "Restore shape" } else { "Delete shape" },
                            None,
                            None,
                            false,
                            true,
                            true,
                        )
                        .clicked()
                        {
                            delete_selected(&mut app.panels.editor);
                        }
                    });
                    let v_edit_count = app.panels.editor.collision_vertex_deltas.get(si).map(|m| m.len()).unwrap_or(0);
                    if v_edit_count > 0 {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(theme::faint_label(format!("{v_edit_count} vertex(es) edited")));
                            if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Ghost, "Reset vertices", None, None, false, true, true).clicked()
                                && let Some(map) = app.panels.editor.collision_vertex_deltas.get_mut(si)
                            {
                                map.clear();
                                app.panels.editor.dirty = true;
                            }
                        });
                    }
                }
                CollisionPick::Added(mi) if mi < app.panels.editor.collision_meshes.len() => {
                    ui.horizontal(|ui| {
                        ui.label(theme::dim_label("Name"));
                        if ui.add(egui::TextEdit::singleline(&mut app.panels.editor.collision_meshes[mi].name).desired_width(ui.available_width())).changed() {
                            app.panels.editor.dirty = true;
                        }
                    });
                    ui.add_space(4.0);
                    let (lo, hi) = app.panels.editor.collision_meshes[mi].bounds();
                    let mut center = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (lo[2] + hi[2]) * 0.5];
                    let before_c = center;
                    ui.label(theme::dim_label("Center"));
                    if crate::ui::widgets::vec3_drag(ui, &mut center, 0.05, " m") {
                        let d = [center[0] - before_c[0], center[1] - before_c[1], center[2] - before_c[2]];
                        for v in &mut app.panels.editor.collision_meshes[mi].vertices {
                            for a in 0..3 {
                                v[a] += d[a];
                            }
                        }
                        app.panels.editor.dirty = true;
                    }
                    ui.add_space(2.0);
                    let mut size = [(hi[0] - lo[0]).max(0.01), (hi[1] - lo[1]).max(0.01), (hi[2] - lo[2]).max(0.01)];
                    let before_s = size;
                    ui.label(theme::dim_label("Size"));
                    if crate::ui::widgets::vec3_drag(ui, &mut size, 0.05, " m") {
                        for a in 0..3 {
                            size[a] = size[a].max(0.05);
                            let ratio = size[a] / before_s[a];
                            if (ratio - 1.0).abs() > 1e-5 {
                                for v in &mut app.panels.editor.collision_meshes[mi].vertices {
                                    v[a] = center[a] + (v[a] - center[a]) * ratio;
                                }
                            }
                        }
                        app.panels.editor.dirty = true;
                    }
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        let m = &mut app.panels.editor.collision_meshes[mi];
                        let mut changed = false;
                        changed |= ui.checkbox(&mut m.hero, "Hero").on_hover_text("Write to _chit.rcb").changed();
                        changed |= ui.checkbox(&mut m.monster, "Monster").on_hover_text("Write to _yhit.rcb").changed();
                        let mut is_floor = m.attribute != 0;
                        if ui.checkbox(&mut is_floor, "Floor").on_hover_text("Surface attribute: Floor (688) vs Wall (0)").changed() {
                            m.attribute = if is_floor { 688 } else { 0 };
                            changed = true;
                        }
                        if changed {
                            app.panels.editor.dirty = true;
                        }
                    });
                    if !app.panels.editor.collision_meshes[mi].hero && !app.panels.editor.collision_meshes[mi].monster {
                        ui.colored_label(theme::WARN, "Enable Hero or Monster so this mesh is exported.");
                    }
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Secondary, "Snap to floor", None, None, false, true, true)
                            .on_hover_text("Rest bottom on the walkable floor below")
                            .clicked()
                        {
                            snap_selected_to_floor(&mut app.panels.editor);
                        }
                        if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Secondary, "Flip normals", None, None, false, true, true)
                            .on_hover_text("Reverse triangle winding (which side blocks)")
                            .clicked()
                        {
                            app.panels.editor.collision_meshes[mi].flip_normals();
                            app.panels.editor.dirty = true;
                        }
                        if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Secondary, "Duplicate", None, None, false, true, true)
                            .on_hover_text("Ctrl+D")
                            .clicked()
                        {
                            duplicate_selected(&mut app.panels.editor);
                        }
                        if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Destructive, "Delete", None, None, false, true, true)
                            .on_hover_text("Delete key")
                            .clicked()
                        {
                            delete_selected(&mut app.panels.editor);
                            deleted_now = true;
                        }
                    });
                }
                _ => return,
            }
        });
        if deleted_now {
            return;
        }

        // Card 2: Vertices & Vertex Groups
        ui.add_space(6.0);
        let Some(pick) = app.panels.editor.collision_pick else { return };
        let total_v = vertex_count(&app.panels.editor, pick);
        let sel_v = app.panels.editor.collision_verts.len();
        let v_title = format!("Vertices ({sel_v} / {total_v})");
        crate::ui::widgets::section_card(ui, "collision_vertices", &v_title, true, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut app.panels.editor.collision_weld, "Weld corners")
                    .on_hover_text("Clicking a corner selects all overlapping vertices at that position");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::ui::widgets::button(
                        ui,
                        crate::ui::widgets::BtnKind::Secondary,
                        "Focus",
                        Some(crate::ui::icons::Icon::Focus),
                        None,
                        false,
                        sel_v > 0,
                        true,
                    )
                    .on_hover_text("Center camera on selected vertex / group so LMB-drag orbits around it  (F, or double-click a vertex)")
                    .clicked()
                    {
                        focus_selection(&mut app.panels.editor);
                    }
                });
            });
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                if crate::ui::widgets::btn_small(ui, "All").clicked() {
                    app.panels.editor.collision_verts = (0..total_v).collect();
                }
                if crate::ui::widgets::btn_small(ui, "None").clicked() {
                    app.panels.editor.collision_verts.clear();
                }
                for (lbl, axis, max_side) in [
                    ("Top", 1, true),
                    ("Bot", 1, false),
                    ("+X", 0, true),
                    ("-X", 0, false),
                    ("+Z", 2, true),
                    ("-Z", 2, false),
                ] {
                    if crate::ui::widgets::btn_small(ui, &lbl).on_hover_text(format!("Select all vertices on the {lbl} face")).clicked() {
                        select_face_verts(&mut app.panels.editor, axis, max_side);
                    }
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if crate::ui::widgets::button(
                    ui,
                    crate::ui::widgets::BtnKind::Tinted,
                    "+ Vertex",
                    None,
                    None,
                    false,
                    true,
                    true,
                )
                .on_hover_text("Insert a vertex: subdivides the selected edge (2 verts), splits the selected triangle (3+ verts), or subdivides the longest edge on the selected vertex")
                .clicked()
                {
                    add_vertex_to_selected(&mut app.panels.editor);
                }
                if crate::ui::widgets::button(
                    ui,
                    crate::ui::widgets::BtnKind::Destructive,
                    "Delete vertex",
                    None,
                    None,
                    false,
                    sel_v > 0,
                    true,
                )
                .on_hover_text("Remove the selected vertex(es) and any triangles using them (Ctrl+Z to undo)")
                .clicked()
                {
                    delete_selected_vertices(&mut app.panels.editor);
                }
            });
            if !app.panels.editor.collision_verts.is_empty()
                && let Some(mut center) = active_pivot(&app.panels.editor)
            {
                ui.add_space(4.0);
                let before_c = center;
                ui.label(theme::dim_label(if app.panels.editor.collision_verts.len() == 1 {
                    "Vertex position"
                } else {
                    "Group center"
                }));
                if crate::ui::widgets::vec3_drag(ui, &mut center, 0.05, " m") {
                    let delta = [center[0] - before_c[0], center[1] - before_c[1], center[2] - before_c[2]];
                    let verts = app.panels.editor.collision_verts.clone();
                    for vi in verts {
                        if let Some(pos) = effective_vertex(&app.panels.editor, pick, vi) {
                            set_vertex_world(&mut app.panels.editor, pick, vi, [pos[0] + delta[0], pos[1] + delta[1], pos[2] + delta[2]]);
                        }
                    }
                }
            } else {
                ui.add_space(2.0);
                ui.add(egui::Label::new(theme::faint_label("Ctrl+click or Ctrl+drag to select multiple vertices · double-click a dot to focus.")).wrap());
            }
        });

        // Quick Add Primitive bar at bottom so you can place multiple primitives smoothly
        ui.add_space(6.0);
        ui.label(theme::section_label("ADD PRIMITIVE"));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (kind, label, tip) in [
                ("box", "+ Box", "Add a 2×2×2 solid box at the camera target"),
                ("floor", "+ Floor", "Add a 4×0.2×4 walkable floor slab"),
                ("wall", "+ Wall", "Add a 4×3×0.3 wall"),
                ("ramp", "+ Ramp", "Add a 2×2×4 walkable wedge ramp"),
            ] {
                if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Tinted, label, None, None, false, true, true)
                    .on_hover_text(tip)
                    .clicked()
                {
                    add_preset(&mut app.panels.editor, kind);
                }
            }
        });
    });
}

/// Collision section UI in the Level Editor Inspector (shown when no scene object or collision shape is selected).
pub fn section_ui(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene) {
    with_undo_wrap(app, ui, |app, ui| section_ui_inner(app, ui, scene));
}

fn section_ui_inner(app: &mut ViewerApp, ui: &mut egui::Ui, scene: &Scene) {
    let shapes = app.panels.editor.collision.clone();
    let picked = app.panels.editor.collision_pick.is_some();
    if picked {
        app.panels.editor.level_tools.collision_tab = 0;
    }
    let total_count = shapes.len() + app.panels.editor.collision_meshes.len();
    let summary = if total_count == 0 {
        String::new()
    } else {
        format!("{} shapes, {} added", shapes.len(), app.panels.editor.collision_meshes.len())
    };
    let (edited_shapes, edited_meshes) = edit_counts(&app.panels.editor);
    crate::ui::widgets::tool_section(ui, "collision_section", "Collision", &summary, edited_shapes + edited_meshes > 0, false, picked, |ui| {
            let tab = app.panels.editor.level_tools.collision_tab;
            let shapes_lbl = format!("Shapes ({total_count})");
            if let Some(pick) = crate::ui::icons::segmented(
                ui,
                &[
                    (&shapes_lbl, tab == 0, true, "Inspect, move, scale, rotate, add primitives, or edit vertices"),
                    ("From OBJ", tab == 1, true, "Generate or append hero & monster collision from an OBJ model"),
                    ("Check", tab == 2, true, "Flood-fill walkable floor to find leaks or off-floor objects"),
                ],
            ) {
                app.panels.editor.level_tools.collision_tab = pick as u8;
            }
            ui.add_space(4.0);
            match app.panels.editor.level_tools.collision_tab {
                1 => {
                    level_tools::collision_gen_body(app, ui, scene);
                    return;
                }
                2 => {
                    level_tools::check_section_body(app, ui, scene);
                    return;
                }
                _ => {}
            }

            // Quick primitive presets + Weld corners toggle on header line
            ui.horizontal(|ui| {
                ui.label(theme::section_label("ADD PRIMITIVE"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.checkbox(&mut app.panels.editor.collision_weld, "Weld")
                        .on_hover_text("Weld corners: clicking a vertex selects all coincident vertices at that corner");
                });
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (kind, label, tip) in [
                    ("box", "+ Box", "Add a 2×2×2 solid collision box at the camera target"),
                    ("floor", "+ Floor", "Add a 4×0.2×4 walkable floor slab at the camera target"),
                    ("wall", "+ Wall", "Add a 4×3×0.3 wall at the camera target"),
                    ("ramp", "+ Ramp", "Add a 2×2×4 walkable wedge ramp at the camera target"),
                ] {
                    if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Tinted, label, None, None, false, true, true)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        add_preset(&mut app.panels.editor, kind);
                    }
                }
            });

            ui.add_space(6.0);

            if shapes.is_empty() && app.panels.editor.collision_meshes.is_empty() {
                ui.label(theme::faint_label("No collision shapes loaded for this level."));
            } else {
                // Search & filter bar
                let edited_only = app.panels.editor.collision_filter_mode == 1;
                ui.horizontal(|ui| {
                    let avail = ui.available_width();
                    ui.add(
                        egui::TextEdit::singleline(&mut app.panels.editor.collision_filter)
                            .hint_text("Filter shapes\u{2026}")
                            .desired_width((avail - 58.0).max(80.0)),
                    );
                    if crate::ui::widgets::button(
                        ui,
                        if edited_only { crate::ui::widgets::BtnKind::Tinted } else { crate::ui::widgets::BtnKind::Ghost },
                        if edited_only { "Edited" } else { "All" },
                        None,
                        None,
                        false,
                        true,
                        true,
                    )
                    .on_hover_text("Toggle between all shapes and added/edited shapes only")
                    .clicked()
                    {
                        app.panels.editor.collision_filter_mode = if edited_only { 0 } else { 1 };
                    }
                });
                ui.add_space(4.0);

                let q = app.panels.editor.collision_filter.trim().to_ascii_lowercase();
                let mut clicked_pick: Option<(CollisionPick, bool)> = None;

                // Recessed styled shape list
                egui::Frame::new()
                    .fill(theme::BG_INPUT)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(3, 3))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(176.0)
                            .id_salt("collision_list")
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                let mut shown = 0usize;

                                // Helper to paint one crisp 22px list row
                                let paint_row = |ui: &mut egui::Ui,
                                                 dot_col: egui::Color32,
                                                 tag: &str,
                                                 name: &str,
                                                 meta: &str,
                                                 selected: bool,
                                                 modified: bool,
                                                 deleted: bool,
                                                 tip: &str|
                                 -> (bool, bool) {
                                    let w = ui.available_width().max(120.0);
                                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 22.0), egui::Sense::click());
                                    if resp.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if ui.is_rect_visible(rect) {
                                        let p = ui.painter();
                                        if selected {
                                            p.rect_filled(
                                                rect,
                                                4.0,
                                                egui::Color32::from_rgba_unmultiplied(
                                                    theme::ACCENT.r(),
                                                    theme::ACCENT.g(),
                                                    theme::ACCENT.b(),
                                                    36,
                                                ),
                                            );
                                            p.rect_filled(
                                                egui::Rect::from_min_size(
                                                    egui::pos2(rect.left(), rect.top() + 3.0),
                                                    egui::vec2(2.5, rect.height() - 6.0),
                                                ),
                                                1.0,
                                                theme::ACCENT,
                                            );
                                        } else if resp.hovered() {
                                            p.rect_filled(rect, 4.0, theme::BG_HOVER);
                                        }

                                        let cy = rect.center().y;
                                        p.circle_filled(
                                            egui::pos2(rect.left() + 10.0, cy),
                                            3.2,
                                            if deleted { dot_col.gamma_multiply(0.35) } else { dot_col },
                                        );

                                        // Left mono tag (#31 or NEW)
                                        let tag_col = if selected { theme::ACCENT } else { theme::TEXT_FAINT };
                                        let tag_g = p.layout_no_wrap(tag.to_string(), egui::FontId::monospace(10.5), tag_col);
                                        p.galley(egui::pos2(rect.left() + 18.0, cy - tag_g.size().y * 0.5), tag_g, tag_col);

                                        // Right-aligned meta (6v · 4t) + modified dot
                                        let meta_col = if deleted {
                                            egui::Color32::from_rgb(0xe0, 0x60, 0x55)
                                        } else {
                                            theme::TEXT_FAINT
                                        };
                                        let meta_g = p.layout_no_wrap(meta.to_string(), egui::FontId::monospace(10.0), meta_col);
                                        let meta_x = rect.right() - meta_g.size().x - if modified { 14.0 } else { 6.0 };
                                        p.galley(egui::pos2(meta_x, cy - meta_g.size().y * 0.5), meta_g, meta_col);
                                        if modified {
                                            p.circle_filled(egui::pos2(rect.right() - 7.0, cy), 2.5, theme::ACCENT);
                                        }

                                        // Center clipped name
                                        let name_left = rect.left() + 46.0;
                                        let name_max_w = (meta_x - name_left - 6.0).max(20.0);
                                        let name_col = if deleted {
                                            theme::TEXT_FAINT
                                        } else if selected {
                                            theme::TEXT
                                        } else {
                                            theme::TEXT_DIM
                                        };
                                        let name_clip = egui::Rect::from_min_max(
                                            egui::pos2(name_left, rect.top()),
                                            egui::pos2(name_left + name_max_w, rect.bottom()),
                                        );
                                        let name_g = p.layout_no_wrap(name.to_string(), egui::FontId::proportional(11.5), name_col);
                                        let name_y = cy - name_g.size().y * 0.5;
                                        p.with_clip_rect(name_clip).galley(egui::pos2(name_left, name_y), name_g, name_col);
                                        if deleted {
                                            p.line_segment(
                                                [egui::pos2(name_left, cy), egui::pos2((name_left + name_max_w).min(rect.right() - 8.0), cy)],
                                                egui::Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(0xe0, 0x60, 0x55, 160)),
                                            );
                                        }
                                    }
                                    let r = resp.on_hover_text(tip);
                                    (r.clicked(), r.double_clicked())
                                };

                                // 1. User-added meshes first
                                let added_col = egui::Color32::from_rgb(0x9b, 0xe5, 0x6a);
                                for (mi, m) in app.panels.editor.collision_meshes.iter().enumerate() {
                                    if !q.is_empty() && !m.name.to_ascii_lowercase().contains(&q) && !"added".contains(&q) {
                                        continue;
                                    }
                                    shown += 1;
                                    let on = app.panels.editor.collision_pick == Some(CollisionPick::Added(mi));
                                    let kind = if m.attribute != 0 { "Floor" } else { "Wall" };
                                    let meta = format!("{}v·{}t", m.vertices.len(), m.triangles.len());
                                    let tip = format!("Added {kind}: {} ({} verts, {} tris)\nDouble-click to focus", m.name, m.vertices.len(), m.triangles.len());
                                    let (clk, dbl) = paint_row(ui, added_col, "NEW", &m.name, &meta, on, true, false, &tip);
                                    if dbl {
                                        clicked_pick = Some((CollisionPick::Added(mi), true));
                                    } else if clk {
                                        clicked_pick = Some((CollisionPick::Added(mi), false));
                                    }
                                }

                                // 2. Retail shapes
                                for (i, s) in shapes.iter().enumerate() {
                                    let v_edits = app.panels.editor.collision_vertex_deltas.get(i).map(|m| m.len()).unwrap_or(0);
                                    let mv = app.panels.editor.collision_moves.get(i).copied().unwrap_or([0.0; 3]);
                                    let moved = mv.iter().any(|v| v.abs() > 1e-6);
                                    let deleted = app.panels.editor.collision_dropped.get(i).copied().unwrap_or(false);
                                    let modified = v_edits > 0 || moved || deleted;
                                    if edited_only && !modified {
                                        continue;
                                    }
                                    let display_name = if s.name.is_empty() {
                                        match s.layer {
                                            Layer::Monster => "Monster wall",
                                            Layer::Hero if s.attribute != 0 => "Hero floor",
                                            Layer::Hero => "Hero wall",
                                        }
                                    } else {
                                        s.name.as_str()
                                    };
                                    let tag = format!("#{:02}", s.index);
                                    if !q.is_empty()
                                        && !display_name.to_ascii_lowercase().contains(&q)
                                        && !tag.to_ascii_lowercase().contains(&q)
                                        && !s.layer.label().to_ascii_lowercase().contains(&q)
                                    {
                                        continue;
                                    }
                                    shown += 1;
                                    let dot_col = match s.layer {
                                        Layer::Monster => egui::Color32::from_rgb(0xb0, 0x7c, 0xff),
                                        Layer::Hero if s.attribute != 0 => egui::Color32::from_rgb(0x4d, 0xd0, 0xb8),
                                        Layer::Hero => egui::Color32::from_rgb(0xf0, 0x5a, 0x4b),
                                    };
                                    let on = app.panels.editor.collision_pick == Some(CollisionPick::Shape(i));
                                    let meta = if deleted {
                                        "del".to_string()
                                    } else {
                                        format!("{}v·{}t", s.vertices.len(), s.triangles.len())
                                    };
                                    let (min, max) = s.bounds();
                                    let layer_kind = match s.layer {
                                        Layer::Monster => "Monster wall",
                                        Layer::Hero if s.attribute != 0 => "Hero floor",
                                        Layer::Hero => "Hero wall",
                                    };
                                    let tip = format!(
                                        "{layer_kind} #{}\n{}\n{} verts · {} tris\nBounds: ({:.1}, {:.1}, {:.1}) .. ({:.1}, {:.1}, {:.1})\nDouble-click to focus",
                                        s.index, display_name, s.vertices.len(), s.triangles.len(),
                                        min[0], min[1], min[2], max[0], max[1], max[2]
                                    );
                                    let (clk, dbl) = paint_row(ui, dot_col, &tag, display_name, &meta, on, modified && !deleted, deleted, &tip);
                                    if dbl {
                                        clicked_pick = Some((CollisionPick::Shape(i), true));
                                    } else if clk {
                                        clicked_pick = Some((CollisionPick::Shape(i), false));
                                    }
                                }

                                if shown == 0 {
                                    ui.add_space(6.0);
                                    ui.centered_and_justified(|ui| {
                                        ui.label(theme::faint_label("No matching shapes."));
                                    });
                                    ui.add_space(6.0);
                                }
                            });
                    });

                if let Some((pick, focus)) = clicked_pick {
                    if focus {
                        select_pick(&mut app.panels.editor, Some(pick));
                        focus_selection(&mut app.panels.editor);
                    } else {
                        let same = app.panels.editor.collision_pick == Some(pick);
                        select_pick(&mut app.panels.editor, if same { None } else { Some(pick) });
                    }
                }
            }

            // Selected collision element inspector
            let Some(pick) = app.panels.editor.collision_pick else { return };
            ui.add_space(6.0);
            ui.separator();

            match pick {
                CollisionPick::Shape(si) if si < shapes.len() => {
                    let s = &shapes[si];
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("{} shape {}", s.layer.label(), s.index)).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let gone = app.panels.editor.collision_dropped.get(si).copied().unwrap_or(false);
                            if crate::ui::widgets::button(
                                ui,
                                if gone { crate::ui::widgets::BtnKind::Secondary } else { crate::ui::widgets::BtnKind::Destructive },
                                if gone { "Restore" } else { "Delete" },
                                None,
                                None,
                                false,
                                true,
                                true,
                            )
                            .clicked()
                            {
                                if let Some(slot) = app.panels.editor.collision_dropped.get_mut(si) {
                                    *slot = !gone;
                                }
                                app.panels.editor.dirty = true;
                            }
                            if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Ghost, "Focus", None, None, false, true, true).clicked()
                                && let Some(c) = active_pivot(&app.panels.editor)
                            {
                                app.panels.editor.camera.target = Vec3::new(c[0], c[1], c[2]);
                            }
                        });
                    });

                    // Whole-shape offset
                    let mut d = app.panels.editor.collision_moves.get(si).copied().unwrap_or([0.0; 3]);
                    let before_d = d;
                    ui.horizontal(|ui| {
                        ui.label(theme::dim_label("Offset"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if d.iter().any(|v| v.abs() > 1e-6)
                                && crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Ghost, "reset", None, None, false, true, true).clicked()
                            {
                                d = [0.0; 3];
                            }
                        });
                    });
                    crate::ui::widgets::vec3_drag(ui, &mut d, 0.05, " m");
                    if d != before_d {
                        if let Some(slot) = app.panels.editor.collision_moves.get_mut(si) {
                            *slot = d;
                        }
                        app.panels.editor.dirty = true;
                    }
                    let v_edit_count = app.panels.editor.collision_vertex_deltas.get(si).map(|m| m.len()).unwrap_or(0);
                    if v_edit_count > 0 {
                        ui.horizontal(|ui| {
                            ui.label(theme::faint_label(format!("{v_edit_count} edited vertex(es)")));
                            if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Ghost, "Reset vertices", None, None, false, true, true).clicked()
                                && let Some(map) = app.panels.editor.collision_vertex_deltas.get_mut(si)
                            {
                                map.clear();
                                app.panels.editor.dirty = true;
                            }
                        });
                    }
                }
                CollisionPick::Added(mi) if mi < app.panels.editor.collision_meshes.len() => {
                    let mut do_dup = false;
                    let mut do_del = false;
                    let mut do_flip = false;
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut app.panels.editor.collision_meshes[mi].name).desired_width(110.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Destructive, "Delete", None, None, false, true, true).clicked() {
                                do_del = true;
                            }
                            if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Secondary, "Dup", None, None, false, true, true).on_hover_text("Duplicate mesh (Ctrl+D)").clicked() {
                                do_dup = true;
                            }
                            if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Ghost, "Focus", None, None, false, true, true).clicked()
                                && let Some(c) = active_pivot(&app.panels.editor)
                            {
                                app.panels.editor.camera.target = Vec3::new(c[0], c[1], c[2]);
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        let m = &mut app.panels.editor.collision_meshes[mi];
                        let mut changed = false;
                        changed |= ui.checkbox(&mut m.hero, "Hero").on_hover_text("Write to _chit.rcb").changed();
                        changed |= ui.checkbox(&mut m.monster, "Monster").on_hover_text("Write to _yhit.rcb").changed();
                        let mut is_floor = m.attribute != 0;
                        if ui.checkbox(&mut is_floor, "Floor").on_hover_text("Surface attribute: Floor (688) vs Wall (0)").changed() {
                            m.attribute = if is_floor { 688 } else { 0 };
                            changed = true;
                        }
                        if crate::ui::widgets::btn_small(ui, "Flip normals").on_hover_text("Reverse triangle winding (which side blocks)").clicked() {
                            do_flip = true;
                        }
                        if changed {
                            app.panels.editor.dirty = true;
                        }
                    });
                    if do_flip {
                        app.panels.editor.collision_meshes[mi].flip_normals();
                        app.panels.editor.dirty = true;
                    }
                    if do_dup {
                        duplicate_selected(&mut app.panels.editor);
                        return;
                    }
                    if do_del {
                        delete_selected(&mut app.panels.editor);
                        return;
                    }
                }
                _ => return,
            }

            // Vertex / Vertex-Group sub-editor (shared for both retail shapes and added meshes)
            ui.add_space(6.0);
            let total_v = vertex_count(&app.panels.editor, pick);
            let sel_v = app.panels.editor.collision_verts.len();
            ui.label(theme::section_label(format!("VERTICES ({sel_v} / {total_v} SELECTED)")));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                if crate::ui::widgets::btn_small(ui, "All").clicked() {
                    app.panels.editor.collision_verts = (0..total_v).collect();
                }
                if crate::ui::widgets::btn_small(ui, "None").clicked() {
                    app.panels.editor.collision_verts.clear();
                }
                for (lbl, axis, max_side) in [
                    ("Top", 1, true),
                    ("Bot", 1, false),
                    ("+X", 0, true),
                    ("-X", 0, false),
                    ("+Z", 2, true),
                    ("-Z", 2, false),
                ] {
                    if crate::ui::widgets::btn_small(ui, &lbl).on_hover_text(format!("Select all vertices on the {lbl} face")).clicked() {
                        select_face_verts(&mut app.panels.editor, axis, max_side);
                    }
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if crate::ui::widgets::button(
                    ui,
                    crate::ui::widgets::BtnKind::Tinted,
                    "+ Vertex",
                    None,
                    None,
                    false,
                    true,
                    true,
                )
                .on_hover_text("Insert a vertex: subdivides the selected edge (2 verts), splits the selected triangle (3+ verts), or subdivides the longest edge on the selected vertex")
                .clicked()
                {
                    add_vertex_to_selected(&mut app.panels.editor);
                }
                if crate::ui::widgets::button(
                    ui,
                    crate::ui::widgets::BtnKind::Destructive,
                    "Delete vertex",
                    None,
                    None,
                    false,
                    sel_v > 0,
                    true,
                )
                .on_hover_text("Remove the selected vertex(es) and any triangles using them (Ctrl+Z to undo)")
                .clicked()
                {
                    delete_selected_vertices(&mut app.panels.editor);
                }
            });

            if !app.panels.editor.collision_verts.is_empty()
                && let Some(mut center) = active_pivot(&app.panels.editor)
            {
                let before_c = center;
                ui.label(theme::dim_label(if app.panels.editor.collision_verts.len() == 1 {
                    "Vertex position"
                } else {
                    "Group center (drag to move group)"
                }));
                if crate::ui::widgets::vec3_drag(ui, &mut center, 0.05, " m") {
                    let delta = [center[0] - before_c[0], center[1] - before_c[1], center[2] - before_c[2]];
                    let verts = app.panels.editor.collision_verts.clone();
                    for vi in verts {
                        if let Some(pos) = effective_vertex(&app.panels.editor, pick, vi) {
                            set_vertex_world(&mut app.panels.editor, pick, vi, [pos[0] + delta[0], pos[1] + delta[1], pos[2] + delta[2]]);
                        }
                    }
                }
            }
        });
    ui.add_space(6.0);
}

#[cfg(test)]
mod perf_bench {
    use super::*;
    use std::time::Instant;

    /// `cargo test --release perf_bench -- --ignored --nocapture`: level load + per-frame costs on big levels.
    #[test]
    #[ignore]
    fn level_costs() {
        let root = crate::utils::Dirs::detect().root;
        for map in ["f010_001a", "f009_001a", "f009_001b", "b002_101a"] {
            let path = root.join("game_assets/maps").join(map).join("scene.json");
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let t = Instant::now();
            let scene: Scene = serde_json::from_str(&text).unwrap();
            let parse = t.elapsed();
            let t = Instant::now();
            for _ in 0..10 {
                std::hint::black_box(scene.clone());
            }
            let clone = t.elapsed() / 10;
            let t = Instant::now();
            let obj = scene
                .background_bch
                .as_deref()
                .and_then(|b| super::super::background_obj(&root, map, b))
                .or_else(|| super::super::sibling_background(&root, map));
            let find = t.elapsed();
            let t = Instant::now();
            let mesh = obj.as_ref().and_then(|p| crate::render::mesh::load_obj(p).ok());
            let load = t.elapsed();
            let t = Instant::now();
            std::hint::black_box(mesh.clone());
            let mesh_clone = t.elapsed();
            let t = Instant::now();
            let shapes = crate::data::collision::load(&root, map).unwrap_or_default();
            let coll = t.elapsed();
            let t = Instant::now();
            std::hint::black_box(super::super::sibling_background_bch(&root, map));
            let sib = t.elapsed();
            let mut p = EditorPanel::default();
            let t = Instant::now();
            p.lights.ensure_loaded(&root, map);
            let lights = t.elapsed();
            let t = Instant::now();
            p.materials.ensure_loaded(&root, map);
            let mats = t.elapsed();
            let t = Instant::now();
            load_saved(&root, map, &mut p);
            let saved = t.elapsed();
            println!("{map}: lights.ensure_loaded {lights:?} materials.ensure_loaded {mats:?} load_saved {saved:?}");
            let tris: usize = shapes.iter().map(|s| s.triangles.len()).sum();
            p.collision_moves = vec![[0.0; 3]; shapes.len()];
            p.collision_dropped = vec![false; shapes.len()];
            p.collision_vertex_deltas = vec![BTreeMap::new(); shapes.len()];
            p.collision = Arc::new(shapes);
            let t = Instant::now();
            let n = gpu_lines(&mut p).map_or(0, |(_, l)| l.len());
            let build = t.elapsed();
            let t = Instant::now();
            std::hint::black_box(gpu_lines(&mut p));
            let cached = t.elapsed();
            println!(
                "{map}: {} objs parse {parse:?} scene.clone {clone:?} | find obj {find:?} load_obj {load:?} ({} tris) mesh.clone {mesh_clone:?} | collision load {coll:?} ({tris} tris) gpu build {build:?} ({} verts) cached {cached:?} | sibling_bch/frame {sib:?}",
                scene.objects.len(),
                mesh.as_ref().map_or(0, |m| m.triangle_count),
                n / crate::render::gpu::OVERLAY_STRIDE,
            );
        }
    }
}
