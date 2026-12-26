//! Characters and monsters in the Level Editor viewport play their default (idle) action.
//!
//! An actor record's `pose` byte (+0x59) picks a field action from a 35-entry table in the game code (string
//! pointers at code.bin file offset 0x6A3C6C): 0 = `Nut` (neutral standing), 1 = `Sit_Loop` (emulator-proven: the
//! seated donor), 2 = `Chair_Loop`, 3 = `Bed_Loop`, ... A model has a family field pack (`3d/motion/npc002_002_fld`,
//! from `res_model3d` -> `res_skelton_param`, see `model_anim::game_motion_packs`) with the standard actions in
//! `fd_move.bxon`, and often a variant pack (`npc002_002_001_fld`) whose `fd_ptn.bxon` adds the character's own
//! extras (ExAct00.., e.g. a dancer's dances); both are ActionSequenceBin: per action name the clip sequence the game
//! plays. The action is looked up in the variant pack first, then the family pack, and the rig built from that pack. The rig comes from `dqxi_formats::rig`
//! (cached in build/rig_cache, shared with the Models panel); the posed vertices are skinned on the CPU and written
//! over the placed model's buffer. All actors with the same model and clip share one pose.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use crate::data::rig::{Rig, Skin};
use crate::render::mesh::Mesh;
use crate::ui::panels::model_anim;

/// The game's pose -> field action table (code.bin 0x6A3C6C).
const POSE_ACTIONS: [&str; 35] = [
    "Nut", "Sit_Loop", "Chair_Loop", "Bed_Loop", "Die_Loop", "Cook_Loop", "Book_Loop", "Squat_Loop", "Amaze_Loop",
    "Hand_Loop", "Talk_Loop", "Eat_Loop", "Cheer_Loop", "Wave_Loop", "Sweeping_Loop", "Plow_Loop", "Pray_Loop",
    "Wash_Loop", "Laundry_Loop", "Cry_Loop", "Fishing_Loop", "Flower_Loop", "ExAct00_Loop", "ExAct01_Loop",
    "ExAct02_Loop", "ExAct03_Loop", "ExAct04_Loop", "ExAct05_Loop", "ExAct06_Loop", "ExAct07_Loop", "ExAct08_Loop",
    "Walk", "Run", "Harp_Loop", "Baby_Loop",
];

/// The game runs skeletal animations at 30 frames per second.
const FPS: f64 = 30.0;

pub fn pose_action(pose: u32) -> &'static str {
    POSE_ACTIONS.get(pose as usize).copied().unwrap_or("Nut")
}

/// Rigs loading at once (each first load reads the files for a second or two).
const MAX_LOADING: usize = 3;

enum RigState {
    Loading,
    Ready(Arc<Rig>),
    Failed,
}

struct Posed {
    frame: i64,
    serial: u64,
    vertices: Arc<Vec<f32>>,
    vis: HashMap<String, bool>,
}

/// model -> compatible motion pack names, from `game_assets/animations/compat.json`.
struct CompatPacks {
    models: HashMap<String, usize>,
    sets: Vec<HashSet<String>>,
}

fn load_compat_packs(root: &Path) -> Option<CompatPacks> {
    #[derive(serde::Deserialize)]
    struct RawSkel {
        #[serde(default)]
        sets: HashMap<String, serde_json::Value>,
    }
    #[derive(serde::Deserialize)]
    struct RawCompat {
        models: HashMap<String, usize>,
        skeletons: Vec<RawSkel>,
    }
    let bytes = std::fs::read(root.join("game_assets").join("animations").join("compat.json")).ok()?;
    let raw: RawCompat = serde_json::from_slice(&bytes).ok()?;
    let sets = raw.skeletons.into_iter().map(|s| s.sets.into_keys().collect()).collect();
    Some(CompatPacks { models: raw.models, sets })
}

pub struct ActorAnims {
    pub enabled: bool,
    families: Option<HashMap<String, (String, u8)>>,
    compat: Option<Option<CompatPacks>>,
    /// motion pack names under 3d/motion
    packs: Option<Vec<String>>,
    /// pack -> its action sequences (name, clips), from fd_move / field
    actions: HashMap<String, Vec<(String, Vec<String>)>>,
    /// model name -> its field packs, variant first
    packs_of: HashMap<String, Vec<String>>,
    /// (model name, pack) -> rig
    rigs: HashMap<(String, String), RigState>,
    tx: Sender<((String, String), Result<Rig, String>)>,
    rx: Receiver<((String, String), Result<Rig, String>)>,
    /// draw key -> skin binding of the model mesh to its rig
    skins: HashMap<String, Skin>,
    posed: HashMap<String, Posed>,
    serial: u64,
}

impl Default for ActorAnims {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            enabled: true,
            families: None,
            compat: None,
            packs: None,
            actions: HashMap::new(),
            packs_of: HashMap::new(),
            rigs: HashMap::new(),
            tx,
            rx,
            skins: HashMap::new(),
            posed: HashMap::new(),
            serial: 0,
        }
    }
}

fn motion_dir(root: &Path) -> PathBuf {
    root.join("game_data").join("packs").join("3d").join("motion")
}

fn pack_bch(root: &Path, pack: &str) -> Option<PathBuf> {
    std::fs::read_dir(motion_dir(root).join(pack))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("bch")))
}

/// A zero-terminated string at `at`.
fn c_string(raw: &[u8], at: usize) -> Option<String> {
    let tail = raw.get(at..)?;
    let end = tail.iter().position(|&b| b == 0)?;
    Some(String::from_utf8_lossy(&tail[..end]).into_owned())
}

/// The string a decoded BXON pointer field names (`$string`, or the C string at `$ref`).
fn field_string(raw: &[u8], v: Option<&dqxi_formats::json::Py>) -> Option<String> {
    let v = v?;
    if let Some(s) = v.get("$string").and_then(|s| s.as_str()) {
        return Some(s.to_string());
    }
    let r = v.get("$ref").or_else(|| v.get("$offset"))?.as_str()?;
    c_string(raw, usize::from_str_radix(r.trim_start_matches("0x"), 16).ok()?)
}

fn items(v: Option<&dqxi_formats::json::Py>) -> Vec<&dqxi_formats::json::Py> {
    use dqxi_formats::json::Py;
    match v.and_then(|n| n.get("items")) {
        Some(Py::List(l)) => l.iter().collect(),
        Some(one @ Py::Dict(_)) => vec![one],
        _ => Vec::new(),
    }
}

/// ActionSequenceBin entries of a motion pack: (action name, clip sequence).
fn read_actions(root: &Path, pack: &str) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    for file in ["fd_ptn.bxon", "fd_move.bxon", "field.bxon"] {
        let Ok(raw) = std::fs::read(motion_dir(root).join(pack).join(file)) else { continue };
        let Ok(dec) = dqxi_formats::bxon::StructDecoder::new(&raw) else { continue };
        let Ok(doc) = dec.decode() else { continue };
        for it in items(doc.get("root").and_then(|r| r.get("+0x00"))) {
            let Some(name) = field_string(&raw, it.get("+0x30")) else { continue };
            let clips: Vec<String> = items(it.get("+0x08")).into_iter().filter_map(|c| field_string(&raw, c.get("+0x00"))).collect();
            if !clips.is_empty() {
                out.push((name, clips));
            }
        }
    }
    out
}

impl ActorAnims {
    /// The motion packs of a model that actually fit its skeleton (variant before family; `_fld` before `_btl`).
    /// Filters against `compat.json` so high-poly monster models (`_h`) whose `_fld` pack was authored for the
    /// low-poly `_l` skeleton (e.g. `m049d_h` / `m049_fld`) fall back to their compatible `_btl` pack instead
    /// of floating or tearing their wings through their belly.
    fn field_packs(&mut self, root: &Path, model: &str) -> Vec<String> {
        if let Some(p) = self.packs_of.get(model) {
            return p.clone();
        }
        let families = self.families.get_or_insert_with(|| model_anim::load_game_motion_families(root));
        let compat = self.compat.get_or_insert_with(|| load_compat_packs(root));
        let allowed: Option<&HashSet<String>> = compat
            .as_ref()
            .and_then(|c| c.models.get(model).and_then(|&i| c.sets.get(i)));
        let packs = self.packs.get_or_insert_with(|| {
            let mut v: Vec<String> =
                std::fs::read_dir(motion_dir(root)).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            v.sort();
            v
        });
        let game_packs = model_anim::game_motion_packs(families, model);
        let key = model_anim::motion_key(model);
        let mut found: Vec<String> = Vec::new();
        for suffix in ["_fld", "_btl"] {
            let mut cands: Vec<String> = game_packs.iter().filter(|p| p.ends_with(suffix)).cloned().collect();
            if let Some(ref k) = key {
                cands.extend(packs.iter().filter(|p| p.starts_with(k.as_str()) && p.ends_with(suffix)).cloned());
            }
            for c in cands {
                if packs.binary_search(&c).is_ok()
                    && allowed.map_or(true, |set| set.contains(&c))
                    && !found.contains(&c)
                {
                    found.push(c);
                }
            }
            if !found.is_empty() {
                break;
            }
        }
        self.packs_of.insert(model.to_string(), found.clone());
        found
    }

    /// The clip `action` plays in `pack` (the looping part: the last clip of the sequence).
    fn clip(&mut self, root: &Path, pack: &str, action: &str) -> Option<String> {
        let acts = self.actions.entry(pack.to_string()).or_insert_with(|| read_actions(root, pack));
        acts.iter().find(|(n, _)| n == action).and_then(|(_, clips)| clips.last().cloned())
    }

    /// Takes finished rig loads.
    pub fn poll(&mut self) {
        while let Ok((key, result)) = self.rx.try_recv() {
            self.rigs.insert(key, match result {
                Ok(rig) => RigState::Ready(Arc::new(rig)),
                Err(_) => RigState::Failed,
            });
        }
    }

    pub fn loading(&self) -> bool {
        self.rigs.values().any(|r| matches!(r, RigState::Loading))
    }

    /// The draw key and current pose of one placed model, or None to draw it unposed. `model` is the model
    /// name (e.g. `cha05504b_h`), `bch` its source file, `mesh` the loaded model.
    pub fn pose(
        &mut self,
        root: &Path,
        pool: &crate::utils::Pool,
        key: &str,
        model: &str,
        bch: &Path,
        mesh: &Arc<Mesh>,
        pose: u32,
        time: f64,
    ) -> Option<(String, u64, Arc<Vec<f32>>, HashMap<String, bool>)> {
        if !self.enabled {
            return None;
        }
        let packs = self.field_packs(root, model);
        // the pack that has the pose's action, else the neutral one, else the first pack (idle by name below)
        let mut pick: Option<(String, String)> = None;
        'find: for action in [pose_action(pose), "Nut"] {
            for p in &packs {
                if let Some(c) = self.clip(root, p, action) {
                    pick = Some((p.clone(), c));
                    break 'find;
                }
            }
        }
        let (pack, wanted_clip) = match pick {
            Some((p, c)) => (p, Some(c)),
            None => (packs.first()?.clone(), None),
        };
        let rig_key = (model.to_string(), pack.clone());
        let rig = match self.rigs.get(&rig_key) {
            Some(RigState::Ready(r)) => r.clone(),
            Some(_) => return None,
            None => {
                if self.rigs.values().filter(|r| matches!(r, RigState::Loading)).count() >= MAX_LOADING {
                    return None;
                }
                let motion_bch = pack_bch(root, &pack)?;
                self.rigs.insert(rig_key.clone(), RigState::Loading);
                let (tx, root, model, bch) = (self.tx.clone(), root.to_path_buf(), model.to_string(), bch.to_path_buf());
                pool.submit(move || {
                    let r = model_anim::load_rig(&root, &model, &pack, &bch, &motion_bch);
                    let _ = tx.send((rig_key, r));
                });
                return None;
            }
        };
        // the action's clip, else (no table, or the action is not in it) the neutral one, else any idle
        let by_name = |n: &str| rig.animations.iter().position(|a| a.name == n && !a.tracks.is_empty());
        let anim = wanted_clip
            .as_deref()
            .and_then(by_name)
            .or_else(|| rig.animations.iter().position(|a| a.name.contains("idle") && a.tracks.len() > 8))?;
        let clip = &rig.animations[anim];
        let draw_key = format!("{key}@{}", clip.name);
        let skin = self.skins.entry(draw_key.clone()).or_insert_with(|| rig.bind_to(&mesh.vertices));
        if skin.matched == 0 {
            return None;
        }
        let frames = clip.frames.max(1.0) as f64;
        let frame = ((time * FPS) % frames).floor() as i64;
        let fresh = self.posed.get(&draw_key).is_some_and(|p| p.frame == frame);
        if !fresh {
            let vertices = Arc::new(skin.pose(&rig, &rig.skin_matrices(Some(anim), frame as f32)));
            let vis = rig.vis_overrides(Some(anim), frame as f32);
            self.serial += 1;
            self.posed.insert(draw_key.clone(), Posed { frame, serial: self.serial, vertices, vis });
        }
        let p = &self.posed[&draw_key];
        Some((draw_key, p.serial, p.vertices.clone(), p.vis.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pose_table() {
        assert_eq!(pose_action(0), "Nut");
        assert_eq!(pose_action(1), "Sit_Loop");
        assert_eq!(pose_action(2), "Chair_Loop");
        assert_eq!(pose_action(34), "Baby_Loop");
        assert_eq!(pose_action(255), "Nut");
    }

    /// The action tables of a real NPC pack decode to the clips seen in the files.
    #[test]
    fn npc_pack_actions() {
        let root = crate::utils::Dirs::detect().root;
        if !motion_dir(&root).join("npc001_001_fld").is_dir() {
            return;
        }
        let acts = read_actions(&root, "npc001_001_fld");
        let get = |n: &str| acts.iter().find(|(a, _)| a == n).map(|(_, c)| c.clone());
        assert_eq!(get("Nut"), Some(vec!["cblm_idle0".to_string()]));
        assert_eq!(get("Sit_Loop"), Some(vec!["cblm_sit_2l".to_string()]));
        assert_eq!(get("Talk_Normal"), Some(vec!["cblm_tlk_nl_1".to_string(), "cblm_tlk_nl_2l".to_string()]));
    }

    #[test]
    fn high_poly_monster_falls_back_to_compatible_btl_pack() {
        let root = crate::utils::Dirs::detect().root;
        if !root.join("game_assets/animations/compat.json").is_file() {
            return;
        }
        let mut aa = ActorAnims::default();
        let packs = aa.field_packs(&root, "m049d_h");
        assert!(packs.iter().any(|p| p == "m049_btl"), "expected m049_btl for m049d_h, got {packs:?}");
        assert!(!packs.iter().any(|p| p == "m049_fld"), "incompatible m049_fld must be skipped, got {packs:?}");
    }
}

