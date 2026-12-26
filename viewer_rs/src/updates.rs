//! New versions of DQXI Studio from its GitHub releases. Prereleases are only offered to people who ask for
//! them. The downloaded exe replaces itself; a build from a clone is only told where to look.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use dqxi_formats::net::{self, Release};
use dqxi_formats::online;
use serde::{Deserialize, Serialize};

use crate::workspace;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO: &str = "radiant-rodent/DQXI_Studio";
pub const PAGE: &str = "https://github.com/radiant-rodent/DQXI_Studio";

/// A page of the guides; the downloaded exe does not carry them.
pub fn doc_url(rel: &str) -> String {
    format!("{PAGE}/blob/main/docs/{rel}")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// look for updates when the app starts
    pub auto: bool,
    /// also offer prereleases
    pub prereleases: bool,
    /// the version the user said "Later" to: not shown on its own again
    pub dismissed: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self { auto: true, prereleases: false, dismissed: String::new() }
    }
}

enum Found {
    App(Result<Vec<Release>, String>),
    /// a game patch's releases were looked up
    Patches,
}

enum Download {
    Running(Arc<AtomicU64>, u64, Receiver<Result<PathBuf, String>>),
    Ready(PathBuf),
    Failed(String),
}

pub struct Updates {
    pub settings: Settings,
    pub open: bool,
    releases: Vec<Release>,
    looking: Option<Receiver<Found>>,
    error: Option<String>,
    /// the user asked (Help menu), so say "up to date" too
    asked: bool,
    download: Option<Download>,
}

/// The release to offer: the newest one after `current`.
fn offer<'a>(list: &'a [Release], current: &str, prereleases: bool) -> Option<&'a Release> {
    list.iter()
        .filter(|r| (prereleases || !r.prerelease) && net::newer(&r.tag, current))
        .reduce(|a, b| if net::newer(&b.tag, &a.tag) { b } else { a })
}

/// What changed between `current` and `to`, newest first.
fn changes<'a>(list: &'a [Release], current: &str, to: &Release) -> Vec<&'a Release> {
    let mut v: Vec<&Release> = list
        .iter()
        .filter(|r| net::newer(&r.tag, current) && !net::newer(&r.tag, &to.tag) && (!r.prerelease || r.tag == to.tag))
        .collect();
    v.sort_by(|a, b| if net::newer(&a.tag, &b.tag) { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater });
    v
}

/// Debug builds can show the update window for a list of releases in a file (`DQXI_TEST_RELEASES`).
fn test_releases() -> Option<Result<Vec<Release>, String>> {
    let file = std::env::var_os("DQXI_TEST_RELEASES").filter(|_| cfg!(debug_assertions))?;
    Some(std::fs::read_to_string(file).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string())))
}

fn settings_file() -> PathBuf {
    workspace::settings_dir().join("updates.json")
}

impl Updates {
    pub fn new(root: &Path) -> Self {
        let settings: Settings = std::fs::read_to_string(settings_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let mut u = Self { settings, open: false, releases: vec![], looking: None, error: None, asked: false, download: None };
        let off = std::env::var("DQXI_NO_UPDATE_CHECK").is_ok_and(|v| v == "1");
        if u.settings.auto && !off {
            u.look(root);
        }
        u
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(workspace::settings_dir());
        let _ = std::fs::write(settings_file(), serde_json::to_string_pretty(&self.settings).unwrap_or_default());
    }

    /// "Search for updates" in the Help menu.
    pub fn ask(&mut self, root: &Path) {
        self.open = true;
        self.asked = true;
        if !matches!(self.download, Some(Download::Running(..) | Download::Ready(_))) {
            self.download = None;
            self.look(root);
        }
    }

    fn look(&mut self, root: &Path) {
        if self.looking.is_some() {
            return;
        }
        self.error = None;
        let (tx, rx) = channel();
        self.looking = Some(rx);
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(Found::App(test_releases().unwrap_or_else(|| net::releases(REPO))));
            // the translation patches in use: at most twice a day
            for (name, _) in online::SOURCES {
                let used = dqxi_formats::game_version::manifest_path(&root, name).is_file();
                let old = online::known(&root, name).is_none_or(|k| online::now().saturating_sub(k.checked) > 12 * 3600);
                if used && old && dqxi_formats::game_version::from_release(&root, name) {
                    let _ = online::check(&root, name);
                }
            }
            let _ = tx.send(Found::Patches);
        });
    }

    /// Takes over what the background look found. True when the game versions should be read again.
    pub fn poll(&mut self, ctx: &eframe::egui::Context) -> bool {
        let mut reread = false;
        if let Some(rx) = &self.looking {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
            match rx.try_recv() {
                Ok(Found::App(Ok(list))) => {
                    self.releases = list;
                    let new = self.offered().map(|r| r.tag.clone());
                    self.open |= new.is_some_and(|t| t != self.settings.dismissed);
                }
                // only worth a word when the user asked
                Ok(Found::App(Err(e))) => self.error = Some(e),
                Ok(Found::Patches) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.looking = None;
                    reread = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(Download::Running(_, _, rx)) = &self.download {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            if let Ok(r) = rx.try_recv() {
                self.download = Some(r.map_or_else(Download::Failed, Download::Ready));
            }
        }
        reread
    }

    pub fn offered(&self) -> Option<&Release> {
        offer(&self.releases, VERSION, self.settings.prereleases)
    }

    pub fn changes(&self) -> Vec<&Release> {
        self.offered().map(|to| changes(&self.releases, VERSION, to)).unwrap_or_default()
    }

    /// What to say while there is nothing to offer.
    pub fn message(&self) -> Option<String> {
        if self.offered().is_some() {
            return None;
        }
        Some(match (&self.error, &self.looking) {
            (Some(e), _) => format!("Could not look for updates: {e}"),
            (None, Some(_)) if self.releases.is_empty() => "Looking for updates\u{2026}".into(),
            _ => "You have the newest version.".into(),
        })
    }

    pub fn dismiss(&mut self) {
        if let Some(t) = self.offered().map(|r| r.tag.clone()) {
            self.settings.dismissed = t;
            self.save();
        }
        self.open = false;
        self.asked = false;
    }

    pub fn start_download(&mut self) {
        let Some(a) = self.offered().and_then(|r| r.asset(".exe")).cloned() else { return };
        let Ok(exe) = std::env::current_exe() else { return };
        let done = Arc::new(AtomicU64::new(0));
        let (tx, rx) = channel();
        self.download = Some(Download::Running(done.clone(), a.size, rx));
        std::thread::spawn(move || {
            // beside the running exe, so putting it in place is a rename on the same drive
            let new = with_ending(&exe, "new");
            let r = net::download(&a, &new, &|n, _| done.store(n, Ordering::Relaxed));
            let _ = tx.send(r.map(|()| new));
        });
    }

    /// (done, total) bytes while downloading
    pub fn progress(&self) -> Option<(u64, u64)> {
        match &self.download {
            Some(Download::Running(n, total, _)) => Some((n.load(Ordering::Relaxed), *total)),
            _ => None,
        }
    }

    pub fn failed(&self) -> Option<&str> {
        match &self.download {
            Some(Download::Failed(e)) => Some(e),
            _ => None,
        }
    }

    pub fn ready(&self) -> bool {
        matches!(self.download, Some(Download::Ready(_)))
    }

    /// Puts the downloaded exe in place of this one; the caller starts it.
    pub fn install(&mut self) -> Result<(), String> {
        let Some(Download::Ready(new)) = &self.download else { return Err("nothing was downloaded".into()) };
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let r = swap(&exe, new);
        self.download = r.as_ref().err().map(|e| Download::Failed(e.clone()));
        r
    }
}

fn with_ending(exe: &Path, ending: &str) -> PathBuf {
    exe.with_file_name(format!("{}.{ending}", exe.file_name().unwrap_or_default().to_string_lossy()))
}

/// Windows lets a running exe be renamed, not overwritten.
fn swap(exe: &Path, new: &Path) -> Result<(), String> {
    let old = with_ending(exe, "old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old).map_err(|e| format!("{}: {e}", exe.display()))?;
    std::fs::rename(new, exe).map_err(|e| {
        let _ = std::fs::rename(&old, exe);
        format!("{}: {e}", new.display())
    })
}

/// Removes the previous exe after an update (it may still be closing).
pub fn clean_up() {
    let Ok(exe) = std::env::current_exe() else { return };
    let old = with_ending(&exe, "old");
    if workspace::STANDALONE && old.is_file() {
        std::thread::spawn(move || {
            for _ in 0..20 {
                if std::fs::remove_file(&old).is_ok() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str, prerelease: bool) -> Release {
        Release { tag: tag.into(), prerelease, ..Default::default() }
    }

    #[test]
    fn prereleases_are_not_advertised() {
        let l = [rel("v0.5.0-beta1", true), rel("v0.4.0", false), rel("v0.3.0", false), rel("v0.2.0", false)];
        assert_eq!(offer(&l, "0.2.0", false).unwrap().tag, "v0.4.0");
        assert_eq!(offer(&l, "0.2.0", true).unwrap().tag, "v0.5.0-beta1");
        assert!(offer(&l, "0.4.0", false).is_none());
        // someone on the prerelease gets the full release after it
        assert_eq!(offer(&[rel("v0.5.0", false)], "0.5.0-beta1", false).unwrap().tag, "v0.5.0");
        let tags: Vec<_> = changes(&l, "0.2.0", &l[1]).iter().map(|r| r.tag.clone()).collect();
        assert_eq!(tags, ["v0.4.0", "v0.3.0"]);
    }

    #[test]
    fn swaps_the_exe() {
        let d = std::env::temp_dir().join(format!("dqxi_swap_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (exe, new) = (d.join("a.exe"), d.join("a.exe.new"));
        std::fs::write(&exe, "1").unwrap();
        assert!(swap(&exe, &new).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"1", "a failed update leaves the old exe");
        std::fs::write(&new, "2").unwrap();
        swap(&exe, &new).unwrap();
        assert_eq!((std::fs::read(&exe).unwrap(), std::fs::read(d.join("a.exe.old")).unwrap()), (b"2".to_vec(), b"1".to_vec()));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
