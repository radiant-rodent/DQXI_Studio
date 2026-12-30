//! New versions of DQXI Studio from its GitHub releases. Prereleases are only offered to people who ask for
//! them. The downloaded exe replaces itself; a build from a clone is only told where to look.

use dqxi_formats::paths::Shown;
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

/// What changed in every version.
pub fn changelog_url() -> String {
    format!("{PAGE}/blob/main/CHANGELOG.md")
}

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
    /// the same for the game patches: version name -> release
    pub dismissed_patches: std::collections::BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { auto: true, prereleases: false, dismissed: String::new(), dismissed_patches: Default::default() }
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
    /// the game patch whose update window is open
    pub patch: Option<String>,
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
        let mut u = Self { settings, open: false, patch: None, releases: vec![], looking: None, error: None, asked: false, download: None };
        let off = cfg!(test) || std::env::var("DQXI_NO_UPDATE_CHECK").is_ok_and(|v| v == "1");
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
        let (root, asked) = (root.to_path_buf(), self.asked);
        std::thread::spawn(move || {
            let _ = tx.send(Found::App(test_releases().unwrap_or_else(|| net::releases(REPO))));
            // the translation patches in use: at most twice a day, unless the user asked
            for (name, _) in online::SOURCES {
                let used = dqxi_formats::game_version::manifest_path(&root, name).is_file();
                let old = online::known(&root, name).is_none_or(|k| online::now().saturating_sub(k.checked) > 12 * 3600);
                if used && (old || asked) && dqxi_formats::game_version::from_release(&root, name) {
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

    pub fn looking(&self) -> bool {
        self.looking.is_some()
    }

    /// Opens the update window for the patch in use once per release.
    pub fn offer_patch(&mut self, versions: &crate::data::versions::GameVersions) {
        let new = versions.list.iter().find(|v| v.name == versions.active).and_then(|v| Some((&v.name, v.newer.as_ref()?)));
        if let Some((name, _)) = new.filter(|(n, t)| self.settings.auto && !t.is_empty() && self.settings.dismissed_patches.get(*n) != Some(*t)) {
            self.patch = Some(name.clone());
        }
    }

    pub fn dismiss_patch(&mut self, name: &str, tag: &str) {
        self.settings.dismissed_patches.insert(name.into(), tag.into());
        self.save();
        self.patch = None;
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
            let mut new = with_ending(&exe, "new");
            if !writable(&new) {
                // the exe lies in Program Files: only putting the new one in place needs an administrator
                new = workspace::settings_dir().join(new.file_name().unwrap_or_default());
            }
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
        let r = if new.parent() == exe.parent() { swap(&exe, new) } else { swap_as_admin(&exe, new) };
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
    std::fs::rename(exe, &old).map_err(|e| format!("{}: {e}", exe.shown()))?;
    // copied, not moved: the file gets the permissions of its new folder
    std::fs::copy(new, exe).map_err(|e| {
        let _ = std::fs::remove_file(exe);
        let _ = std::fs::rename(&old, exe);
        format!("{}: {e}", new.shown())
    })?;
    let _ = std::fs::remove_file(new);
    Ok(())
}

/// Whether this user may write a file at `path`.
fn writable(path: &Path) -> bool {
    let ok = std::fs::File::create(path).is_ok();
    let _ = std::fs::remove_file(path);
    ok
}

/// The argument that makes the exe put a downloaded version in its own place and end.
const REPLACE: &str = "--replace-with";

/// `DQXI-Studio.exe --replace-with <new exe>`: the exit code, `None` for a normal start.
pub fn replace_mode() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != REPLACE {
        return None;
    }
    let new = PathBuf::from(args.next()?);
    let done = std::env::current_exe().map_err(|e| e.to_string()).and_then(|exe| swap(&exe, &new));
    Some(i32::from(done.is_err()))
}

/// Lets Windows ask for permission, then swaps the exe from a second process that has it.
#[cfg(windows)]
fn swap_as_admin(exe: &Path, new: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let (verb, file) = (wide("runas".as_ref()), wide(exe.as_os_str()));
    let mut args = std::ffi::OsString::from(format!("{REPLACE} \""));
    args.push(new);
    args.push("\"");
    let args = wide(&args);
    // SAFETY: a zeroed SHELLEXECUTEINFOW is valid, the strings outlive the call, and the process handle is
    // used only after success and closed once.
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = args.as_ptr();
        if ShellExecuteExW(&mut info) == 0 || info.hProcess.is_null() {
            return Err(format!("{} needs an administrator to change it, and permission was not given", exe.shown()));
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1;
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        if code == 0 { Ok(()) } else { Err(format!("{} could not be replaced", exe.shown())) }
    }
}

#[cfg(not(windows))]
fn swap_as_admin(exe: &Path, _: &Path) -> Result<(), String> {
    Err(format!("{}: no permission to write here", exe.shown()))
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
        assert!(writable(&d.join("b")) && !d.join("b").exists() && !writable(&d.join("none/b")));
        swap(&exe, &new).unwrap();
        assert!(!new.exists());
        assert_eq!((std::fs::read(&exe).unwrap(), std::fs::read(d.join("a.exe.old")).unwrap()), (b"2".to_vec(), b"1".to_vec()));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
