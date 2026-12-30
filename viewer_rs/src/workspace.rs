//! Where the project lives: the clone the exe was built in, or, for the downloaded exe, a folder the
//! user chose once. The downloaded exe carries the repository's data files and writes them there.

use dqxi_formats::paths::Shown;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// The exe from the release page (as opposed to one built from a clone).
pub const STANDALONE: bool = cfg!(feature = "standalone");
const MARKER: &str = "dqxi_studio.json";

/// A clone of the repository: the folder holding tools/ and viewer_rs/ (a fresh clone has no game data yet).
pub fn is_clone(p: &Path) -> bool {
    p.join("tools").is_dir() && p.join("viewer_rs").is_dir()
}

/// `%APPDATA%\DQXI Studio`: the chosen folder and what the update check remembers.
pub fn settings_dir() -> PathBuf {
    let base = std::env::var_os("DQXI_SETTINGS_DIR").map(PathBuf::from);
    base.unwrap_or_else(|| std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("DQXI Studio"))
}

/// The project to open: the one that was open last, if there are several.
pub fn find() -> Option<PathBuf> {
    let main = find_main()?;
    if cfg!(test) || std::env::var_os("DQXI_PROJECT_ROOT").is_some() {
        return Some(main);
    }
    Some(dqxi_formats::projects::last(&main).unwrap_or(main))
}

/// The main project folder; `None` when the downloaded exe has not been given one yet.
pub fn find_main() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("DQXI_PROJECT_ROOT").map(PathBuf::from).filter(|p| p.exists()) {
        return Some(p);
    }
    let exe = std::env::current_exe().ok()?;
    if let Some(p) = exe.ancestors().skip(1).find(|p| is_clone(p) || p.join(MARKER).is_file()) {
        return Some(p.to_path_buf());
    }
    #[cfg(not(feature = "standalone"))]
    if let Some(p) = Path::new(env!("CARGO_MANIFEST_DIR")).parent().filter(|p| is_clone(p)) {
        return Some(p.to_path_buf());
    }
    let chosen = std::fs::read_to_string(settings_dir().join("folder.txt")).ok()?;
    let p = PathBuf::from(chosen.trim());
    (is_clone(&p) || p.join(MARKER).is_file()).then_some(p)
}

/// Where a new project goes unless the user picks another folder. Not in Documents: that is often synced
/// to OneDrive, and the game data is about 25 GB.
pub fn suggested() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\")).join("DQXI Studio")
}

/// What is wrong with a folder as a project folder, or `Ok`.
pub fn check(p: &Path) -> Result<(), String> {
    if !p.is_absolute() {
        return Err("Choose a folder with its full path, such as D:\\DQXI Studio".into());
    }
    if p.is_file() {
        return Err("This is a file, not a folder".into());
    }
    if is_clone(p) || p.join(MARKER).is_file() {
        return Ok(());
    }
    if std::fs::read_dir(p).is_ok_and(|mut d| d.next().is_some()) {
        return Err("This folder already holds other files. Choose an empty or a new folder.".into());
    }
    Ok(())
}

/// Makes `p` the project folder: creates it, writes the data files, remembers it for the next start.
pub fn choose(p: &Path) -> Result<(), String> {
    check(p)?;
    let bad = |e: std::io::Error| format!("{}: {e}", p.shown());
    std::fs::create_dir_all(p).map_err(bad)?;
    if !is_clone(p) && !p.join(MARKER).is_file() {
        write_marker(p, "").map_err(bad)?;
    }
    prepare(p)?;
    let dir = settings_dir();
    std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join("folder.txt"), p.to_string_lossy().as_bytes())).map_err(|e| format!("{}: {e}", dir.shown()))
}

fn write_marker(root: &Path, data: &str) -> std::io::Result<()> {
    let v = json!({"about": "DQXI Studio project folder", "data": data});
    std::fs::write(root.join(MARKER), serde_json::to_string_pretty(&v).unwrap_or_default() + "\n")
}

/// Brings the data files in the project folder to the ones this exe carries (first start and after an update).
/// A clone has its own.
pub fn prepare(root: &Path) -> Result<(), String> {
    let main = dqxi_formats::projects::main_of(root);
    if dqxi_formats::projects::is_linked(root) && main != root {
        prepare(&main)?;
    }
    let (packed, id) = embedded();
    if packed.is_empty() || is_clone(root) || !root.join(MARKER).is_file() {
        return Ok(());
    }
    let have = std::fs::read_to_string(root.join(MARKER)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    if have.is_some_and(|v| v["data"] == id) {
        return Ok(());
    }
    unpack(packed, root)?;
    write_marker(root, id).map_err(|e| e.to_string())
}

#[cfg(feature = "standalone")]
fn embedded() -> (&'static [u8], &'static str) {
    (include_bytes!(concat!(env!("OUT_DIR"), "/data.bin")), env!("DQXI_DATA_ID"))
}
#[cfg(not(feature = "standalone"))]
fn embedded() -> (&'static [u8], &'static str) {
    (&[], "")
}

/// The format build.rs writes: zlib over (name length, name, size, bytes)*.
fn unpack(packed: &[u8], root: &Path) -> Result<(), String> {
    let mut all = Vec::new();
    std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(packed), &mut all).map_err(|e| e.to_string())?;
    let mut rest = &all[..];
    let mut take = |n: usize| -> Result<&[u8], String> {
        let (a, b) = rest.split_at_checked(n).ok_or("the exe is damaged; download it again")?;
        rest = b;
        Ok(a)
    };
    let total = all.len();
    let linked = dqxi_formats::projects::is_linked(root);
    let mut at = 0;
    while at < total {
        let n = u32::from_le_bytes(take(4)?.try_into().unwrap_or_default()) as usize;
        let name = String::from_utf8_lossy(take(n)?).into_owned();
        let size = u32::from_le_bytes(take(4)?.try_into().unwrap_or_default()) as usize;
        let data = take(size)?;
        at += 8 + n + size;
        // the other projects read these in the main one
        if linked && name.starts_with("orchestration/types/") {
            continue;
        }
        let dst = root.join(name);
        if std::fs::read(&dst).is_ok_and(|old| old == data) {
            continue;
        }
        let write = || {
            std::fs::create_dir_all(dst.parent().unwrap_or(root))?;
            std::fs::write(&dst, data)
        };
        write().map_err(|e| format!("{}: {e}", dst.shown()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    #[test]
    fn unpacks_what_build_rs_packs() {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        for (n, d) in [("a/b.txt", &b"hello"[..]), ("c", b"")] {
            z.write_all(&(n.len() as u32).to_le_bytes()).unwrap();
            z.write_all(n.as_bytes()).unwrap();
            z.write_all(&(d.len() as u32).to_le_bytes()).unwrap();
            z.write_all(d).unwrap();
        }
        let z = z.finish().unwrap();
        let dir = std::env::temp_dir().join(format!("dqxi_unpack_{}", std::process::id()));
        super::unpack(&z, &dir).unwrap();
        assert_eq!(std::fs::read(dir.join("a/b.txt")).unwrap(), b"hello");
        assert!(dir.join("c").is_file() && super::unpack(&z[..z.len() - 6], &dir).is_err());
        assert!(super::check(&dir).is_err(), "a folder with other files is refused");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
