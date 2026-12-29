//! Where Play puts the hero: next to what is selected in the Level Editor, else where the view points.

use dqxi_formats::start_here::{Spot, playable};

use super::EditorPanel;
use crate::data::walk::{self, CELL, Tri, WalkResult};
use crate::math::Vec3;

/// What a level needs before the hero can be put into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lacks {
    Room,
    SpawnPoint,
    Collision,
    Map2d,
}

pub struct PlaySpot {
    pub spot: Spot,
    /// the place by name, and what the hero stands next to
    pub label: String,
}

/// As close to `want` as the hero can stand, but not closer than `gap` to `keep_off`. Floor that can be walked to counts
/// first; a closed room only when that is much closer.
fn stand(walk: &WalkResult, want: [f32; 3], keep_off: Option<([f32; 3], f32)>) -> Option<[f32; 3]> {
    let best = |nodes: &mut dyn Iterator<Item = (usize, f32)>| {
        let mut best: Option<(f32, [f32; 3])> = None;
        for (cell, y) in nodes {
            let [x, z] = walk.center(cell);
            if keep_off.is_some_and(|(p, gap)| (x - p[0]).hypot(z - p[2]) < gap && (y - p[1]).abs() < 2.0) {
                continue;
            }
            // a step up or down is further than it looks
            let mut cost = (x - want[0]).hypot(z - want[2]) + 2.0 * (y - want[1]).abs();
            if best.is_some_and(|(c, _)| cost >= c) {
                continue;
            }
            // room to stand: not at the edge of the floor
            let edge = [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|&(dx, dz)| {
                let near = walk.cell_of(x + dx as f32 * CELL * 2.0, z + dz as f32 * CELL * 2.0);
                near.is_none_or(|c| !walk.floors[c].iter().any(|f| (f - y).abs() < 0.6))
            });
            if edge {
                cost += 1.0;
            }
            if best.is_none_or(|(c, _)| cost < c) {
                best = Some((cost, [x, y, z]));
            }
        }
        best
    };
    let open = best(&mut walk.reached.iter().copied());
    let any = best(&mut walk.floors.iter().enumerate().flat_map(|(c, f)| f.iter().map(move |&y| (c, y))));
    match (open, any) {
        (Some((a, p)), Some((b, q))) => Some(if a > b + 4.0 { q } else { p }),
        (a, b) => a.or(b).map(|(_, p)| p),
    }
}

/// Where the ray meets the floor first.
fn floor_hit(tris: &[Tri], from: Vec3, to: Vec3) -> Option<[f32; 3]> {
    let dir = to.sub(from).normalized();
    let (floor, _) = walk::split(tris);
    let mut best = f32::MAX;
    for t in &floor {
        let [a, b, c] = t.map(|v| Vec3::new(v[0], v[1], v[2]));
        let (e1, e2) = (b.sub(a), c.sub(a));
        let p = dir.cross(e2);
        let det = e1.dot(p);
        if det.abs() < 1e-7 {
            continue;
        }
        let s = from.sub(a);
        let u = s.dot(p) / det;
        let q = s.cross(e1);
        let (v, d) = (dir.dot(q) / det, e2.dot(q) / det);
        if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && d > 0.0 {
            best = best.min(d);
        }
    }
    let hit = from.add(dir.scale(best));
    (best < f32::MAX).then_some([hit.x, hit.y, hit.z])
}

impl EditorPanel {
    pub fn select_object(&mut self, index: Option<usize>) {
        self.selected_object = index;
    }

    /// A level was chosen and is still being read.
    pub fn opening(&self) -> bool {
        self.selected_map.is_some() && self.scene.is_none()
    }

    /// Name of the open level.
    pub fn open_place(&self) -> Option<String> {
        self.scene.as_ref()?;
        self.selected_map.as_ref().map(|l| crate::ui::panels::level_kind::readable_level(l, false))
    }

    /// What the open level lacks in the version (3D or 2D) in front, when the hero cannot be put into it.
    pub fn no_spot(&mut self, root: &std::path::Path) -> Option<crate::ui::no_spot::NoSpot> {
        let level = self.selected_map.clone()?;
        self.scene.as_ref()?;
        let flat = self.view2d.on || crate::ui::panels::editor2d::is_only_2d(root, &level);
        let layer = playable(root, &level, flat)?;
        let rooms = dqxi_formats::level_write::Rooms::read(root);
        let room = rooms.of(&level);
        let lacks = if flat {
            (!layer).then_some(Lacks::Map2d)
        } else {
            self.ensure_layers(root);
            // a room the mod brought along itself is not in the collision shown here
            let own_room = root.join(format!("mod/romfs/3d/bg/{level}.pack")).is_file();
            // one that is only in the editor yet: Play asks to save first
            let added = self.scene.iter().flat_map(|s| &s.objects).any(|o| o.new_from.is_some() && !o.deleted);
            let no_room = room.is_none() && !own_room;
            match (self.collision.is_empty() && !own_room, layer || added) {
                _ if no_room => Some(Lacks::Room),
                (true, _) => Some(Lacks::Collision),
                (_, false) => Some(Lacks::SpawnPoint),
                _ => None,
            }
        }?;
        let place = crate::ui::panels::level_kind::readable_level(&level, false);
        let fits = rooms.of_2d_map(&level).filter(|_| lacks == Lacks::Room).map(|id| (crate::ui::panels::level_kind::readable_level(&id, false), id));
        Some(crate::ui::no_spot::NoSpot { place, lacks, fits, other: playable(root, &level, !flat) == Some(true) && (!flat || !self.collision.is_empty()) })
    }

    /// Lets the open level show another level's 3D room, in the mod.
    pub fn use_room(&mut self, root: &std::path::Path, room: &str) -> Result<(), String> {
        let level = self.selected_map.clone().ok_or("No level open")?;
        dqxi_formats::level_tools::set_room(root, &level, room)?;
        super::reload_labels(root);
        self.collision_for.clear();
        self.ensure_layers(root);
        self.reload_mesh(root);
        // the whole room in view
        if let Some(at) = self.view_floor() {
            self.camera.target = crate::math::Vec3::new(at[0], at[1], at[2]);
        }
        Ok(())
    }

    /// Adds an arrival point where the view points, on the floor.
    pub fn add_spawn_point(&mut self, root: &std::path::Path) -> Result<(), String> {
        let donor = super::donors(root).iter().find(|d| d.object.kind == "trigger").ok_or("The editor's list of objects is missing. Run Help > Setup wizard again.")?;
        self.ensure_layers(root);
        let at = self.view_floor();
        self.add_from_donor(donor)?;
        if let (Some(i), Some(at)) = (self.selected_object, at)
            && let Some(o) = self.scene.as_mut().and_then(|s| std::sync::Arc::make_mut(s).objects.get_mut(i))
        {
            o.position = at;
        }
        if let Some(scene) = self.scene.clone() {
            self.focus_selection(&scene);
        }
        Ok(())
    }

    /// The floor nearest to where the view points.
    fn view_floor(&self) -> Option<[f32; 3]> {
        let tris = super::level_tools::hero_triangles(self);
        let (eye, target) = (self.camera.eye(), self.camera.target);
        let want = floor_hit(&tris, eye, target).unwrap_or([target.x, target.y, target.z]);
        stand(&walk::check(&tris, &[]), want, None)
    }

    /// The spot in the open level; none while no level is open.
    pub fn play_spot(&self, root: &std::path::Path) -> Option<PlaySpot> {
        let level = self.selected_map.clone()?;
        let scene = self.scene.as_ref()?;
        let place = crate::ui::panels::level_kind::readable_level(&level, false);
        let flat = self.view2d.on || crate::ui::panels::editor2d::is_only_2d(root, &level);
        if flat {
            let ([x, y], next) = if self.view2d.shows(&level) { self.view2d.play_cell()? } else { super::super::editor2d::View2D::from_files(root, &level)?.play_cell()? };
            let label = next.map_or(place.clone(), |n| format!("{place}, next to {n}"));
            return Some(PlaySpot { spot: Spot { level, flat: true, at: [x as f32, y as f32, 0.0], facing: 0.0 }, label });
        }
        let tris = super::level_tools::hero_triangles(self);
        let arrivals: Vec<[f32; 3]> = scene.objects.iter().filter(|o| !o.deleted && o.kind == "trigger").map(|o| o.position).collect();
        let walk = walk::check(&tris, &arrivals);
        let chosen = self.selected_object.and_then(|i| Some((i, scene.objects.get(i)?))).filter(|(_, o)| !o.deleted);
        let (at, facing, next) = match chosen {
            Some((i, o)) => {
                let p = o.position;
                // in front of it, or right on the spot of an arrival point
                let (gap, ahead) = if o.kind == "trigger" { (0.0, 0.0) } else { (0.9, 1.25) };
                let want = [p[0] + ahead * o.rotation[1].sin(), p[1], p[2] + ahead * o.rotation[1].cos()];
                let at = stand(&walk, want, Some((p, gap))).unwrap_or(want);
                let facing = if gap > 0.0 { (p[0] - at[0]).atan2(p[2] - at[2]) } else { o.rotation[1] };
                (at, facing, Some(super::object_label(i, o)))
            }
            None => {
                let (eye, target) = (self.camera.eye(), self.camera.target);
                let want = floor_hit(&tris, eye, target).unwrap_or([target.x, target.y, target.z]);
                let at = stand(&walk, want, None).or_else(|| arrivals.first().copied()).unwrap_or(want);
                (at, (target.x - eye.x).atan2(target.z - eye.z), None)
            }
        };
        let label = next.map_or(place.clone(), |n| format!("{place}, next to {n}"));
        Some(PlaySpot { spot: Spot { level, flat: false, at, facing }, label })
    }
}
