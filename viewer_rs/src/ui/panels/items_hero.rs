//! A party member holding the item, for the Items editor's "Look in 3D": the character model posed with
//! the idle clip of a motion pack, and the weapon / shield model placed on the bone the game attaches
//! equipment to (`R_Weapon` / `Shield`, the node names the game code looks up).
//!
//! The battle stance comes from the weapon type's battle motion pack (`pc001_001_swd` for swords ...).
//! Walking around, the game carries the sheathed field copy on the hero's back; where exactly it mounts is
//! not decoded, so that view places it with a fixed offset from `Spine03` and says so.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use crate::data::rig::{PoseFrame, Rig, Skin, M43};
use crate::render::mesh::Mesh;

/// Where the item goes on the character.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mount {
    /// on a bone, as the game attaches it
    Bone(&'static str),
    /// on the back (field copy of a weapon; approximate)
    Back,
    /// no character: the item itself is the posed model
    Origin,
    /// no item: the character alone
    Nothing,
}

/// One way to show a character: model, motion pack, clip, mount.
#[derive(Clone, PartialEq, Debug)]
pub struct Stance {
    pub model: String,
    pub who: &'static str,
    pub pack: String,
    /// optional separate motion pack for the item's own bones (e.g. whips coiled in field view)
    pub item_pack: Option<String>,
    pub clip: &'static str,
    pub mount: Mount,
    /// shown under the viewport
    pub note: String,
    /// the model's BCH and its version when it is not one of the game's (`model` is only a cache name then)
    pub bch: Option<(PathBuf, u64)>,
}

/// A party member the preview can pose: model, motion-pack prefix and the battle stances that exist for it
/// (`<base>_<suffix>` packs with a `cbhm_idle0` clip; `<base>_fld` holds the field idle `cblm_idle0`).
/// Models told apart by their textures and size: cha09000a is the 1.24-unit child in red (Veronica),
/// cha05000a carries the harp (Serena), cha01003a is the tall bearded knight (Hendrik).
pub struct Member {
    pub name: &'static str,
    /// syscmn/item `equip_mask` bits
    pub bits: u16,
    pub model: &'static str,
    pub base: &'static str,
    pub stances: &'static [&'static str],
}

pub const PARTY: &[Member] = &[
    Member { name: "Hero", bits: 0x001, model: "cha01000a_h", base: "pc001_001", stances: &["swd", "2swd"] },
    Member { name: "Erik", bits: 0x002, model: "cha01001a_h", base: "pc001_002", stances: &["swd", "dgr", "boo", "2swd"] },
    Member { name: "Veronica", bits: 0x004, model: "cha09000a_h", base: "pc003_001", stances: &["rod", "whp"] },
    Member { name: "Serena", bits: 0x008 | 0x100, model: "cha05000a_h", base: "pc002_001", stances: &["rod", "stk", "spr", "whp"] },
    Member { name: "Sylvando", bits: 0x010, model: "cha01002a_h", base: "pc001_004", stances: &["swd", "dgr", "whp", "2swd"] },
    Member { name: "Rab", bits: 0x020, model: "cha14000a_h", base: "pc006_001", stances: &["rod", "clw"] },
    Member { name: "Jade", bits: 0x040, model: "cha05001a_h", base: "pc002_002", stances: &["clw", "spr"] },
    Member { name: "Hendrik", bits: 0x080, model: "cha01003a_h", base: "pc001_003", stances: &["swd", "axe", "2swd"] },
];

/// The motion-pack suffix of a weapon kind (syscmn/item `item_kind` 11..=20).
fn weapon_suffix(kind: i64) -> Option<&'static str> {
    Some(match kind {
        11 => "swd",
        12 => "dgr",
        13 => "axe",
        14 => "rod",
        15 => "boo",
        16 => "2swd",
        17 => "clw",
        18 => "spr",
        19 => "whp",
        20 => "stk",
        _ => return None,
    })
}

/// Who to show an item on: among the members allowed to equip it (`equip_mask`), the first with a battle
/// stance for the weapon type; an item only one member can equip always goes on that member.
pub fn pick_member(kind: i64, mask: u16) -> usize {
    let mut allowed: Vec<usize> = (0..PARTY.len()).filter(|&i| mask & PARTY[i].bits != 0).collect();
    if allowed.is_empty() {
        allowed = (0..PARTY.len()).collect();
    }
    let suffix = weapon_suffix(kind);
    allowed.iter().copied().find(|&i| suffix.is_some_and(|s| PARTY[i].stances.contains(&s))).unwrap_or(allowed[0])
}

/// The members allowed to equip an item, in party order.
pub fn equippers(mask: u16) -> Vec<usize> {
    (0..PARTY.len()).filter(|&i| mask & PARTY[i].bits != 0).collect()
}

/// The battle stance of `member` holding an item of `kind` (weapons 11..=20, shields 21/22).
pub fn battle_stance(kind: i64, member: usize) -> Option<Stance> {
    if !(11..=22).contains(&kind) {
        return None;
    }
    let m = PARTY.get(member)?;
    let suffix = weapon_suffix(kind);
    let (stance, note) = match suffix {
        Some(s) if m.stances.contains(&s) => (s, String::new()),
        Some(_) => (m.stances[0], format!("{} has no battle stance for this weapon type in the motion files; shown in their default stance.", m.name)),
        None => (m.stances[0], String::new()),
    };
    let mount = if suffix.is_none() { Mount::Bone("Shield") } else { Mount::Bone("R_Weapon") };
    Some(Stance { model: m.model.to_string(), who: m.name, pack: format!("{}_{stance}", m.base), item_pack: None, clip: "cbhm_idle0", mount, note, bch: None })
}

/// The item on its own, posed by a clip of a character motion pack that animates its bones
/// (whips coil with `wbhm_idle0` from a `*_whp` pack instead of the straight bind shape).
pub fn solo_stance(pack: String) -> Stance {
    Stance { model: String::new(), who: "", pack, item_pack: None, clip: "wbhm_idle0", mount: Mount::Origin, note: String::new(), bch: None }
}

/// Walking around: the member's field idle, a weapon on the back, a shield on the arm.
pub fn field_stance(kind: i64, member: usize, has_field_model: bool) -> Option<Stance> {
    let m = PARTY.get(member)?;
    let (mount, note) = match kind {
        11..=20 => {
            let note = if has_field_model {
                "Where the game mounts the sheathed copy on the back is not decoded; this placement is approximate."
            } else {
                "No separate field model; showing the battle model on the back (placement is approximate)."
            };
            (Mount::Back, note)
        }
        21 | 22 => (Mount::Bone("Shield"), ""),
        _ => return None,
    };
    let item_pack = (kind == 19).then(|| {
        battle_stance(kind, member)
            .map(|s| s.pack)
            .filter(|p| p.ends_with("_whp"))
            .unwrap_or_else(|| "pc003_001_whp".to_string())
    });
    Some(Stance { model: m.model.to_string(), who: m.name, pack: format!("{}_fld", m.base), item_pack, clip: "cblm_idle0", mount, note: note.to_string(), bch: None })
}

/// The item's own skeleton: weapon BCH files carry bones and clips (`wbhm_base`; whips add
/// clips for their bones in the character's motion pack, e.g. `wbhm_idle0` in `pc003_001_whp`). The exported
/// OBJ is the unposed bind shape, which for a whip is a long straight line.
struct ItemRig {
    mesh: Arc<Mesh>,
    rig: Rig,
    skin: Skin,
    anim: Option<usize>,
}

struct Loaded {
    item: Option<ItemRig>,
    mesh: Arc<Mesh>,
    mesh_id: u64,
    rig: Arc<Rig>,
    skin: Skin,
    anim: Option<usize>,
    bone: Option<usize>,
    spine: Option<usize>,
}

#[derive(Default)]
pub struct HeroPreview {
    key: String,
    rx: Option<Receiver<(String, Result<Loaded, String>)>>,
    loaded: Option<Loaded>,
    pub error: Option<String>,
    pub loading: bool,
    serial: u64,
    mount: Option<Mount>,
}

/// What to draw this frame: the posed character and the matrix for the item on it.
pub struct HeroFrame {
    pub mesh_id: u64,
    pub mesh: Arc<Mesh>,
    pub pose: PoseFrame,
    pub attach: [f32; 16],
    /// the item mesh posed by its own clip, with the clip's part visibility (None: draw the plain model)
    pub item: Option<(Arc<Mesh>, u64, Arc<Vec<f32>>, std::collections::HashMap<String, bool>)>,
    /// the main mesh is the item itself (`solo_stance`): draw nothing on top
    pub solo: bool,
}

fn motion_bch(root: &Path, pack: &str) -> Option<PathBuf> {
    let dir = root.join("game_data/packs/3d/motion").join(pack);
    std::fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "bch"))
}

impl HeroPreview {
    /// `item`: the item's model file name and its exported OBJ, posed with the item's own clip.
    pub fn request(&mut self, root: &Path, obj: Option<PathBuf>, stance: &Stance, item: Option<(String, PathBuf)>) {
        let key = format!(
            "{}|{}|{}|{}|{}|{}",
            stance.model,
            stance.bch.as_ref().map_or(0, |b| b.1),
            stance.pack,
            stance.clip,
            stance.item_pack.as_deref().unwrap_or(""),
            item.as_ref().map(|i| i.0.as_str()).unwrap_or("")
        );
        if self.mount != Some(stance.mount)
            && let Some(l) = self.loaded.as_mut()
        {
            l.bone = None;
        }
        self.mount = Some(stance.mount);
        if self.key == key {
            return;
        }
        self.key = key.clone();
        self.loaded = None;
        self.error = None;
        let solo = stance.model.is_empty();
        let model: String = if solo { item.as_ref().map(|i| i.0.clone()).unwrap_or_default() } else { stance.model.clone() };
        let obj = if solo { item.as_ref().map(|i| i.1.clone()) } else { obj };
        let Some(obj) = obj else {
            self.loading = false;
            self.rx = None;
            self.error = Some(format!("{model} has no exported 3D files (run the asset export)"));
            return;
        };
        let item = if solo { None } else { item };
        let model_bch = stance.bch.clone().map(|b| b.0).unwrap_or_else(|| root.join("game_data/packs/3d/model").join(&model).join(format!("{model}.bch")));
        let Some(motion) = motion_bch(root, &stance.pack) else {
            self.loading = false;
            self.error = Some(format!("motion pack {} is not extracted", stance.pack));
            return;
        };
        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.loading = true;
        let (root, pack, item_pack, clip) = (root.to_path_buf(), stance.pack.clone(), stance.item_pack.clone(), stance.clip);
        std::thread::spawn(move || {
            let res = (|| {
                let mesh = crate::render::mesh::load_obj(&obj)?;
                let rig = super::model_anim::load_rig(&root, &model, &pack, &model_bch, &motion)?;
                let skin = rig.bind_to(&mesh.vertices);
                if skin.matched * 2 < skin.total() {
                    return Err(format!("the rig of {model} does not fit its exported mesh"));
                }
                let anim = rig.anim_index(clip);
                let bone = None;
                // the item's own rig; any failure just leaves the item unposed
                let item = item.and_then(|(name, iobj)| {
                    let bch = root.join("game_data/packs/3d/model").join(&name).join(format!("{name}.bch"));
                    let imesh = crate::render::mesh::load_obj(&iobj).ok()?;
                    // the stance's motion pack (or whip battle pack in field view) animates the weapon's bones (`wbhm_idle0`, whips only)
                    let ipack = item_pack.as_deref().unwrap_or(&pack);
                    let imotion = item_pack.as_deref().and_then(|p| motion_bch(&root, p)).unwrap_or_else(|| motion.clone());
                    let irig = super::model_anim::load_rig(&root, &name, ipack, &bch, &imotion).ok()?;
                    let ianim = Some(irig.anim_index("wbhm_idle0")?);
                    let iskin = irig.bind_to(&imesh.vertices);
                    if iskin.matched * 2 < iskin.total() {
                        return None;
                    }
                    Some(ItemRig { mesh: Arc::new(imesh), rig: irig, skin: iskin, anim: ianim })
                });
                Ok(Loaded { item, mesh: Arc::new(mesh), mesh_id: crate::render::gpu::next_mesh_id(), skin, anim, bone, spine: rig.bone_index("Spine03"), rig: Arc::new(rig) })
            })();
            let _ = tx.send((key, res));
        });
    }

    fn poll(&mut self) {
        let Some((key, res)) = self.rx.as_ref().and_then(|rx| rx.try_recv().ok()) else { return };
        if key != self.key {
            return;
        }
        self.rx = None;
        self.loading = false;
        match res {
            Ok(l) => self.loaded = Some(l),
            Err(e) => self.error = Some(e),
        }
    }

    /// The character at time `t` (seconds), with the attach matrix for the item.
    pub fn frame(&mut self, t: f64) -> Option<HeroFrame> {
        self.poll();
        let mount = self.mount?;
        // the item on its own holds the clip's first frame: a still default pose, no animation
        let t = if mount == Mount::Origin { 0.0 } else { t };
        let l = self.loaded.as_mut()?;
        let frames = l.anim.and_then(|a| l.rig.animations.get(a)).map(|a| a.frames.max(1.0)).unwrap_or(1.0);
        let frame = ((t * super::model_anim::FPS as f64) % frames as f64) as f32;
        let skin = l.rig.skin_matrices(l.anim, frame);
        let world = l.rig.world_matrices(l.anim, frame);
        let verts = l.skin.pose(&l.rig, &skin);
        self.serial += 1;
        let pose = PoseFrame { serial: self.serial, vertices: Arc::new(verts), vis: Arc::new(l.rig.vis_overrides(l.anim, frame)) };
        let mut missing = None;
        let attach = match mount {
            Mount::Bone(name) => {
                if l.bone.is_none() {
                    l.bone = l.rig.bone_index(name);
                    if l.bone.is_none() {
                        missing = Some(name);
                    }
                }
                l.bone.and_then(|b| world.get(b)).map(to16).unwrap_or(IDENTITY16)
            }
            Mount::Back => back_mount(l.spine.and_then(|s| world.get(s))),
            Mount::Origin | Mount::Nothing => IDENTITY16,
        };
        let item = l.item.as_ref().map(|it| {
            let frames = it.anim.and_then(|a| it.rig.animations.get(a)).map(|a| a.frames.max(1.0)).unwrap_or(1.0);
            let f = ((t * super::model_anim::FPS as f64) % frames as f64) as f32;
            let m = it.rig.skin_matrices(it.anim, f);
            (it.mesh.clone(), self.serial, Arc::new(it.skin.pose(&it.rig, &m)), it.rig.vis_overrides(it.anim, f))
        });
        let out = HeroFrame { mesh_id: l.mesh_id, mesh: l.mesh.clone(), pose, attach, item, solo: matches!(mount, Mount::Origin | Mount::Nothing) };
        if let Some(name) = missing {
            self.error = Some(format!("this skeleton has no {name} bone, so the item is not placed on it"));
        }
        Some(out)
    }
}

const IDENTITY16: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// Row-vector 4x3 (three basis rows, then translation) to the renderer's 4x4 layout.
fn to16(m: &M43) -> [f32; 16] {
    [m[0], m[1], m[2], 0.0, m[3], m[4], m[5], 0.0, m[6], m[7], m[8], 0.0, m[9], m[10], m[11], 1.0]
}

/// The sheathed weapon across the back: grip above the right shoulder, blade down toward the left hip,
/// flat against the back. The character faces +Z with its left side at +X.
fn back_mount(spine: Option<&M43>) -> [f32; 16] {
    let base = spine.map(|m| [m[9], m[10], m[11]]).unwrap_or([0.0, 1.05, 0.0]);
    let origin = [base[0] - 0.16, base[1] + 0.14, base[2] - 0.17];
    // model +Z (pommel to tip) points down and to the left
    let len = (0.45f32 * 0.45 + 0.89 * 0.89).sqrt();
    let z = [0.45 / len, -0.89 / len, 0.0];
    let x = [0.89 / len, 0.45 / len, 0.0];
    let y = [0.0, 0.0, -1.0];
    [x[0], x[1], x[2], 0.0, y[0], y[1], y[2], 0.0, z[0], z[1], z[2], 0.0, origin[0], origin[1], origin[2], 1.0]
}
