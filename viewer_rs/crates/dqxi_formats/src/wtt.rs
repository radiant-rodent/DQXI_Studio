//! The human-made English patch by the World Tree Translation team. This project is not affiliated with
//! them: nothing of theirs is shipped here. The patch is downloaded from their own GitHub releases, and
//! every place that shows it names them.

use std::path::Path;

use serde_json::{Map, Value};

pub const NAME: &str = "wtt";
pub const LABEL: &str = "World Tree Translation";
pub const REPO: &str = "World-Tree-Translation/DragonQuestXI3DSTranslation";
pub const PAGE: &str = "https://github.com/World-Tree-Translation/DragonQuestXI3DSTranslation";
pub const TEAM: &str = "colobonema, dqxdude, monkhey, Omar and Merryu";
const TITLE_ID: &str = "0004000000199200";

/// True for the files of a LayerPatches package or of their CIA patch.
pub fn is_package(entries: &[(String, Vec<u8>)]) -> bool {
    entries.iter().any(|(n, _)| n == "code.bps" || n == "exefs/code.bps" || (n.starts_with("romfs/") && n.ends_with(".bps")))
}

type PatchFiles = (std::collections::BTreeMap<String, Vec<u8>>, Option<Vec<u8>>, Map<String, Value>);

/// Applies a package to the retail files.
pub fn read_package(root: &Path, entries: Vec<(String, Vec<u8>)>, progress: &(dyn Fn(usize, usize) + Sync)) -> Result<PatchFiles, String> {
    use rayon::prelude::*;
    let find = |n: &str| entries.iter().find(|(m, _)| m == n).map(|(_, d)| &d[..]);
    let json = |n: &str| -> Result<Option<Value>, String> {
        find(n).map(|d| serde_json::from_slice(d).map_err(|e| format!("{n}: {e}"))).transpose()
    };
    let newer = "this patch was made for a newer format; look for a DQXI Studio update";
    let mut info = Map::new();
    info.insert("kind".into(), "layerpatches".into());
    let mut results = std::collections::HashMap::new();
    if let Some(p) = json("patch.json")? {
        if p["format"].as_u64() != Some(1) {
            return Err(newer.into());
        }
        if p["title_id"].as_str().is_some_and(|t| !t.eq_ignore_ascii_case(TITLE_ID)) {
            return Err("this patch is for another game".into());
        }
        for (to, from) in [("name", "name"), ("patch_version", "version"), ("author", "author")] {
            info.insert(to.into(), p[from].clone());
        }
    } else if let Some(m) = json("manifest.json")? {
        if m["format"].as_str() != Some("dqxi-cia-patch") || m["format_version"].as_u64() != Some(2) {
            return Err(newer.into());
        }
        let v = m["patch_version"].as_str().unwrap_or_default();
        info.insert("patch_version".into(), v.rsplit("-v").next().unwrap_or(v).into());
        for f in m["files"].as_array().into_iter().flatten() {
            if let (Some(p), Some(s)) = (f["patch"].as_str(), f["result_sha256"].as_str()) {
                results.insert(p.to_string(), s.to_string());
            }
        }
    } else {
        return Err("the package has no patch.json".into());
    }
    let romfs = root.join("game_data").join("romfs");
    let todo: Vec<&(String, Vec<u8>)> =
        entries.iter().filter(|(n, _)| n.starts_with("romfs/") || matches!(n.as_str(), "code.bps" | "exefs/code.bps")).collect();
    let done = std::sync::atomic::AtomicUsize::new(0);
    let out: Vec<(Option<String>, Vec<u8>)> = todo
        .par_iter()
        .map(|(n, d)| {
            progress(done.fetch_add(1, std::sync::atomic::Ordering::Relaxed), todo.len());
            let target = n.strip_suffix(".bps");
            let Some(rel) = n.strip_prefix("romfs/") else {
                let retail = std::fs::read(crate::game_version::retail_code_path(root)).map_err(|e| format!("game code: {e}"))?;
                return Ok((None, crate::bps::apply(&retail, d).map_err(|e| format!("game code: {e}"))?));
            };
            let Some(_) = target else {
                return Ok((Some(format!("/{rel}")), d.clone())); // a whole replacement file
            };
            let rel = rel.trim_end_matches(".bps");
            let src = crate::paths::join_parts(&romfs, &crate::paths::safe_parts(rel));
            let src = std::fs::read(&src).map_err(|_| format!("{rel}: not in the extracted game"))?;
            let data = crate::bps::apply(&src, d).map_err(|e| format!("{rel}: {e}"))?;
            if results.get(n).is_some_and(|s| *s != crate::game_version::sha(&data)) {
                return Err(format!("{rel}: the rebuilt file differs from the patch's checksum"));
            }
            Ok((Some(format!("/{rel}")), data))
        })
        .collect::<Result<_, String>>()?;
    let (mut files, mut code) = (std::collections::BTreeMap::new(), None);
    for (path, data) in out {
        match path {
            Some(p) => {
                files.insert(p, data);
            }
            None => code = Some(data),
        }
    }
    Ok((files, code, info))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both of their packages give the files their manifest lists (needs the game and the downloads:
    /// DQXI_WTT_TEST = the folder holding them).
    #[test]
    fn whole_package() {
        let Ok(d) = std::env::var("DQXI_WTT_TEST") else { return };
        let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        // a tree with the retail files, whichever version the project is on
        let root = Path::new(&d).join("retail_root");
        let orig = crate::game_version::load_manifest(&real, "original").unwrap();
        let read = |n: &str| {
            let raw = std::fs::read(Path::new(&d).join(n)).unwrap();
            let entries = crate::game_version::read_zip_entries(&raw).unwrap();
            for rel in entries.iter().filter(|e| e.0.starts_with("romfs/")).map(|e| format!("game_data/{}", e.0.trim_end_matches(".bps"))).chain(["original/exefs/code.decompressed.bin".to_string()]) {
                let src = orig["files"][&rel].as_str().map(|d| crate::game_version::blob_path(&real, d)).unwrap_or(real.join(&rel));
                std::fs::create_dir_all(root.join(&rel).parent().unwrap()).unwrap();
                std::fs::copy(src, root.join(&rel)).unwrap();
            }
            read_package(&root, entries, &|_, _| {}).unwrap()
        };
        // checked against 928 sha256 of the manifest while reading
        let (a, ca, ia) = read("dqxi-en-v1.1.dqxipatch");
        let (b, cb, ib) = read("dqxi-en-v1.1.zip");
        let diff: Vec<_> = a.iter().filter(|(k, v)| b.get(*k) != Some(v)).map(|x| x.0).collect();
        eprintln!("{} files, code {:?} {:?}, {:?} {:?}, differ: {diff:?}", a.len(), ca.map(|c| c.len()), cb.map(|c| c.len()), ia["patch_version"], ib["patch_version"]);
        assert_eq!(a.len(), b.len());
        assert_eq!(diff, ["/ui/title.pack"]);
    }
}
