//! Animation player for the model viewport: pick a motion file, pick one of its
//! skeletal animations and play it. The skeleton, skin weights and per-frame bone
//! matrices come from `SpicaRef rig` (see `data/rig.rs`); skinning runs on the CPU
//! and the posed vertices are streamed into the already uploaded mesh.
//!
//! Only the motion packs and clips that actually work on the model's rig are listed:
//! `game_assets/animations/compat.json` (`dqxi anim-compat`, from `SpicaRef compat`)
//! says, per distinct skeleton, which sets and clips pose it correctly.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use eframe::egui;
use rayon::prelude::*;

use crate::data::rig::{PoseFrame, Rig, Skin};
use crate::math::Vec3;
use crate::render::mesh::{Bounds, Mesh, STRIDE};
use crate::theme;
use crate::ui::icons::{self, Icon};
use crate::utils::Pool;

/// The game runs its skeletal animations at 30 frames per second.
pub(crate) const FPS: f32 = 30.0;
/// Debounce before invoking `SpicaRef` for an uncached motion (so rapid arrow-key
/// scrolling does not spawn one conversion per row). Cached rigs load immediately.
const AUTO_LOAD_DELAY: f64 = 0.12;

pub struct Motion {
    pub name: String,
    /// compat.json set key (motion folder, or "cs/<path>")
    pub set: String,
    pub bch: PathBuf,
    /// clips of this pack that work on the current rig (None: all of them)
    pub only: Option<HashSet<String>>,
}

/// Bump when `SpicaRef rig` output changes, so stale files in build/rig_cache are not reused.
const RIG_CACHE_VERSION: u32 = 5;

/// game_assets/animations/compat.json: model -> skeleton -> working sets/clips.
struct Compat {
    models: HashMap<String, usize>,
    sets: Vec<Vec<(String, Option<HashSet<String>>)>>,
}

fn load_compat(root: &Path) -> Option<Compat> {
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
    let sets = raw
        .skeletons
        .into_iter()
        .map(|sk| {
            sk.sets
                .into_iter()
                .map(|(name, clips)| {
                    let only = clips
                        .as_array()
                        .map(|a| a.iter().filter_map(|c| c.as_str().map(str::to_string)).collect());
                    (name, only)
                })
                .collect()
        })
        .collect();
    Some(Compat { models: raw.models, sets })
}

fn rig_cache_file(root: &Path, model: &str, motion_name: &str) -> PathBuf {
    let tag: String = motion_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect();
    root.join("build")
        .join("rig_cache")
        .join(format!("{model}__{tag}__v{RIG_CACHE_VERSION}.bin"))
}

pub struct AnimPlayer {
    /// every pack under 3d/motion (scanned once)
    all_motions: Option<Vec<Motion>>,
    compat: Option<Option<Compat>>,
    /// the packs that work on the current model
    motions: Option<Vec<Motion>>,
    motion: Option<usize>,
    motion_filter: String,
    anim_filter: String,
    rig: Option<Arc<Rig>>,
    skin: Option<Skin>,
    skin_mesh: u64,
    anim: Option<usize>,
    time: f32,
    pub playing: bool,
    speed: f32,
    looping: bool,
    rx: Receiver<(u64, Result<Rig, String>)>,
    token: u64,
    loading: bool,
    status: String,
    posed: Option<PoseFrame>,
    serial: u64,
    dirty: bool,
    /// context time at which the suggested motion should load
    auto_at: Option<f64>,
    suggested: Vec<usize>,
    /// the loaded pack came from `suggested` automatically: if it has no idle clip, try the next suggested
    /// pack (NPC-rig bosses such as Krystalinda: npc001_001_btl holds only cbhb_aim_* overlays, the idle is
    /// in npc001_001_fld)
    auto_chain: bool,
    /// next suggested pack to load once `poll` found no idle in the current one
    auto_next: Option<usize>,
    model: String,
    model_bch: Option<PathBuf>,
    /// clips of the loaded pack that work on this rig (None: all)
    only: Option<HashSet<String>>,
    /// result of a running "Export .glb" job
    export_rx: Option<Receiver<String>>,
    /// the viewport still shows an animated pose that must be replaced by the bind pose
    restore: bool,
    /// res_model3d -> res_skelton_param motion packs (loaded once)
    game_families: Option<HashMap<String, (String, u8)>>,
    /// cached union AABB across the active animation clip: ((skin_mesh, anim), bounds)
    anim_bounds: Option<((u64, Option<usize>), Bounds)>,
}

impl Default for AnimPlayer {
    fn default() -> Self {
        Self {
            all_motions: None,
            compat: None,
            motions: None,
            motion: None,
            motion_filter: String::new(),
            anim_filter: String::new(),
            rig: None,
            skin: None,
            skin_mesh: 0,
            anim: None,
            time: 0.0,
            playing: false,
            speed: 1.0,
            looping: true,
            rx: channel().1,
            token: 0,
            loading: false,
            status: String::new(),
            posed: None,
            serial: 0,
            dirty: false,
            auto_at: None,
            suggested: Vec::new(),
            auto_chain: false,
            auto_next: None,
            model: String::new(),
            model_bch: None,
            only: None,
            export_rx: None,
            restore: false,
            game_families: None,
            anim_bounds: None,
        }
    }
}

/// Motion packs that belong to a model, from the game's naming: `m100x` uses
/// `m100_*`, `ani00001a` uses `a001_*`, `r001x` uses `r001_*`, `cha01xxx` uses `pc001_*`.
pub(crate) fn motion_key(model: &str) -> Option<String> {
    let m = model.to_ascii_lowercase();
    let digits = |s: &str, n: usize| -> Option<u32> {
        let d: String = s.chars().take_while(|c| c.is_ascii_digit()).take(n).collect();
        (d.len() == n).then(|| d.parse().ok()).flatten()
    };
    if let Some(rest) = m.strip_prefix("ani") {
        return Some(format!("a{:03}_", digits(rest, 5)?));
    }
    if let Some(rest) = m.strip_prefix("cha") {
        return Some(format!("pc{:03}_", digits(rest, 2)?));
    }
    if let Some(rest) = m.strip_prefix('m') {
        return Some(format!("m{:03}_", digits(rest, 3)?));
    }
    if let Some(rest) = m.strip_prefix('r') {
        return Some(format!("r{:03}_", digits(rest, 3)?));
    }
    None
}

/// Reads a BXON array table: (row count, file offset of row 0).
fn bxon_rows(buf: &[u8]) -> Option<(usize, usize)> {
    if buf.len() < 0x28 || &buf[..4] != b"BXON" {
        return None;
    }
    let cnt = u32::from_le_bytes(buf[0x20..0x24].try_into().ok()?) as usize;
    let rel = u32::from_le_bytes(buf[0x24..0x28].try_into().ok()?) as usize;
    Some((cnt, 0x24usize.checked_add(rel)?))
}

/// String behind a self-relative u32 pointer at `pos`.
fn bxon_str(buf: &[u8], pos: usize) -> Option<String> {
    let rel = u32::from_le_bytes(buf.get(pos..pos + 4)?.try_into().ok()?) as usize;
    let at = pos.checked_add(rel)?;
    let tail = buf.get(at..)?;
    let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
    Some(String::from_utf8_lossy(&tail[..end]).into_owned())
}

/// The game's own model -> motion pack assignment.
/// `gamecmn/res_model3d.bxon` rows are 12 bytes: +0 code ("cha05504"), +4 u8 index into
/// `gamecmn/res_skelton_param.bxon` (motion family, e.g. "npc002_002"), +5 u8 variant pack
/// (`<family>_<variant:03>_*`, 0 = family pack only). A zero u16 at +4 is the generic default
/// (also on the party members, whose real packs are pcNNN_*), so those are left out.
/// Key: lower-case model code without the a/b/c variant letter.
pub(crate) fn load_game_motion_families(root: &Path) -> HashMap<String, (String, u8)> {
    let mut out = HashMap::new();
    let packs = root.join("game_data").join("packs").join("gamecmn");
    let (Ok(m3d), Ok(skel)) = (std::fs::read(packs.join("res_model3d.bxon")), std::fs::read(packs.join("res_skelton_param.bxon"))) else {
        return out;
    };
    let (Some((cnt_s, start_s)), Some((cnt_m, start_m))) = (bxon_rows(&skel), bxon_rows(&m3d)) else {
        return out;
    };
    let families: Vec<String> = (0..cnt_s).map(|i| bxon_str(&skel, start_s + i * 8).unwrap_or_default()).collect();
    for i in 0..cnt_m {
        let off = start_m + i * 12;
        let (Some(code), Some(&fam), Some(&var)) = (bxon_str(&m3d, off), m3d.get(off + 4), m3d.get(off + 5)) else {
            continue;
        };
        if fam == 0 && var == 0 {
            continue;
        }
        if let Some(f) = families.get(fam as usize).filter(|f| !f.is_empty()) {
            out.insert(code.to_ascii_lowercase(), (f.clone(), var));
        }
    }
    out
}

/// "cha05504b_h" -> "cha05504": model code as `res_model3d` lists it.
fn model_code_stem(model: &str) -> String {
    let m = model.to_ascii_lowercase();
    let m = m.split('_').next().unwrap_or(&m).to_string();
    let digits_end = m.char_indices().filter(|(_, c)| c.is_ascii_digit()).map(|(i, _)| i + 1).next_back().unwrap_or(m.len());
    m[..digits_end].to_string()
}

/// Motion packs the game itself loads for `model`, best first (battle variant, battle family,
/// field variant, field family), or empty when the table has no specific entry.
pub(crate) fn game_motion_packs(families: &HashMap<String, (String, u8)>, model: &str) -> Vec<String> {
    let Some((fam, var)) = families.get(&model_code_stem(model)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for kind in ["btl", "fld", "ui2"] {
        if *var != 0 {
            out.push(format!("{fam}_{var:03}_{kind}"));
        }
        out.push(format!("{fam}_{kind}"));
    }
    out
}

fn scan_motions(root: &Path) -> Vec<Motion> {
    let dir = root.join("game_data").join("packs").join("3d").join("motion");
    let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
    let dirs: Vec<(String, PathBuf)> = entries
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    let mut out: Vec<Motion> = dirs
        .into_par_iter()
        .filter_map(|(name, path)| {
            let bch = std::fs::read_dir(&path).ok()?.flatten().find_map(|e| {
                let fname = e.file_name();
                Path::new(&fname)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("bch"))
                    .then(|| e.path())
            })?;
            Some(Motion { set: name.clone(), name, bch, only: None })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn file_stamp(p: &Path) -> Option<(u64, u128)> {
    let m = std::fs::metadata(p).ok()?;
    let ns = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((m.len(), ns))
}

/// Extract the first `.bch` member from `mod/romfs/<pack_rel>` into a cached preview path under
/// `build/mod_preview/` so the 3D animation player previews freshly imported/modded models and
/// motion packs instead of retail `game_data/packs/`.
pub(crate) fn mod_bch_from_pack(root: &Path, pack_rel: &str) -> Option<PathBuf> {
    let pack_path = root.join("mod").join("romfs").join(pack_rel);
    let (size, ns) = file_stamp(&pack_path)?;
    let stem = pack_rel.strip_suffix(".pack").unwrap_or(pack_rel);
    let cache_dir = root.join("build").join("mod_preview").join(stem);
    let stamp_file = cache_dir.join(".stamp");
    let want_stamp = format!("{size}:{ns}");
    if let Ok(saved) = std::fs::read_to_string(&stamp_file)
        && let Some((st, fname)) = saved.split_once('\n')
        && st == want_stamp
    {
        let cached = cache_dir.join(fname.trim());
        if cached.is_file() {
            return Some(cached);
        }
    }
    let bytes = std::fs::read(&pack_path).ok()?;
    let pk = dqxi_formats::pack::Pack::parse(&bytes).ok()?;
    let entry = pk.entries.iter().find(|e| e.name.to_ascii_lowercase().ends_with(".bch"))?;
    let out = cache_dir.join(&entry.name);
    std::fs::create_dir_all(&cache_dir).ok()?;
    std::fs::write(&out, pk.data(entry)).ok()?;
    let _ = std::fs::write(&stamp_file, format!("{want_stamp}\n{}", entry.name));
    Some(out)
}

fn cache_fresh(cache: &Path, model_bch: &Path, motion_bch: &Path) -> bool {
    let Ok(cm) = std::fs::metadata(cache).and_then(|m| m.modified()) else {
        return false;
    };
    let newer_than = |src: &Path| {
        std::fs::metadata(src)
            .and_then(|m| m.modified())
            .is_ok_and(|t| cm >= t)
    };
    newer_than(model_bch) && newer_than(motion_bch)
}

/// The skeleton, skin weights and clips of `motion_bch` bound to `model_bch`, from `SpicaRef rig`
/// (cached in build/rig_cache per model and motion pack). Blocking: run it on the pool.
pub(crate) fn load_rig(root: &Path, model: &str, motion_name: &str, model_bch: &Path, motion_bch: &Path) -> Result<Rig, String> {
    let out = rig_cache_file(root, model, motion_name);
    if !cache_fresh(&out, model_bch, motion_bch) {
        let exe = dqxi_formats::anim_compat::spica_exe(root);
        if !exe.is_file() {
            return Err("build tools/spica_ref first: dotnet build tools/spica_ref -c Release".to_string());
        }
        std::fs::create_dir_all(out.parent().unwrap()).map_err(|e| e.to_string())?;
        let tmp = out.with_extension("tmp");
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg("rig").arg(model_bch).arg(motion_bch).arg(&tmp);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let output = cmd.output().map_err(|e| format!("cannot run SpicaRef: {e}"))?;
        if !output.status.success() || !tmp.is_file() {
            let _ = std::fs::remove_file(&tmp);
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
        std::fs::rename(&tmp, &out).map_err(|e| e.to_string())?;
    }
    Rig::load(&out)
}

impl AnimPlayer {
    /// A different model was loaded: drop the rig and pose, remember what to suggest.
    pub fn model_changed(&mut self, root: &Path, name: &str, model_bch: Option<PathBuf>, now: f64) {
        self.rig = None;
        self.skin = None;
        self.anim = None;
        self.anim_bounds = None;
        self.time = 0.0;
        self.playing = false;
        self.posed = None;
        self.restore = false;
        self.loading = false;
        self.auto_chain = false;
        self.auto_next = None;
        self.token = self.token.wrapping_add(1);
        self.model = name.to_string();
        self.model_bch = model_bch;
        let all = self.all_motions.get_or_insert_with(|| scan_motions(root));
        let compat = self.compat.get_or_insert_with(|| load_compat(root));
        let stem = self
            .model_bch
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.to_string());
        let mut motions: Vec<Motion> = match compat {
            Some(c) => match c.models.get(&stem).and_then(|&i| c.sets.get(i)) {
                Some(sets) => sets
                    .iter()
                    .filter_map(|(set, only)| {
                        let bch = match set.strip_prefix("cs/") {
                            Some(rel) => root.join("game_data").join("packs").join(format!("{rel}.bch")),
                            None => all.iter().find(|m| &m.name == set)?.bch.clone(),
                        };
                        let name = match set.strip_prefix("cs/") {
                            Some(r) if r.contains("/cs/") => format!("cutscene: {}", r.rsplit('/').next().unwrap_or(r)),
                            Some(r) => format!("in file: {r}"),
                            None => set.clone(),
                        };
                        Some(Motion { name, set: set.clone(), bch, only: only.clone() })
                    })
                    .collect(),
                None => Vec::new(),
            },
            // no compat table yet: offer everything, unverified
            None => all.iter().map(|m| Motion { name: m.name.clone(), set: m.set.clone(), bch: m.bch.clone(), only: None }).collect(),
        };
        // Always include the model's own motion packs (from res_model3d or mNNN_*/aNNN_*/rNNN_*/pcNNN_*)
        // even when compat.json's heuristic excluded them (e.g. Headless hunter m099_btl, Smog m101_btl).
        let families = self.game_families.get_or_insert_with(|| load_game_motion_families(root));
        let game_packs = game_motion_packs(families, name);
        // the game plays these packs on this model, so every clip in them is valid even when compat.json's fit
        // test rejects it (Mordegon cha01509a: npc001_001_010_btl's own cbhm_idle0 was filtered out)
        for m in &mut motions {
            if game_packs.iter().any(|p| p == &m.set) {
                m.only = None;
            }
        }
        let own_key = motion_key(name);
        for m in all.iter() {
            let is_own = game_packs.iter().any(|p| p == &m.set)
                || own_key.as_deref().is_some_and(|k| m.name.starts_with(k));
            if is_own && !motions.iter().any(|x| x.set == m.set) {
                motions.push(Motion {
                    name: m.name.clone(),
                    set: m.set.clone(),
                    bch: m.bch.clone(),
                    only: None,
                });
            }
        }
        // Prefer modded motion packs from mod/romfs/3d/motion/ over retail game_data/packs/
        // so freshly imported monster/character clips preview immediately without restarting.
        for m in &mut motions {
            if !m.set.starts_with("cs/")
                && let Some(mod_bch) = mod_bch_from_pack(root, &format!("3d/motion/{}.pack", m.set))
            {
                m.bch = mod_bch;
            }
        }
        self.status = match (compat.is_some(), motions.is_empty()) {
            (false, _) => "game_assets/animations/compat.json missing (dqxi anim-compat): all packs listed, unverified".into(),
            (true, true) => "no animation works on this rig".into(),
            (true, false) => format!("{} motion packs work on this rig", motions.len()),
        };
        // The game's own assignment (res_model3d -> res_skelton_param) wins: NPC-rig bosses such as
        // cha05504 (Sinderella) use npc002_002_002_*, which the pcNNN name guess below cannot find.
        let game_pref: Vec<usize> =
            game_packs.iter().filter_map(|p| motions.iter().position(|m| &m.set == p)).collect();
        if !game_pref.is_empty() {
            let delay = if rig_cache_file(root, &self.model, &motions[game_pref[0]].name).is_file() {
                0.0
            } else {
                AUTO_LOAD_DELAY
            };
            self.suggested = game_pref;
            self.motion = None;
            self.motions = Some(motions);
            self.auto_at = Some(now + delay);
            return;
        }
        self.suggested = match motion_key(name) {
            Some(key) => motions
                .iter()
                .enumerate()
                .filter(|(_, m)| m.name.starts_with(&key))
                .map(|(i, _)| i)
                .collect(),
            None => Vec::new(),
        };
        if self.suggested.is_empty() {
            self.suggested = (0..motions.len()).filter(|&i| !motions[i].set.starts_with("cs/")).take(1).collect();
        }
        // High-poly battle monster models (m*_h) are rigged for *_btl packs;
        // field packs (*_fld) are authored for *_l and can have inverted root bones (e.g. m042a_h).
        let prefer_btl = name.starts_with('m') && name.ends_with("_h");
        self.suggested.sort_by_key(|&i| {
            let mn = &motions[i].name;
            if prefer_btl {
                if mn.ends_with("_btl") {
                    0
                } else if mn.ends_with("_ui2") {
                    1
                } else if mn.ends_with("_fld") {
                    2
                } else {
                    3
                }
            } else if mn.ends_with("_fld") {
                0
            } else if mn.ends_with("_btl") {
                1
            } else {
                2
            }
        });
        self.motion = None;
        self.auto_at = self.suggested.first().map(|&first| {
            let delay = if rig_cache_file(root, &self.model, &motions[first].name).is_file() {
                0.0
            } else {
                AUTO_LOAD_DELAY
            };
            now + delay
        });
        self.motions = Some(motions);
    }

    fn start_load(&mut self, ctx: &egui::Context, pool: &Pool, root: &Path, motion: usize) {
        let (Some(model_bch), Some(motions)) = (self.model_bch.clone(), self.motions.as_ref()) else {
            self.status = "this model has no source BCH to animate".into();
            return;
        };
        let Some(m) = motions.get(motion) else { return };
        self.motion = Some(motion);
        self.rig = None;
        self.skin = None;
        self.anim = None;
        self.anim_bounds = None;
        self.playing = false;
        self.time = 0.0;
        self.loading = true;
        self.token = self.token.wrapping_add(1);
        self.status = format!("loading {}\u{2026}", m.name);
        let (tx, rx) = channel();
        self.rx = rx;
        let token = self.token;
        let motion_bch = m.bch.clone();
        let root = root.to_path_buf();
        let model = self.model.clone();
        let motion_name = m.name.clone();
        self.only = m.only.clone();
        let ctx = ctx.clone();
        pool.submit(move || {
            let result = load_rig(&root, &model, &motion_name, &model_bch, &motion_bch);
            let _ = tx.send((token, result));
            ctx.request_repaint();
        });
    }

    /// Rigged export (`dqxi_formats::glb_export`, model sets plus `set`) -> game_assets/blender/<model>.glb
    fn start_export(&mut self, pool: &Pool, root: &Path, set: Option<String>) {
        let Some(stem) = self.model_bch.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()) else {
            return;
        };
        let (tx, rx) = channel();
        self.export_rx = Some(rx);
        self.status = format!("exporting {stem}.glb\u{2026}");
        let root = root.to_path_buf();
        pool.submit(move || {
            let opts = dqxi_formats::glb_export::Options { extra: set.into_iter().collect(), ..Default::default() };
            let msg = match dqxi_formats::glb_export::export(&root, &stem, &opts) {
                Ok((path, _)) => match super::models::open_file_in_blender(&path) {
                    Ok(()) => format!("exported {} and opened it in Blender", path.display()),
                    Err(e) => format!("exported {} ({e})", path.display()),
                },
                Err(e) => format!("export failed: {}", e.trim().lines().last().unwrap_or("")),
            };
            let _ = tx.send(msg);
        });
    }

    fn poll(&mut self) {
        let Ok((token, result)) = self.rx.try_recv() else { return };
        if token != self.token {
            return;
        }
        self.loading = false;
        match result {
            Ok(rig) => {
                let only = self.only.clone();
                let ok = move |a: &crate::data::rig::Animation| {
                    !a.tracks.is_empty() && only.as_ref().is_none_or(|o| o.contains(&a.name))
                };
                let usable = rig.animations.iter().filter(|a| ok(a)).count();
                if self.auto_chain && !rig.animations.iter().any(|a| ok(a) && a.name.contains("idle")) {
                    let pos = self.motion.and_then(|m| self.suggested.iter().position(|&s| s == m));
                    if let Some(&next) = pos.and_then(|p| self.suggested.get(p + 1)) {
                        self.auto_next = Some(next);
                    } else {
                        // no suggested pack has an idle: go back to the first and keep it
                        self.auto_chain = false;
                        if pos.is_some_and(|p| p > 0) {
                            self.auto_next = self.suggested.first().copied();
                        }
                    }
                }
                self.status = format!("{usable} of {} animations work on this rig", rig.animations.len());
                // start on a full-body clip: an idle if there is one, else the clip driving the most bones
                // (short clips like cbla_talk0 only move a few bones and are layered over another clip in game)
                self.anim = rig
                    .animations
                    .iter()
                    .position(|a| ok(a) && a.name.contains("idle") && a.tracks.len() > 8)
                    .or_else(|| rig.animations.iter().position(|a| ok(a) && a.name.contains("idle")))
                    .or_else(|| {
                        (0..rig.animations.len()).filter(|&i| ok(&rig.animations[i])).max_by_key(|&i| rig.animations[i].tracks.len())
                    });
                self.rig = Some(Arc::new(rig));
                self.skin_mesh = 0;
                self.time = 0.0;
                self.playing = self.anim.is_some();
                self.dirty = true;
            }
            Err(e) => self.status = format!("animation load failed: {e}"),
        }
    }

    fn animation_length(&self) -> f32 {
        self.rig
            .as_ref()
            .zip(self.anim)
            .and_then(|(r, i)| r.animations.get(i))
            .map(|a| a.frames.max(1.0))
            .unwrap_or(1.0)
    }

    fn select_animation(&mut self, anim: Option<usize>) {
        self.anim = anim;
        self.time = 0.0;
        self.dirty = true;
        if anim.is_none() {
            self.playing = false;
        }
    }

    /// Step the clock, handle keys and pose the mesh. Returns the vertex set to
    /// draw and whether the mesh must be re-uploaded to return to the bind pose.
    pub fn tick(&mut self, ctx: &egui::Context, mesh: Option<&Arc<Mesh>>, mesh_id: u64, pool: &Pool, root: &Path) -> bool {
        self.poll();
        if !self.loading && let Some(next) = self.auto_next.take() {
            self.start_load(ctx, pool, root, next);
        }
        let now = ctx.input(|i| i.time);
        if let Some(at) = self.auto_at {
            if now >= at {
                self.auto_at = None;
                if let Some(&first) = self.suggested.first()
                    && self.motion.is_none() && !self.loading {
                        self.auto_chain = true;
                        self.start_load(ctx, pool, root, first);
                    }
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(((at - now) * 1000.0) as u64 + 20));
            }
        }
        if self.loading {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if !ctx.egui_wants_keyboard_input() {
            let (space, left, right, shift) = ctx.input(|i| {
                (
                    i.key_pressed(egui::Key::Space),
                    i.key_pressed(egui::Key::ArrowLeft),
                    i.key_pressed(egui::Key::ArrowRight),
                    i.modifiers.shift,
                )
            });
            if space && self.anim.is_some() {
                self.playing = !self.playing;
            }
            if (left || right) && self.anim.is_some() {
                let step = if shift { 10.0 } else { 1.0 };
                self.playing = false;
                self.time = (self.time + if right { step } else { -step }).clamp(0.0, self.animation_length());
                self.dirty = true;
            }
        }
        let (Some(rig), Some(mesh)) = (self.rig.clone(), mesh) else {
            return std::mem::take(&mut self.restore);
        };
        if self.playing {
            let dt = ctx.input(|i| i.unstable_dt).min(0.1);
            let length = self.animation_length();
            self.time += dt * FPS * self.speed;
            if self.time >= length {
                if self.looping {
                    self.time %= length;
                } else {
                    self.time = length;
                    self.playing = false;
                }
            }
            self.dirty = true;
            ctx.request_repaint();
        }
        if self.skin_mesh != mesh_id {
            self.skin = Some(rig.bind_to(&mesh.vertices));
            self.skin_mesh = mesh_id;
            self.dirty = true;
        }
        if self.dirty {
            self.dirty = false;
            if let Some(skin) = &self.skin {
                if self.anim.is_some() && skin.matched > 0 {
                    let matrices = rig.skin_matrices(self.anim, self.time);
                    self.serial += 1;
                    self.posed = Some(PoseFrame {
                        serial: self.serial,
                        vertices: Arc::new(skin.pose(&rig, &matrices)),
                        vis: Arc::new(rig.vis_overrides(self.anim, self.time)),
                    });
                    self.restore = true;
                } else if self.posed.take().is_some() {
                    return std::mem::take(&mut self.restore);
                }
            }
        }
        false
    }

    pub fn posed(&self) -> Option<PoseFrame> {
        self.posed.clone()
    }

    /// Key that changes whenever the bound mesh or active animation clip changes
    /// (used to auto-reframe previews when an animation loads or switches).
    pub fn bounds_key(&self) -> (u64, Option<usize>) {
        if self.rig.is_some() && self.skin.is_some() {
            (self.skin_mesh, self.anim)
        } else {
            (0, None)
        }
    }

    /// Animation-aware bounding box: samples evenly spaced frames of the active clip
    /// and returns the union AABB across the whole animation (cached per mesh + clip),
    /// falling back to `fallback` when no animation is active.
    pub fn active_bounds(&mut self, fallback: &Bounds) -> Bounds {
        let (Some(rig), Some(skin), Some(anim_idx)) = (&self.rig, &self.skin, self.anim) else {
            return *fallback;
        };
        if skin.matched == 0 {
            return *fallback;
        }
        let key = (self.skin_mesh, Some(anim_idx));
        if let Some((cached_key, cached_bounds)) = self.anim_bounds
            && cached_key == key {
                return cached_bounds;
            }
        let length = rig.animations.get(anim_idx).map(|a| a.frames.max(0.0)).unwrap_or(0.0);
        let samples = if length > 1.0 { 8 } else { 1 };
        let mut min = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
        let mut max = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for s in 0..samples {
            let t = if samples == 1 {
                0.0
            } else {
                length * (s as f32) / ((samples - 1) as f32)
            };
            let matrices = rig.skin_matrices(Some(anim_idx), t);
            let verts = skin.pose(rig, &matrices);
            for v in verts.chunks_exact(STRIDE) {
                let (x, y, z) = (v[0], v[1], v[2]);
                if x.is_finite() && y.is_finite() && z.is_finite() {
                    min.x = min.x.min(x);
                    min.y = min.y.min(y);
                    min.z = min.z.min(z);
                    max.x = max.x.max(x);
                    max.y = max.y.max(y);
                    max.z = max.z.max(z);
                }
            }
        }
        let bounds = if min.x <= max.x && min.y <= max.y && min.z <= max.z {
            Bounds { min, max }
        } else {
            *fallback
        };
        self.anim_bounds = Some((key, bounds));
        bounds
    }

    /// Minimal animation controls for embedded previews (e.g. Monsters tab):
    /// just Play/Pause and a clip picker, leaving full controls in the Models viewer.
    pub fn ui_compact(&mut self, ui: &mut egui::Ui) {
        if self.loading {
            ui.label(theme::faint_label("Loading animations\u{2026}"));
            return;
        }
        let Some(rig) = self.rig.clone() else {
            if !self.status.is_empty() {
                ui.label(theme::faint_label(&self.status));
            }
            return;
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let has = self.anim.is_some();
            if icons::icon_button(
                ui,
                if self.playing { Icon::Pause } else { Icon::Play },
                self.playing && has,
                has,
                "Play / Pause [Space]",
            )
            .clicked()
            {
                if !self.playing && self.time >= self.animation_length() {
                    self.time = 0.0;
                }
                self.playing = !self.playing;
            }
            let current = self
                .anim
                .and_then(|i| rig.animations.get(i))
                .map(|a| a.name.clone())
                .unwrap_or_else(|| "Bind pose".into());
            let mut picked: Option<Option<usize>> = None;
            let combo_w = (ui.available_width() - 4.0).max(100.0);
            egui::ComboBox::from_id_salt("mob_anim_clip")
                .selected_text(current)
                .width(combo_w)
                .show_ui(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
                        if ui.selectable_label(self.anim.is_none(), "Bind pose").clicked() {
                            picked = Some(None);
                        }
                        for (i, a) in rig.animations.iter().enumerate() {
                            let works = !a.tracks.is_empty()
                                && self.only.as_ref().is_none_or(|o| o.contains(&a.name));
                            if !works {
                                continue;
                            }
                            if ui.selectable_label(self.anim == Some(i), &a.name).clicked() {
                                picked = Some(Some(i));
                            }
                        }
                    });
                });
            if let Some(p) = picked {
                self.select_animation(p);
                self.playing = p.is_some();
            }
        });
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, pool: &Pool, root: &Path) {
        let taken = self.motions.take();
        let motions = taken.unwrap_or_default();
        let had_motions = !motions.is_empty();
        ui.horizontal_wrapped(|ui| {
            ui.label(theme::faint_label("Animation"));
            let current = self
                .motion
                .and_then(|i| motions.get(i))
                .map(|m| m.name.clone())
                .unwrap_or_else(|| "choose motion pack".into());
            let mut chosen = None;
            egui::ComboBox::from_id_salt("anim_motion")
                .selected_text(current)
                .width(190.0)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show_ui(ui, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.motion_filter).hint_text("filter\u{2026}"));
                    let filter = self.motion_filter.to_lowercase();
                    let mut order: Vec<usize> = self.suggested.clone();
                    order.extend((0..motions.len()).filter(|i| !self.suggested.contains(i)));
                    egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
                        for i in order {
                            let m = &motions[i];
                            if !filter.is_empty() && !m.name.to_lowercase().contains(&filter) {
                                continue;
                            }
                            let label = if self.suggested.contains(&i) {
                                format!("{}  (suggested)", m.name)
                            } else {
                                m.name.clone()
                            };
                            if ui.selectable_label(self.motion == Some(i), label).clicked() {
                                ui.close();
                                chosen = Some(i);
                            }
                        }
                    });
                });
            if let Some(i) = chosen {
                self.auto_at = None;
                self.auto_chain = false;
                self.auto_next = None;
                self.start_load(ui.ctx(), pool, root, i);
            }
            if let Some(rig) = self.rig.clone() {
                let current = self
                    .anim
                    .and_then(|i| rig.animations.get(i))
                    .map(|a| a.name.clone())
                    .unwrap_or_else(|| "bind pose".into());
                let mut picked: Option<Option<usize>> = None;
                egui::ComboBox::from_id_salt("anim_clip")
                    .selected_text(current)
                    .width(210.0)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show_ui(ui, |ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.anim_filter).hint_text("filter\u{2026}"));
                        let filter = self.anim_filter.to_lowercase();
                        egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
                            if ui.selectable_label(self.anim.is_none(), "bind pose").clicked() {
                                ui.close();
                                picked = Some(None);
                            }
                            for (i, a) in rig.animations.iter().enumerate() {
                                let works = !a.tracks.is_empty() && self.only.as_ref().is_none_or(|o| o.contains(&a.name));
                                if !works || (!filter.is_empty() && !a.name.to_lowercase().contains(&filter)) {
                                    continue;
                                }
                                let label = format!("{}  ({} bones, {:.0} f)", a.name, a.tracks.len(), a.frames);
                                if ui.selectable_label(self.anim == Some(i), label).clicked() {
                                    ui.close();
                                    picked = Some(Some(i));
                                }
                            }
                        });
                    });
                if let Some(p) = picked {
                    self.select_animation(p);
                    self.playing = p.is_some();
                }
                let has = self.anim.is_some();
                if icons::icon_button(
                    ui,
                    if self.playing { Icon::Pause } else { Icon::Play },
                    self.playing && has,
                    has,
                    "Play / Pause skeletal animation [Space]",
                )
                .clicked()
                {
                    if !self.playing && self.time >= self.animation_length() {
                        self.time = 0.0;
                    }
                    self.playing = !self.playing;
                }
                let length = self.animation_length();
                let mut time = self.time;
                ui.add_enabled_ui(has, |ui| {
                    ui.spacing_mut().slider_width = 180.0;
                    if ui
                        .add(egui::Slider::new(&mut time, 0.0..=length).show_value(false))
                        .on_hover_text("Left / Right step one frame (Shift: ten)")
                        .changed()
                    {
                        self.time = time;
                        self.playing = false;
                        self.dirty = true;
                    }
                    ui.label(theme::faint_label(format!("{:.0} / {:.0}", self.time, length)));
                    ui.checkbox(&mut self.looping, "Loop");
                    ui.add(egui::DragValue::new(&mut self.speed).range(0.1..=3.0).speed(0.05).prefix("x"))
                        .on_hover_text("Playback speed");
                });
                if let Some(skin) = &self.skin
                    && skin.matched * 2 < skin.total() {
                        ui.label(
                            egui::RichText::new("skin does not match this mesh").color(theme::WARN).size(11.0),
                        );
                    }
            }
            if self.model_bch.is_some() {
                let busy = self.export_rx.is_some();
                let set = self.motion.and_then(|i| motions.get(i)).map(|m| m.set.clone());
                let tip = match &set {
                    Some(s) => format!("Export game_assets/blender/<model>.glb (joints, skin weights = weight paint, textures, the model's default motion sets plus {s}, as actions) and open it in Blender"),
                    None => "Export game_assets/blender/<model>.glb (joints, skin weights = weight paint, textures, the model's own motion sets as actions) and open it in Blender".to_string(),
                };
                if ui.add_enabled(!busy, egui::Button::new(if busy { "Exporting\u{2026}" } else { "Rigged -> Blender" })).on_hover_text(tip).clicked() {
                    self.start_export(pool, root, set);
                }
            }
            ui.label(theme::faint_label(self.status.clone()));
        });
        if let Some(rx) = &self.export_rx {
            if let Ok(msg) = rx.try_recv() {
                self.status = msg;
                self.export_rx = None;
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
        // never turn "not scanned yet" into "scanned, found nothing"
        self.motions = had_motions.then_some(motions);
    }
}
