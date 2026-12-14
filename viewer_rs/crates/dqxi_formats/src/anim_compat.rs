//! Which skeletal animations work on which rig: `game_assets/animations/compat.json`, the port of
//! `tools/anim_compat.py` (the `write` step is byte-identical to it).
//!
//! Pipeline (`dqxi anim-compat`), working files in `build/anim_compat/`:
//!
//! 1. `list.txt`: every `.bch` under `game_data/packs`;
//! 2. `SpicaRef skeletons list.txt skeletons.json`: bones and skeletal animations per file;
//! 3. `models.txt` (rigged models, >= 2 bones) and `animfiles.txt` (files with skeletal animations);
//! 4. `SpicaRef compat models.txt animfiles.txt compat_full.json`: every skeleton posed with every animation whose
//!    tracks are mostly its bones, scored by joint stretch, limb direction and mesh stretch (tools/spica_ref/Compat.cs);
//! 5. `write`: an animation works on a rig when it fits about as well as on its reference rig
//!    (joint - ref_joint <= 0.15) and points the limbs the same way (dir <= 20 deg).
//!
//! compat.json: `{"version": 1, "rule": "...", "models": {"<model stem>": <skeleton index>},
//! "skeletons": [{"models": [...], "bones": [...], "sets": {"<set>": "*" | ["<anim>", ...]}}]}`; a set is a motion
//! folder under 3d/motion or "cs/<path>" for other animation BCH, "*" = every animation in it works.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::json::{dumps_tight, load_file, Py};

const MAX_DJOINT: f64 = 0.15;
const MAX_DIR: f64 = 20.0;
const MAX_MESH: f64 = 20.0;
const RULE: &str = "joint - ref_joint <= 0.15 and dir <= 20.0 deg (or unknown) and mesh <= 20.0";

fn work(root: &Path) -> PathBuf {
    root.join("build").join("anim_compat")
}

fn packs(root: &Path) -> PathBuf {
    root.join("game_data").join("packs")
}

pub fn spica_exe(root: &Path) -> PathBuf {
    root.join("tools").join("spica_ref").join("bin").join("Release").join("net9.0").join("SpicaRef.exe")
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

fn num(v: Option<&Py>) -> f64 {
    v.and_then(Py::as_float).unwrap_or(0.0)
}

fn works(row: &[Py]) -> bool {
    let (mesh, joint, direc, ref_joint) = (num(row.get(2)), num(row.get(3)), num(row.get(5)), num(row.get(6)));
    let is_ref = match row.get(7) {
        Some(Py::Bool(b)) => *b,
        Some(v) => num(Some(v)) != 0.0,
        None => false,
    };
    if is_ref {
        return mesh <= MAX_MESH;
    }
    mesh <= MAX_MESH && joint - ref_joint <= MAX_DJOINT && (direc < 0.0 || direc <= MAX_DIR)
}

/// `Path(m).stem` of a Windows path.
fn stem(m: &str) -> String {
    let name = m.rsplit(['/', '\\']).next().unwrap_or(m);
    match name.rfind('.') {
        Some(d) if d > 0 => name[..d].to_string(),
        _ => name.to_string(),
    }
}

/// Step 5: compat.json from SpicaRef's scores.
pub fn write(root: &Path, src: &Path) -> Result<String, String> {
    let d = load_file(src)?;
    let files: Vec<String> = d.get("anim_files").and_then(Py::as_list).unwrap_or(&[]).iter().map(|f| f.as_str().unwrap_or("").to_string()).collect();
    let empty: Vec<Py> = Vec::new();
    let names: Vec<&[Py]> = d.get("anim_names").and_then(Py::as_list).unwrap_or(&[]).iter().map(|n| n.as_list().unwrap_or(&empty)).collect();
    let set_of: Vec<String> = files.iter().map(|f| set_name(root, f)).collect();
    let mut sets_total: HashMap<&str, usize> = HashMap::new();
    for (fi, s) in set_of.iter().enumerate() {
        *sets_total.entry(s).or_default() += names.get(fi).map_or(0, |n| n.len());
    }
    let mut out_models: Vec<(String, Py)> = Vec::new();
    let mut model_at: HashMap<String, usize> = HashMap::new();
    let mut out_skels: Vec<Py> = Vec::new();
    let (mut pairs, mut ok_pairs) = (0usize, 0usize);
    for (si, s) in d.get("skeletons").and_then(Py::as_list).unwrap_or(&[]).iter().enumerate() {
        let mut good: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        for row in s.get("results").and_then(Py::as_list).unwrap_or(&[]) {
            let row = row.as_list().unwrap_or(&[]);
            pairs += 1;
            if works(row) {
                ok_pairs += 1;
                let fi = row.first().and_then(Py::as_int).unwrap_or(0) as usize;
                let ai = row.get(1).and_then(Py::as_int).unwrap_or(0) as usize;
                let name = names.get(fi).and_then(|n| n.get(ai)).and_then(Py::as_str).ok_or("compat_full.json: bad animation index")?;
                good.entry(&set_of[fi]).or_default().insert(name.to_string());
            }
        }
        let mut sets = Py::dict();
        for (k, v) in good {
            if v.len() == sets_total[k] {
                sets.set(k, "*");
            } else {
                sets.set(k, v.into_iter().collect::<Vec<_>>());
            }
        }
        let stems: BTreeSet<String> = s.get("models").and_then(Py::as_list).unwrap_or(&[]).iter().map(|m| stem(m.as_str().unwrap_or(""))).collect();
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
        sk.set("models", stems.into_iter().collect::<Vec<_>>()).set("bones", s.get("bones").cloned().unwrap_or(Py::Null)).set("sets", sets);
        out_skels.push(sk);
    }
    let with_any = out_skels.iter().filter(|s| !s.get("sets").map(Py::items).unwrap_or(&[]).is_empty()).count();
    let (n_models, n_skels) = (out_models.len(), out_skels.len());
    let mut doc = Py::dict();
    doc.set("version", 1).set("rule", RULE).set("models", Py::Dict(out_models)).set("skeletons", Py::List(out_skels));
    let out = root.join("game_assets").join("animations").join("compat.json");
    fs::create_dir_all(out.parent().unwrap()).map_err(|e| e.to_string())?;
    let text = dumps_tight(&doc, true);
    fs::write(&out, text.as_bytes()).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(format!(
        "{pairs} scored pairs, {ok_pairs} work; {n_models} models / {n_skels} skeletons, {with_any} skeletons with at least one working animation -> game_assets/animations/compat.json ({} KB)",
        text.len() / 1024
    ))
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

fn spica(root: &Path, args: &[&Path], what: &str, log: &dyn Fn(String)) -> Result<(), String> {
    let exe = spica_exe(root);
    if !exe.is_file() {
        return Err(format!("{} is missing: build tools/spica_ref (dotnet build -c Release)", exe.display()));
    }
    let mut cmd = Command::new(&exe);
    cmd.arg(what).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    log(format!("SpicaRef {what} ..."));
    let out = cmd.output().map_err(|e| format!("cannot run SpicaRef: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err.lines().rev().take(8).collect();
        return Err(format!("SpicaRef {what} failed\n{}", tail.into_iter().rev().collect::<Vec<_>>().join("\n")));
    }
    Ok(())
}

/// The whole pipeline (several minutes: step 4 poses about 1,500 skeletons with 2,000 animation files).
pub fn build(root: &Path, log: &dyn Fn(String)) -> Result<(), String> {
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let w = work(&root);
    fs::create_dir_all(&w).map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    bch_files(&packs(&root), &mut files);
    let list = w.join("list.txt");
    fs::write(&list, files.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n")).map_err(|e| e.to_string())?;
    log(format!("{} BCH files", files.len()));
    let sk = w.join("skeletons.json");
    spica(&root, &[&list, &sk], "skeletons", log)?;
    let d = load_file(&sk)?;
    let mut models = Vec::new();
    let mut anims = Vec::new();
    for (k, v) in d.items() {
        if v.get("bones").and_then(Py::as_list).is_some_and(|b| b.len() >= 2) {
            models.push(k.clone());
        }
        if v.get("anims").and_then(Py::as_list).is_some_and(|a| !a.is_empty()) {
            anims.push(k.clone());
        }
    }
    let (mt, at) = (w.join("models.txt"), w.join("animfiles.txt"));
    fs::write(&mt, models.join("\n")).map_err(|e| e.to_string())?;
    fs::write(&at, anims.join("\n")).map_err(|e| e.to_string())?;
    log(format!("{} rigged models, {} animation BCH", models.len(), anims.len()));
    let full = w.join("compat_full.json");
    spica(&root, &[&mt, &at, &full], "compat", log)?;
    log(write(&root, &full)?);
    Ok(())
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
