//! The two things the project fetches from the internet: GitHub release lists and release files.
//! Every download is checked against the SHA-256 GitHub publishes for it before it is used.

use crate::paths::Shown;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// lower-case hex; empty when GitHub has none for this file
    pub sha256: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub tag: String,
    pub name: String,
    pub notes: String,
    pub published: String,
    pub prerelease: bool,
    pub page: String,
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn asset(&self, ending: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name.to_ascii_lowercase().ends_with(ending))
    }
}

fn agent(total: Duration) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(total))
        .user_agent(concat!("DQXI-Studio/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn explain(e: ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(403 | 429) => "GitHub is limiting requests from this connection; try again in an hour".into(),
        ureq::Error::StatusCode(404) => "not found on GitHub".into(),
        ureq::Error::StatusCode(c) => format!("GitHub answered with error {c}"),
        e => format!("no connection to GitHub ({e})"),
    }
}

pub(crate) fn parse_releases(v: &Value) -> Vec<Release> {
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["draft"].as_bool() != Some(true))
        .map(|r| Release {
            tag: s(&r["tag_name"]),
            name: r["name"].as_str().filter(|n| !n.is_empty()).or(r["tag_name"].as_str()).unwrap_or_default().into(),
            notes: s(&r["body"]).replace("\r\n", "\n"),
            published: s(&r["published_at"]),
            prerelease: r["prerelease"].as_bool().unwrap_or(false),
            page: s(&r["html_url"]),
            assets: r["assets"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| Asset {
                    name: s(&a["name"]),
                    url: s(&a["browser_download_url"]),
                    size: a["size"].as_u64().unwrap_or(0),
                    sha256: a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).unwrap_or_default().to_ascii_lowercase(),
                })
                .collect(),
        })
        .collect()
}

/// Published releases of `owner/name`, newest first (drafts are never in the list).
pub fn releases(repo: &str) -> Result<Vec<Release>, String> {
    let url = format!("https://api.github.com/repos/{repo}/releases?per_page=30");
    let text = agent(Duration::from_secs(30))
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(explain)?
        .body_mut()
        .with_config()
        .limit(16 << 20)
        .read_to_string()
        .map_err(explain)?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("unreadable answer from GitHub: {e}"))?;
    Ok(parse_releases(&v))
}

/// Downloads a release file to `dst`. The file only appears under its name once its checksum matched.
pub fn download(asset: &Asset, dst: &Path, progress: &dyn Fn(u64, u64)) -> Result<(), String> {
    if !asset.url.starts_with("https://github.com/") {
        return Err(format!("{}: not a GitHub release file", asset.name));
    }
    if asset.sha256.len() != 64 {
        return Err(format!("{}: GitHub lists no checksum for this file, so it cannot be verified", asset.name));
    }
    if let Some(d) = dst.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let part = dst.with_file_name(format!("{}.part", dst.file_name().unwrap_or_default().to_string_lossy()));
    let res = (|| -> Result<(), String> {
        let mut resp = agent(Duration::from_secs(1800)).get(&asset.url).call().map_err(explain)?;
        let mut body = resp.body_mut().as_reader();
        let mut f = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.shown()))?;
        let (mut h, mut buf, mut done) = (Sha256::new(), vec![0u8; 1 << 16], 0u64);
        loop {
            let n = body.read(&mut buf).map_err(|e| format!("the download stopped: {e}"))?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            done += n as u64;
            progress(done, asset.size);
        }
        f.sync_all().map_err(|e| e.to_string())?;
        let got: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if got != asset.sha256 {
            return Err(format!("{}: the download is damaged (checksum differs)", asset.name));
        }
        Ok(())
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, dst).map_err(|e| format!("{}: {e}", dst.shown()))
}

/// The numbers of a version or tag: "v1.10.2" -> [1, 10, 2].
pub fn version_numbers(s: &str) -> Vec<u64> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let core = s.split(['-', '+', ' ']).next().unwrap_or("");
    core.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// Whether `a` is a later version than `b`; "1.2.0" is later than "1.2.0-beta1".
pub fn newer(a: &str, b: &str) -> bool {
    let (mut x, mut y) = (version_numbers(a), version_numbers(b));
    let n = x.len().max(y.len());
    x.resize(n, 0);
    y.resize(n, 0);
    let pre = |s: &str| s.split_once('-').map(|(_, p)| p.to_string());
    match x.cmp(&y) {
        std::cmp::Ordering::Equal => match (pre(a), pre(b)) {
            (None, Some(_)) => true,
            (Some(p), Some(q)) => {
                // beta10 after beta9
                let num = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>().parse::<u64>().unwrap_or(0);
                let word = |s: &str| s.chars().filter(|c| !c.is_ascii_digit()).collect::<String>();
                (word(&p), num(&p)) > (word(&q), num(&q))
            }
            _ => false,
        },
        o => o.is_gt(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare() {
        assert!(newer("v0.10.0", "0.9.9") && !newer("0.2.0", "v0.2.0") && newer("1.1", "1"));
        assert!(newer("0.2.0", "0.2.0-beta1") && !newer("0.2.0-beta1", "0.2.0"));
        assert!(newer("0.2.0-beta10", "0.2.0-beta9") && newer("0.3.0-beta1", "0.2.0"));
    }

    #[test]
    fn reads_a_release_list() {
        let v = serde_json::json!([
            {"tag_name": "v2", "draft": true},
            {"tag_name": "v1", "name": "", "body": "a\r\nb", "prerelease": true, "assets": [
                {"name": "X.zip", "browser_download_url": "https://github.com/x", "size": 3, "digest": "sha256:AB"}]}
        ]);
        let r = parse_releases(&v);
        assert_eq!((r.len(), r[0].name.as_str(), r[0].notes.as_str(), r[0].prerelease), (1, "v1", "a\nb", true));
        assert_eq!(r[0].asset(".zip").unwrap().sha256, "ab");
    }
}
