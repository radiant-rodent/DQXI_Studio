//! Game patches that come from their makers' GitHub releases: nothing is shipped with the editor, the newest
//! full release is downloaded when the user imports the version, and later releases are offered as updates.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::net::{self, Release};

/// Version name and the repository whose releases hold its patch.
pub const SOURCES: [(&str, &str); 2] = [("en", "radiant-rodent/dq-xi-3ds-translation-tool"), (crate::wtt::NAME, crate::wtt::REPO)];

pub fn repo(name: &str) -> Option<&'static str> {
    SOURCES.iter().find(|s| s.0 == name).map(|s| s.1)
}

/// What the last look at a patch's releases found (`versions/_patches/<name>.json`), for the "update" mark.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    pub release: Release,
    pub checked: u64,
    /// all full releases with a patch, for the changelog since the one in use
    pub all: Vec<Release>,
}

impl Known {
    /// The releases after `have`, newest first.
    pub fn since(&self, have: &str) -> Vec<&Release> {
        let mut v: Vec<&Release> = self.all.iter().filter(|r| have.is_empty() || net::newer(&r.tag, have)).collect();
        if have.is_empty() || v.is_empty() {
            return vec![&self.release];
        }
        v.sort_by(|a, b| if net::newer(&a.tag, &b.tag) { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater });
        v
    }
}

pub fn dir(root: &Path) -> PathBuf {
    root.join("versions").join("_patches")
}

pub fn known(root: &Path, name: &str) -> Option<Known> {
    let k: Known = serde_json::from_value(crate::game_version::read_json(&dir(root).join(format!("{name}.json")))?).ok()?;
    (!k.release.tag.is_empty()).then_some(k)
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Asks GitHub for the newest full release and remembers the answer.
pub fn check(root: &Path, name: &str) -> Result<Release, String> {
    let list = net::releases(repo(name).ok_or("this version has no download page")?)?;
    let all: Vec<Release> = list.iter().filter(|r| usable(r)).cloned().collect();
    let r = pick(list).ok_or("the download page has no release with a patch file")?;
    let k = Known { release: r.clone(), checked: now(), all };
    let v = serde_json::to_value(&k).map_err(|e| e.to_string())?;
    crate::game_version::write_json_indent1(&dir(root).join(format!("{name}.json")), &v)?;
    Ok(r)
}

fn patch_asset(r: &Release) -> Option<&net::Asset> {
    // World Tree has the same translation as a LayerPatches package (.zip) and for their CIA patcher (.dqxipatch)
    let ends = |e: &str| r.assets.iter().find(|a| {
        let n = a.name.to_ascii_lowercase();
        n.starts_with("dqxi") && n.ends_with(e)
    });
    ends(".zip").or_else(|| ends(".dqxipatch")).or_else(|| ends(".dq11patch"))
}

fn usable(r: &Release) -> bool {
    !r.prerelease && patch_asset(r).is_some()
}

fn pick(list: Vec<Release>) -> Option<Release> {
    list.into_iter()
        .filter(usable)
        .reduce(|a, b| if net::newer(&b.tag, &a.tag) { b } else { a })
}

/// Downloads the patch of a release (or finds it already downloaded) and returns the file.
pub fn fetch(root: &Path, name: &str, r: &Release, progress: &dyn Fn(u64, u64)) -> Result<PathBuf, String> {
    let a = patch_asset(r).ok_or("this release has no patch file")?;
    let safe = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric() || "-_.".contains(*c)).collect::<String>();
    // not every asset name carries its version
    let dst = dir(root).join(format!("{name}-{}-{}", safe(&r.tag), safe(&a.name)));
    if !a.sha256.is_empty() && crate::game_version::sha_file(&dst).as_deref() == Some(a.sha256.as_str()) {
        return Ok(dst);
    }
    net::download(a, &dst, progress)?;
    // the patch it replaces is not needed any more
    for old in std::fs::read_dir(dir(root)).into_iter().flatten().flatten().map(|e| e.path()) {
        let n = old.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if old != dst && n.starts_with(&format!("{name}-")) {
            let _ = std::fs::remove_file(old);
        }
    }
    Ok(dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str, pre: bool, asset: &str) -> Release {
        let a = net::Asset { name: asset.into(), ..Default::default() };
        Release { tag: tag.into(), prerelease: pre, assets: vec![a], ..Default::default() }
    }

    #[test]
    fn picks_the_newest_full_release_with_a_patch() {
        let l = vec![rel("v1.1", false, "dqxi-en-v1.1.zip"), rel("v2", true, "dqxi-en-v2.zip"), rel("v1.2", false, "notes.txt"), rel("v1.10", false, "DQXI_EN_layeredfs.zip")];
        assert_eq!(pick(l).unwrap().tag, "v1.10");
    }
}
