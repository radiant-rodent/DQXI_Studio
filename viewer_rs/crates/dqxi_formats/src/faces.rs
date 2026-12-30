//! `tools/face_expressions.py scan`: the face animation catalogue, with SpicaRef's `matanims` dump
//! read natively (`h3d::material_anims`).

use crate::paths::Shown;
use crate::extract::{mkdirs, write_text};
use crate::json::Py;
use std::io;
use std::path::{Path, PathBuf};

/// A number as Python holds it after `json.loads` of SpicaRef's output: whole float32 values were
/// written without a point and come back as ints.
#[derive(Clone, Copy, Debug)]
enum N {
    I(i64),
    F(f64),
}

impl N {
    fn from_f32(x: f32) -> N {
        if x.is_finite() && x.fract() == 0.0 && x.abs() < 1e15 { N::I(x as i64) } else { N::F(crate::h3d::dotnet_f32(x)) }
    }
    fn v(self) -> f64 {
        match self {
            N::I(i) => i as f64,
            N::F(f) => f,
        }
    }
    /// `round(x, 4)`
    fn round4(self) -> N {
        match self {
            N::F(f) if f.is_finite() => N::F(format!("{f:.4}").parse().unwrap()),
            other => other,
        }
    }
    fn py(self) -> Py {
        match self {
            N::I(i) => Py::Int(i),
            N::F(f) => Py::Float(f),
        }
    }
}

type Rows = Vec<[N; 3]>;

/// `track()`: X / Y key frames merged into [frame, u, v] rows (step lookup).
fn track(xy: &Option<[Vec<(f32, f32)>; 2]>) -> Rows {
    let conv = |k: &[(f32, f32)]| k.iter().map(|&(f, v)| (N::from_f32(f), N::from_f32(v))).collect::<Vec<_>>();
    let (xs, ys) = match xy {
        Some([x, y]) => (conv(x), conv(y)),
        None => (vec![], vec![]),
    };
    let at = |keys: &[(N, N)], frame: f64| -> N {
        let mut value = keys.first().map(|k| k.1).unwrap_or(N::F(0.0));
        for (f, v) in keys {
            if f.v() <= frame {
                value = *v;
            }
        }
        value
    };
    // sorted(set(xs frames) | set(ys frames)): the first occurrence of each value is kept
    let mut frames: Vec<N> = vec![];
    for (f, _) in xs.iter().chain(ys.iter()) {
        if !frames.iter().any(|g| g.v() == f.v()) {
            frames.push(*f);
        }
    }
    frames.sort_by(|a, b| a.v().partial_cmp(&b.v()).unwrap_or(std::cmp::Ordering::Equal));
    if frames.is_empty() {
        frames.push(N::F(0.0));
    }
    frames.iter().map(|f| [*f, at(&xs, f.v()).round4(), at(&ys, f.v()).round4()]).collect()
}

fn rglob(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            rglob(&p, ext, out);
        } else if p.extension().is_some_and(|x| x.to_string_lossy().eq_ignore_ascii_case(ext)) {
            out.push(p);
        }
    }
}

const FACE: &[u8] = b"Face_high_MT";
const EYES: u16 = 21; // H3DTargetType.MaterialTexCoord0Trans
const MOUTH: u16 = 24; // MaterialTexCoord1Trans

type FileRows = Vec<(String, Py, Rows, Rows)>;

fn scan_file(p: &Path, root: &Path) -> Result<Option<(String, FileRows)>, String> {
    let data = std::fs::read(p).map_err(|e| e.to_string())?;
    if !data.windows(FACE.len()).any(|w| w == FACE) {
        return Ok(None);
    }
    let rel = p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
    let anims = crate::h3d::material_anims(&data).map_err(|e| format!("{rel}: {e}"))?;
    let mut rows = vec![];
    for a in anims {
        // {e["target"]: e for e in elements if material == Face_high_MT}: the last one wins
        let mut tracks: Vec<(u16, &crate::h3d::MatAnimElement)> = vec![];
        for e in a.elements.iter().filter(|e| e.material.as_bytes() == FACE) {
            match tracks.iter_mut().find(|(t, _)| *t == e.target) {
                Some(slot) => slot.1 = e,
                None => tracks.push((e.target, e)),
            }
        }
        let get = |t: u16| tracks.iter().find(|(k, _)| *k == t).map(|(_, e)| track(&e.xy)).unwrap_or_default();
        let (eyes, mouth) = (get(EYES), get(MOUTH));
        if eyes.is_empty() && mouth.is_empty() {
            continue;
        }
        rows.push((a.name, N::from_f32(a.frames).py(), eyes, mouth));
    }
    Ok(Some((rel, rows)))
}

/// Writes `game_assets/models/face_expressions.json`.
pub fn scan(root: &Path, log: &dyn Fn(String)) -> io::Result<()> {
    use rayon::prelude::*;
    let motion = root.join("game_data").join("packs").join("3d").join("motion");
    let mut files = vec![];
    rglob(&motion, "bch", &mut files);
    files.sort_by_key(|p| p.to_string_lossy().to_lowercase()); // sorted(WindowsPath)
    let per_file: Vec<_> = files.par_iter().map(|p| scan_file(p, root)).collect();

    let mut animations: Vec<(String, Vec<(String, Py)>)> = vec![];
    let mut poses: Vec<([N; 4], i64)> = vec![];
    let zero = [[N::I(0), N::F(0.0), N::F(0.0)]];
    for r in per_file {
        let Some((rel, rows)) = r.map_err(io::Error::other)? else { continue };
        for (name, frames, eyes, mouth) in rows {
            let rows_py = |v: &[[N; 3]]| Py::List(v.iter().map(|r| Py::List(r.iter().map(|n| n.py()).collect())).collect());
            let mut entry = Py::dict();
            entry.set("frames", frames).set("eyes", rows_py(&eyes)).set("mouth", rows_py(&mouth));
            if !animations.iter().any(|(k, _)| *k == rel) {
                animations.push((rel.clone(), vec![]));
            }
            let slot = &mut animations.iter_mut().find(|(k, _)| *k == rel).unwrap().1;
            match slot.iter_mut().find(|(k, _)| *k == name) {
                Some(s) => s.1 = entry,
                None => slot.push((name, entry)),
            }
            for e in if eyes.is_empty() { &zero[..] } else { &eyes[..] } {
                for m in if mouth.is_empty() { &zero[..] } else { &mouth[..] } {
                    let key = [e[1], e[2], m[1], m[2]];
                    match poses.iter_mut().find(|(k, _)| k.iter().zip(&key).all(|(a, b)| a.v() == b.v())) {
                        Some(p) => p.1 += 1,
                        None => poses.push((key, 1)),
                    }
                }
            }
        }
    }
    let n_anims: usize = animations.iter().map(|(_, v)| v.len()).sum();
    let n_files = animations.len();
    let n_poses = poses.len();
    poses.sort_by(|a, b| b.1.cmp(&a.1)); // stable: Counter.most_common keeps insertion order on ties
    let mut anim_py = Py::dict();
    for (rel, v) in animations {
        anim_py.set(&rel, Py::Dict(v));
    }
    let pose_py = poses
        .iter()
        .map(|(k, n)| {
            let mut d = Py::dict();
            d.set("eyes", Py::List(vec![k[0].py(), k[1].py()])).set("mouth", Py::List(vec![k[2].py(), k[3].py()])).set("count", *n);
            d
        })
        .collect();
    let mut data = Py::dict();
    data.set("animations", anim_py).set("poses", Py::List(pose_py));
    let out = root.join("game_assets").join("models").join("face_expressions.json");
    mkdirs(out.parent().unwrap())?;
    write_text(&out, &crate::json::dumps_indent1(&data))?;
    log(format!("wrote game_assets\\models\\face_expressions.json: {n_anims} animations in {n_files} motion files, {n_poses} distinct poses"));
    Ok(())
}

/// The material maps, loaded once per project root (a face bake is clicked again and again).
fn cached_maps(root: &Path) -> std::sync::Arc<crate::bch::Maps> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<crate::bch::Maps>>>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    cache.entry(root.to_path_buf()).or_insert_with(|| Arc::new(crate::bch_edit::load_maps(root))).clone()
}

/// `face_expressions.py bake`: one model's layered face composite for a pose (eye atlas translation u,v and
/// mouth atlas translation u,v), written as PNG to `out`. Returns the composite's name.
pub fn bake(root: &Path, bch: &Path, eyes: [f64; 2], mouth: [f64; 2], out: &Path) -> Result<String, String> {
    let data = std::fs::read(bch).map_err(|e| format!("{}: {e}", bch.shown()))?;
    let abs = std::path::absolute(bch).unwrap_or_else(|_| bch.to_path_buf());
    let key = abs.strip_prefix(std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf())).ok().map(|p| p.to_string_lossy().replace('\\', "/"));
    let mut parser = crate::bch::BchParser::new(&data, key)?;
    parser.face_pose = Some([eyes, mouth]);
    let stem = bch.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let model = parser.parse_model(&stem, &cached_maps(root))?.ok_or_else(|| format!("{} has no meshes", bch.shown()))?;
    let (name, img) = model
        .textures
        .iter()
        .find(|(n, _)| n.ends_with("_composite"))
        .ok_or_else(|| format!("{} has no layered face material", bch.shown()))?;
    if let Some(d) = out.parent() {
        mkdirs(d).map_err(|e| e.to_string())?;
    }
    crate::png_out::write_rgba(out, img.w as u32, img.h as u32, &img.rgba, &[])?;
    Ok(name.clone())
}

/// `face_expressions.py scan | bake <bch> [--eyes u,v] [--mouth u,v] --out <png>`.
pub fn run_cli(root: &Path, args: &[String]) -> crate::tools::ToolOut {
    let fail = |msg: String| crate::tools::ToolOut { stdout: String::new(), stderr: msg + "\n", code: 1 };
    match args.first().map(String::as_str) {
        Some("scan") => {
            let out = std::cell::RefCell::new(String::new());
            match scan(root, &|l| {
                out.borrow_mut().push_str(&l);
                out.borrow_mut().push('\n');
            }) {
                Ok(()) => crate::tools::ToolOut { stdout: out.into_inner(), stderr: String::new(), code: 0 },
                Err(e) => fail(e.to_string()),
            }
        }
        Some("bake") => {
            let (mut bch, mut eyes, mut mouth, mut out) = (None, [0.0, 0.0], [0.0, 0.0], None);
            let pair = |v: &str| -> Result<[f64; 2], String> {
                let (u, w) = v.split_once(',').ok_or_else(|| format!("expected u,v: {v}"))?;
                Ok([u.trim().parse().map_err(|_| format!("bad number {u}"))?, w.trim().parse().map_err(|_| format!("bad number {w}"))?])
            };
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                let (key, inline) = match a.split_once('=') {
                    Some((k, v)) if k.starts_with("--") => (k, Some(v.to_string())),
                    _ => (a.as_str(), None),
                };
                let mut value = || inline.clone().or_else(|| it.next().cloned()).ok_or_else(|| format!("{key} needs a value"));
                let r = match key {
                    "--eyes" => value().and_then(|v| pair(&v)).map(|p| eyes = p),
                    "--mouth" => value().and_then(|v| pair(&v)).map(|p| mouth = p),
                    "--out" => value().map(|v| out = Some(root.join(v))),
                    s if !s.starts_with("--") && bch.is_none() => {
                        bch = Some(root.join(s));
                        Ok(())
                    }
                    s => Err(format!("unrecognized argument {s}")),
                };
                if let Err(e) = r {
                    return fail(e);
                }
            }
            let (Some(bch), Some(out)) = (bch, out) else { return fail("bake needs <bch> and --out".into()) };
            match bake(root, &bch, eyes, mouth, &out) {
                Ok(name) => crate::tools::ToolOut {
                    stdout: format!("wrote {} ({name}, eyes={eyes:?}, mouth={mouth:?})\n", out.shown()),
                    stderr: String::new(),
                    code: 0,
                },
                Err(e) => fail(e),
            }
        }
        _ => fail("usage: face_expressions scan | bake <bch> [--eyes u,v] [--mouth u,v] --out <png>".into()),
    }
}
