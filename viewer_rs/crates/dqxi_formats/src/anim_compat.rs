//! Which skeletal animations work on which rig: `game_assets/animations/compat.json` (`dqxi anim-compat`).
//!
//! 1. every `.bch` under `game_data/packs` is read: models with two or more bones (grouped by skeleton) and files with
//!    skeletal animations;
//! 2. every skeleton is posed ([`crate::rig`]) with every animation whose tracks are mostly its bones, and scored by
//!    joint stretch, limb direction and mesh stretch;
//! 3. an animation works on a rig when it fits about as well as on its reference rig (joint - ref_joint <= 0.15) and
//!    points the limbs the same way (dir <= 20 deg).
//!
//! compat.json: `{"version": 1, "rule": "...", "models": {"<model stem>": <skeleton index>},
//! "skeletons": [{"models": [...], "bones": [...], "sets": {"<set>": "*" | ["<anim>", ...]}}]}`; a set is a motion
//! folder under 3d/motion or "cs/<path>" for other animation BCH, "*" = every animation in it works.

use crate::paths::Shown;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;

use crate::json::{dumps_tight, Py};
use crate::rig::{self, Bone, Clip, Track, M43, V3};

const MAX_DJOINT: f32 = 0.15;
const MAX_DIR: f32 = 20.0;
const MAX_MESH: f32 = 20.0;
const NO_BONE: u16 = u16::MAX;
const RULE: &str = "joint - ref_joint <= 0.15 and dir <= 20.0 deg (or unknown) and mesh <= 20.0";
/// mesh edges sampled per skeleton
const MAX_EDGES: usize = 1200;
/// frames sampled per clip: start, quarters, end
const SAMPLES: usize = 5;

fn packs(root: &Path) -> PathBuf {
    root.join("game_data").join("packs")
}

/// The set an animation BCH belongs to: its 3d/motion folder, else "cs/<path under packs without .bch>".
fn set_name(root: &Path, bch: &str) -> String {
    let p = bch.replace('\\', "/");
    if let Some((_, rest)) = p.split_once("/3d/motion/") {
        return rest.split('/').next().unwrap_or("").to_string();
    }
    let base = std::path::absolute(packs(root)).unwrap_or_else(|_| packs(root)).to_string_lossy().replace('\\', "/");
    let base = base.trim_end_matches('/').to_string() + "/";
    let rel = if p.to_lowercase().starts_with(&base.to_lowercase()) {
        p[base.len()..].to_string()
    } else {
        p.rsplit('/').next().unwrap_or(&p).to_string()
    };
    if rel.to_lowercase().ends_with(".bch") { format!("cs/{}", &rel[..rel.len() - 4]) } else { format!("cs/{rel}") }
}

/// `Path(m).stem` of a Windows path.
fn stem(m: &str) -> String {
    let name = m.rsplit(['/', '\\']).next().unwrap_or(m);
    match name.rfind('.') {
        Some(d) if d > 0 => name[..d].to_string(),
        _ => name.to_string(),
    }
}

/// One mesh edge of the bind pose: both ends with up to four bones, and its length.
struct Edge {
    p: [V3; 2],
    bone: [[u16; 4]; 2],
    weight: [[f32; 4]; 2],
    len: f32,
    /// the bone both ends hang on alone
    only: Option<u16>,
}

impl Edge {
    fn new(p: [V3; 2], bone: [[u16; 4]; 2], weight: [[f32; 4]; 2], len: f32) -> Edge {
        let one = |k: usize| {
            let mut used = (0..4).filter(|&j| weight[k][j] > 0.0);
            let j = used.next()?;
            (used.next().is_none() && (weight[k][j] - 1.0).abs() < 1e-3).then_some(bone[k][j])
        };
        let only = one(0).filter(|b| one(1) == Some(*b));
        Edge { p, bone, weight, len, only }
    }

    /// how many times longer or shorter than in the bind pose
    fn ratio(&self, skin: &[M43]) -> f32 {
        let end = |k: usize| {
            let mut p = [0f32; 3];
            for j in 0..4 {
                if self.weight[k][j] > 0.0 {
                    p = rig::add(p, rig::mulf(rig::point(self.p[k], &skin[self.bone[k][j] as usize]), self.weight[k][j]));
                }
            }
            p
        };
        let q = rig::dist(end(0), end(1)) / self.len;
        if q.is_finite() && q >= 1e-6 { q.max(1.0 / q) } else { 1e6 }
    }
}

struct Segment {
    bone: usize,
    parent: usize,
    len: f32,
}

struct Skel {
    models: Vec<String>,
    bones: Vec<Bone>,
    /// the bone of every bone name's number
    bone_of: Vec<u16>,
    bind: Vec<M43>,
    inv_bind: Vec<M43>,
    rest: Vec<M43>,
    edges: Vec<Edge>,
    /// carries skin and has a skinned ancestor (so not root motion)
    body: Vec<bool>,
    /// bind-pose joint extent
    size: f32,
    /// the bones that carry skin and have a parent, each with its bind length
    segments: Vec<Segment>,
    /// ids of the names of a bone's segment ("parent>bone") and of its X and Y axes
    keys: Vec<[u32; 3]>,
}

fn skel_key(bones: &[Bone]) -> String {
    let r = |x: f32| ((x * 100.0).round_ties_even() / 100.0).to_string();
    bones.iter().map(|b| format!("{},{},{},{},{};", b.name, b.parent, r(b.t[0]), r(b.t[1]), r(b.t[2]))).collect()
}

/// A model file's skeleton with its sampled mesh edges; None without triangles.
fn skeleton(g: &crate::spica::Graph, models: &[u32], bones: Vec<Bone>) -> Option<Skel> {
    let nb = bones.len();
    let bind = rig::bind_world(&bones);
    let mut edges: Vec<Edge> = vec![];
    let mut skinned = vec![false; nb];
    for (n, &m) in models.iter().enumerate() {
        let own;
        let b = if n == 0 {
            &bind
        } else {
            own = rig::bind_world(&rig::bones(g, m));
            &own
        };
        if b.len() != nb {
            continue;
        }
        for mesh in rig::meshes(g, m, b) {
            for sm in &mesh.subs {
                let info = |i: u16| {
                    let v = mesh.verts.get(i as usize)?;
                    let (b, mut w, sum) = sm.skin(v);
                    if sum > 0.0 { w = w.map(|x| x / sum) } else { w[0] = 1.0 }
                    Some((v.pos, b.map(|x| if (x as usize) < nb { x } else { 0 }), w))
                };
                for t in sm.indices.chunks_exact(3) {
                    for e in 0..3 {
                        let (Some(a), Some(b)) = (info(t[e]), info(t[(e + 1) % 3])) else { continue };
                        let len = rig::dist(a.0, b.0);
                        if len < 1e-4 {
                            continue;
                        }
                        for (bs, ws) in [(a.1, a.2), (b.1, b.2)] {
                            (0..4).filter(|&k| ws[k] > 0.0).for_each(|k| skinned[bs[k] as usize] = true);
                        }
                        edges.push(Edge::new([a.0, b.0], [a.1, b.1], [a.2, b.2], len));
                    }
                }
            }
        }
    }
    if edges.is_empty() {
        return None;
    }
    let step = (edges.len() / MAX_EDGES).max(1);
    let edges = edges.into_iter().step_by(step).collect();
    let mut relevant = vec![false; nb];
    for i in (0..nb).rev() {
        relevant[i] |= skinned[i];
        if relevant[i] && bones[i].parent >= 0 {
            relevant[bones[i].parent as usize] = true;
        }
    }
    let body: Vec<bool> = (0..nb)
        .map(|i| {
            let (mut q, mut left) = (bones[i].parent, nb);
            while q >= 0 && left > 0 {
                if skinned[q as usize] {
                    return relevant[i];
                }
                q = bones[q as usize].parent;
                left -= 1;
            }
            false
        })
        .collect();
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for m in &bind {
        let p = rig::origin(m);
        for c in 0..3 {
            lo[c] = lo[c].min(p[c]);
            hi[c] = hi[c].max(p[c]);
        }
    }
    let segments = (0..nb)
        .filter(|&i| body[i] && bones[i].parent >= 0)
        .map(|i| {
            let parent = bones[i].parent as usize;
            Segment { bone: i, parent, len: rig::dist(rig::origin(&bind[i]), rig::origin(&bind[parent])) }
        })
        .collect();
    Some(Skel {
        segments,
        models: vec![],
        bone_of: vec![],
        rest: bones.iter().map(Bone::local).collect(),
        inv_bind: bind.iter().map(rig::invert).collect(),
        size: rig::dist(lo, hi).max(1e-3),
        keys: vec![],
        bones, bind, edges, body,
    })
}

/// unit directions of a body segment or bone axis at the sampled frames (zero: not measured)
type Dirs = Vec<(u32, [V3; SAMPLES])>;

struct Score {
    skel: usize,
    /// the bones' world matrices of the sampled frames, one frame after the other
    world: Vec<M43>,
    /// worst change of a segment's length
    joint: f32,
    coverage: f32,
    dirs: Dirs,
}

/// The bones' world matrices at the sampled frames and the worst joint stretch.
fn pose(s: &Skel, clip: &Clip, tracks: &[(usize, &Track)]) -> (Vec<M43>, f32) {
    let nb = s.bones.len();
    let animated: HashSet<usize> = tracks.iter().map(|t| t.0).collect();
    let plan = rig::Plan::new(&s.bones, &s.bind, &animated);
    let mut worlds = vec![rig::IDENTITY; nb * SAMPLES];
    let mut before = f32::NAN;
    let mut joint = 0f32;
    let last = clip.frames.max(0.0);
    let mut local = s.rest.clone();
    for fk in 0..SAMPLES {
        let f = (last * 0.25 * fk as f32).trunc();
        if f == before {
            worlds.copy_within((fk - 1) * nb..fk * nb, fk * nb);
            continue;
        }
        before = f;
        let world = &mut worlds[fk * nb..(fk + 1) * nb];
        for &(b, t) in tracks {
            local[b] = plan.local(b, t, f);
        }
        plan.evaluate(&s.bones, &local, world);
        // every bone segment (plain parent -> bone) that carries skin keeps its bind length
        for g in &s.segments {
            let da = rig::dist(rig::origin(&world[g.bone]), rig::origin(&world[g.parent]));
            joint = joint.max((da - g.len).abs() / g.len.max(0.05 * s.size));
        }
    }
    (worlds, joint)
}

/// Where the body segments and the axes of the animated bones point.
fn directions(s: &Skel, worlds: &[M43], tracks: &[(usize, &Track)]) -> Dirs {
    let mut found: Vec<(u32, usize, V3)> = Vec::with_capacity(SAMPLES * (s.segments.len() + 2 * tracks.len()));
    for (fk, world) in worlds.chunks_exact(s.bones.len()).enumerate() {
        for g in &s.segments {
            let d = rig::sub(rig::origin(&world[g.bone]), rig::origin(&world[g.parent]));
            if g.len > 0.03 * s.size && rig::len(d) > 1e-5 {
                found.push((s.keys[g.bone][0], fk, rig::norm(d)));
            }
        }
        // the world X and Y axes of every animated bone: catches rigs whose bones use other rest axes, which a one-bone
        // clip (a head turn) would twist the wrong way
        for &(b, _) in tracks {
            if !s.body[b] {
                continue;
            }
            let m = &world[b];
            let (x, y) = ([m[0], m[1], m[2]], [m[3], m[4], m[5]]);
            if rig::dot(x, x) < 1e-10 || rig::dot(y, y) < 1e-10 {
                continue;
            }
            found.push((s.keys[b][1], fk, rig::norm(x)));
            found.push((s.keys[b][2], fk, rig::norm(y)));
        }
    }
    found.sort_by_key(|f| f.0); // stable: of two bones with one name the later one counts
    let mut dirs: Dirs = Vec::with_capacity(found.len() / SAMPLES + 1);
    for (key, fk, v) in found {
        if dirs.last().is_none_or(|d| d.0 != key) {
            dirs.push((key, [[0.0; 3]; SAMPLES]));
        }
        if let Some(d) = dirs.last_mut() {
            d.1[fk] = v;
        }
    }
    dirs
}

/// Worst-frame p98 edge stretch of the mesh. By far the slowest measure, so only asked for where it decides.
fn stretch(s: &Skel, worlds: &[M43]) -> f32 {
    let mut ratios = vec![0f32; s.edges.len()];
    let mut worst = 1f32;
    let mut skin: Vec<M43> = Vec::with_capacity(s.bones.len());
    for world in frames(s, worlds) {
        skins(s, world, &mut skin);
        for (r, e) in ratios.iter_mut().zip(&s.edges) {
            *r = e.ratio(&skin);
        }
        let at = (0.98 * (ratios.len() - 1) as f64) as usize;
        worst = worst.max(*ratios.select_nth_unstable_by(at, f32::total_cmp).1);
    }
    worst
}

/// `round(stretch, 1000) <= MAX_MESH`, without measuring edges that cannot stretch that far.
fn holds(s: &Skel, worlds: &[M43]) -> bool {
    let n = s.edges.len();
    // p98 is over the limit when this many edges are
    let too_many = n - (0.98 * (n - 1) as f64) as usize;
    let mut skin: Vec<M43> = Vec::with_capacity(s.bones.len());
    frames(s, worlds).all(|world| {
        skins(s, world, &mut skin);
        // a bone that only turns and moves (or scales a little) keeps the edges that hang on it alone
        let calm: Vec<bool> = skin.iter().map(rig::nearly_rigid).collect();
        let mut bad = 0;
        for e in &s.edges {
            if e.only.is_none_or(|b| !calm[b as usize]) && round(e.ratio(&skin), 1000.0) > MAX_MESH {
                bad += 1;
                if bad >= too_many {
                    return false;
                }
            }
        }
        true
    })
}

/// The sampled frames; a very short clip has the same one several times.
fn frames<'a>(s: &Skel, worlds: &'a [M43]) -> impl Iterator<Item = &'a [M43]> {
    let nb = s.bones.len();
    (0..SAMPLES).map(move |k| &worlds[k * nb..(k + 1) * nb]).enumerate().filter(move |(k, w)| *k == 0 || worlds[(k - 1) * nb..k * nb] != **w).map(|(_, w)| w)
}

fn skins(s: &Skel, world: &[M43], out: &mut Vec<M43>) {
    out.clear();
    out.extend(s.inv_bind.iter().zip(world).map(|(i, w)| rig::mul(i, w)));
}

/// p90 over the shared segments of the mean angle (degrees) to the reference pose; None when too few are shared
fn angle(a: &Dirs, b: &Dirs) -> Option<f32> {
    let mut angs: Vec<f32> = vec![];
    for (k, v) in a {
        let Ok(j) = b.binary_search_by_key(k, |d| d.0) else { continue };
        let (mut sum, mut n) = (0f32, 0);
        for (x, y) in v.iter().zip(&b[j].1) {
            if *x != [0.0; 3] && *y != [0.0; 3] {
                sum += rig::dot(*x, *y).clamp(-1.0, 1.0).acos();
                n += 1;
            }
        }
        if n > 0 {
            angs.push((sum / n as f32).to_degrees());
        }
    }
    angs.sort_unstable_by(f32::total_cmp);
    (angs.len() >= 2).then(|| angs[(0.9 * (angs.len() - 1) as f64) as usize])
}

fn round(x: f32, k: f32) -> f32 { (x.min(1e6) * k).round_ties_even() / k }

/// The skeletons (by index) a clip works on, and how many were tried.
fn fits(skels: &[Skel], names: &HashMap<String, u32>, clip: &Clip) -> (Vec<usize>, usize) {
    if clip.tracks.is_empty() {
        return (vec![], 0);
    }
    let ids: Vec<Option<u32>> = clip.tracks.iter().map(|t| names.get(&t.bone).copied()).collect();
    // the cheap measure for all of them, the others only for those near the best: nothing else can win or fit
    let mut posed = vec![];
    for (si, s) in skels.iter().enumerate() {
        let at = |id: &Option<u32>| id.and_then(|id| s.bone_of.get(id as usize)).filter(|b| **b != NO_BONE);
        let n = ids.iter().filter(|id| at(id).is_some()).count();
        if n == 0 || (n as f64) < 0.9 * clip.tracks.len() as f64 {
            continue;
        }
        let tracks: Vec<(usize, &Track)> = ids.iter().zip(&clip.tracks).filter_map(|(id, t)| Some((*at(id)? as usize, t))).collect();
        let (world, joint) = pose(s, clip, &tracks);
        posed.push((si, world, joint, tracks));
    }
    let tried = posed.len();
    let near = posed.iter().map(|p| p.2).fold(f32::INFINITY, f32::min) + MAX_DJOINT + 0.03;
    let cand: Vec<Score> = posed
        .into_iter()
        .filter(|p| p.2.is_nan() || p.2 <= near || near > 1e5)
        .map(|(skel, world, joint, tracks)| {
            let dirs = directions(&skels[skel], &world, &tracks);
            Score { skel, world, joint, coverage: tracks.len() as f32 / clip.tracks.len() as f32, dirs }
        })
        .collect();
    // reference: the rig this motion fits best (its own family, normally): smallest joint error, then the one where it
    // drives the most skinned bones (a head-turn clip's own rig, not a rig it barely touches)
    let order = |a: &Score, b: &Score| {
        round(a.joint, 100.0)
            .total_cmp(&round(b.joint, 100.0))
            .then(b.dirs.len().cmp(&a.dirs.len()))
            .then(b.coverage.total_cmp(&a.coverage))
    };
    let mesh = |c: &Score| stretch(&skels[c.skel], &c.world);
    let Some(first) = cand.iter().min_by(|a, b| order(a, b)) else {
        return (vec![], 0);
    };
    // several equally good ones: the least stretched mesh, then the first
    let tied: Vec<&Score> = cand.iter().filter(|c| order(c, first).is_eq()).collect();
    let best = match tied[..] {
        [one] => one,
        _ => tied.iter().map(|c| (mesh(c), *c)).min_by(|a, b| a.0.total_cmp(&b.0)).map_or(first, |b| b.1),
    };
    let ref_joint = round(best.joint, 1000.0);
    let ok = cand
        .iter()
        .filter(|c| {
            (c.skel == best.skel
                || (round(c.joint, 1000.0) - ref_joint <= MAX_DJOINT && angle(&c.dirs, &best.dirs).is_none_or(|a| round(a, 10.0) <= MAX_DIR)))
                && holds(&skels[c.skel], &c.world)
        })
        .map(|c| c.skel)
        .collect();
    (ok, tried)
}

fn bch_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    entries.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    for p in entries {
        if p.is_dir() {
            bch_files(&p, out);
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("bch")) {
            out.push(p);
        }
    }
}

/// Every distinct skeleton of the given model files, in file order, and the number of rigged models.
fn skeletons(files: &[PathBuf]) -> (Vec<Skel>, usize) {
    let read = |p: &PathBuf| -> Option<(String, Option<Skel>)> {
        let data = fs::read(p).ok()?;
        let (g, root) = crate::spica::open(&data).ok()?;
        let models = rig::items(&g, root, "Models");
        let bones = rig::bones(&g, *models.first()?);
        (bones.len() >= 2).then(|| (skel_key(&bones), skeleton(&g, &models, bones)))
    };
    let found: Vec<_> = files.par_iter().map(read).collect();
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<Skel> = vec![];
    let mut waiting: HashMap<String, Vec<String>> = HashMap::new();
    let mut n = 0;
    for (p, f) in files.iter().zip(found) {
        let Some((key, sk)) = f else { continue };
        n += 1;
        let path = p.to_string_lossy().into_owned();
        match (at.get(&key), sk) {
            (Some(&i), _) => out[i].models.push(path),
            (None, Some(mut s)) => {
                s.models = waiting.remove(&key).unwrap_or_default();
                s.models.push(path);
                at.insert(key, out.len());
                out.push(s);
            }
            (None, None) => waiting.entry(key).or_default().push(path),
        }
    }
    let mut ids: HashMap<String, u32> = HashMap::new();
    let mut id = |k: String| { let n = ids.len() as u32; *ids.entry(k).or_insert(n) };
    for s in &mut out {
        s.keys = s
            .bones
            .iter()
            .map(|b| {
                let p = if b.parent >= 0 { &s.bones[b.parent as usize].name } else { "" };
                [id(format!("{p}>{}", b.name)), id(format!("@{}:x", b.name)), id(format!("@{}:y", b.name))]
            })
            .collect();
    }
    (out, n)
}

fn clips_of(p: &Path) -> Vec<Clip> {
    fs::read(p).ok().and_then(|d| crate::spica::open(&d).ok()).map(|(g, root)| rig::clips(&g, root)).unwrap_or_default()
}

/// The whole pipeline (a few minutes: about 1,500 skeletons posed with 2,000 animation files).
pub fn build(root: &Path, log: &(dyn Fn(String) + Sync)) -> Result<(), String> {
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let mut files = Vec::new();
    bch_files(&packs(&root), &mut files);
    log(format!("{} BCH files", files.len()));
    let (doc, note) = compute(&root, &files, log);
    let out = root.join("game_assets").join("animations").join("compat.json");
    fs::create_dir_all(out.parent().unwrap()).map_err(|e| e.to_string())?;
    let text = dumps_tight(&doc, true);
    fs::write(&out, text.as_bytes()).map_err(|e| format!("{}: {e}", out.shown()))?;
    log(format!("{note} -> game_assets/animations/compat.json ({} KB)", text.len() / 1024));
    Ok(())
}

fn compute(root: &Path, files: &[PathBuf], log: &(dyn Fn(String) + Sync)) -> (Py, String) {
    let (mut skels, n_rigged) = skeletons(files);
    let mut names: HashMap<String, u32> = HashMap::new();
    for s in &mut skels {
        for (i, b) in s.bones.iter().enumerate() {
            let n = names.len() as u32;
            let id = *names.entry(b.name.clone()).or_insert(n) as usize;
            if s.bone_of.len() <= id {
                s.bone_of.resize(id + 1, NO_BONE);
            }
            s.bone_of[id] = i as u16;
        }
    }
    let (skels, names) = (skels, names);
    log(format!("{n_rigged} rigged models, {} distinct skeletons", skels.len()));
    let (done, pairs) = (AtomicUsize::new(0), AtomicUsize::new(0));
    // per file: its clip names and the skeletons each works on
    let results: Vec<Vec<(String, Vec<usize>)>> = files
        .par_iter()
        .with_max_len(1)
        .map(|p| {
            // by clip as well: a few files hold most of them
            let r = clips_of(p)
                .par_iter()
                .with_max_len(1)
                .map(|c| {
                    let (ok, tried) = fits(&skels, &names, c);
                    pairs.fetch_add(tried, Ordering::Relaxed);
                    (c.name.clone(), ok)
                })
                .collect();
            let d = done.fetch_add(1, Ordering::Relaxed) + 1;
            if d.is_multiple_of(500) {
                log(format!("{d}/{} files, {} pairs", files.len(), pairs.load(Ordering::Relaxed)));
            }
            r
        })
        .collect();
    let mut total: HashMap<String, usize> = HashMap::new();
    let mut good: Vec<BTreeMap<String, BTreeSet<&str>>> = skels.iter().map(|_| BTreeMap::new()).collect();
    let mut ok_pairs = 0;
    for (p, clips) in files.iter().zip(&results).filter(|(_, c)| !c.is_empty()) {
        let set = set_name(root, &p.to_string_lossy());
        *total.entry(set.clone()).or_default() += clips.len();
        for (name, ok) in clips {
            ok_pairs += ok.len();
            for &si in ok {
                good[si].entry(set.clone()).or_default().insert(name);
            }
        }
    }
    let mut out_models: Vec<(String, Py)> = Vec::new();
    let mut model_at: HashMap<String, usize> = HashMap::new();
    let mut out_skels: Vec<Py> = Vec::new();
    for (si, (s, good)) in skels.iter().zip(good).enumerate() {
        let mut sets = Py::dict();
        for (k, v) in good {
            if v.len() == total[&k] {
                sets.set(&k, "*");
            } else {
                sets.set(&k, v.into_iter().map(str::to_string).collect::<Vec<_>>());
            }
        }
        let stems: BTreeSet<String> = s.models.iter().map(|m| stem(m)).collect();
        for m in &stems {
            match model_at.get(m) {
                Some(&i) => out_models[i].1 = Py::from(si),
                None => {
                    model_at.insert(m.clone(), out_models.len());
                    out_models.push((m.clone(), Py::from(si)));
                }
            }
        }
        let mut sk = Py::dict();
        sk.set("models", stems.into_iter().collect::<Vec<_>>()).set("bones", s.bones.len()).set("sets", sets);
        out_skels.push(sk);
    }
    let with_any = out_skels.iter().filter(|s| !s.get("sets").map(Py::items).unwrap_or(&[]).is_empty()).count();
    let note = format!(
        "{} scored pairs, {ok_pairs} work; {} models / {} skeletons, {with_any} skeletons with at least one working animation",
        pairs.into_inner(), out_models.len(), out_skels.len()
    );
    let mut doc = Py::dict();
    doc.set("version", 1).set("rule", RULE).set("models", Py::Dict(out_models)).set("skeletons", Py::List(out_skels));
    (doc, note)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_names() {
        let root = Path::new("C:/r");
        assert_eq!(set_name(root, r"C:\r\game_data\packs\3d\motion\pc001_001_fld\a.bch"), "pc001_001_fld");
        assert_eq!(set_name(root, r"C:\r\game_data\packs\3d\cs\combination\cb_0010\cb_0010.bch"), "cs/3d/cs/combination/cb_0010/cb_0010");
        assert_eq!(set_name(root, r"D:\elsewhere\x.bch"), "cs/x");
        assert_eq!(stem(r"C:\a\fcg023.bch"), "fcg023");
    }
}
