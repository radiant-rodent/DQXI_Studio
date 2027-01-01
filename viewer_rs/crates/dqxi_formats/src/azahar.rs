//! Install mods into the user's Azahar / AzaharPlus / Citra (`tools/azahar_install.py`)
//! and launch the project's portable Azahar directly from Rust (RP4b, no Python needed).

use crate::paths::Shown;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;

use crate::export_mod;
use crate::tools::ToolOut;

pub const TITLE: &str = "0004000000199200";
const PROFILES: [&str; 3] = ["AzaharPlus", "Azahar", "Citra"];
const MARKER: &str = ".dqxi_editor";

fn appdata_base() -> PathBuf {
    if let Ok(a) = std::env::var("APPDATA")
        && !a.is_empty() {
            return PathBuf::from(a);
        }
    if let Ok(h) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        return PathBuf::from(h).join("AppData").join("Roaming");
    }
    PathBuf::from(".")
}

fn timestamp_parts() -> (i64, u64, u64, i64, i64, i64) {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let h = rem / 3600;
    let m = (rem % 3600) / 60;
    let s = rem % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    (y, mo, d, h, m, s)
}

fn profiles() -> Vec<PathBuf> {
    let base = appdata_base();
    PROFILES.iter().map(|p| base.join(p)).filter(|p| p.is_dir()).collect()
}

fn pick_profile(name: Option<&str>) -> Result<PathBuf, String> {
    let found = profiles();
    if let Some(n) = name {
        for p in &found {
            if p.file_name().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case(n)) {
                return Ok(p.clone());
            }
        }
        let names: Vec<String> = found.iter().filter_map(|p| p.file_name().map(|s| s.to_string_lossy().into_owned())).collect();
        return Err(format!(
            "no {n} profile in %APPDATA% (found: {})",
            if names.is_empty() { "none".into() } else { names.join(", ") }
        ));
    }
    found
        .into_iter()
        .next()
        .ok_or_else(|| "no Azahar, AzaharPlus or Citra profile in %APPDATA%: start the emulator once".into())
}

fn target_dir(profile: &Path) -> PathBuf {
    profile.join("load").join("mods").join(TITLE)
}

fn backups(profile: &Path) -> Vec<PathBuf> {
    let parent = target_dir(profile).parent().unwrap().to_path_buf();
    let prefix = format!("{TITLE}.bak-");
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(&parent) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(&prefix) {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

fn status_json() -> serde_json::Value {
    let mut out = Vec::new();
    for p in profiles() {
        let t = target_dir(&p);
        let marker = t.join(MARKER);
        let ours = marker.is_file();
        let when = if ours {
            fs::read_to_string(&marker).unwrap_or_default().trim().to_string()
        } else {
            String::new()
        };
        let baks: Vec<String> = backups(&p)
            .into_iter()
            .filter_map(|b| b.file_name().map(|s| s.to_string_lossy().into_owned()))
            .collect();
        out.push(json!({
            "profile": p.file_name().unwrap().to_string_lossy(),
            "path": t.to_string_lossy(),
            "installed": t.is_dir(),
            "ours": ours,
            "when": when,
            "backups": baks,
        }));
    }
    serde_json::Value::Array(out)
}

fn copy_dir_all(src: &Path, dst: &Path) -> Result<(usize, u64), String> {
    fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    let mut files = 0usize;
    let mut bytes = 0u64;
    for e in fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
        let p = e.path();
        let target = dst.join(e.file_name());
        if p.is_dir() {
            let (f, b) = copy_dir_all(&p, &target)?;
            files += f;
            bytes += b;
        } else if p.is_file() {
            bytes += fs::copy(&p, &target).map_err(|e| e.to_string())?;
            files += 1;
        }
    }
    Ok((files, bytes))
}

fn install_to_profile(profile: &Path, src: &Path, log: &mut String) -> Result<PathBuf, String> {
    let title = src.join("luma").join("titles").join(TITLE);
    if !title.join("romfs").is_dir() {
        return Err(format!("no Luma export in {}", title.shown()));
    }
    let t = target_dir(profile);
    let (y, mo, d, h, m, s) = timestamp_parts();
    if t.is_dir() && !t.join(MARKER).is_file() {
        let bak = t.with_file_name(format!("{TITLE}.bak-{y:04}{mo:02}{d:02}-{h:02}{m:02}{s:02}"));
        fs::rename(&t, &bak).map_err(|e| e.to_string())?;
        log.push_str(&format!("backed up the existing mod to {}\n", bak.file_name().unwrap().to_string_lossy()));
    } else if t.is_dir() {
        fs::remove_dir_all(&t).map_err(|e| e.to_string())?;
    }
    fs::create_dir_all(&t).map_err(|e| e.to_string())?;
    copy_dir_all(&title.join("romfs"), &t.join("romfs"))?;
    let code = title.join("code.bin");
    if code.is_file() {
        fs::create_dir_all(t.join("exefs")).map_err(|e| e.to_string())?;
        fs::copy(&code, t.join("exefs").join("code.bin")).map_err(|e| e.to_string())?;
    }
    fs::write(t.join(MARKER), format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02}\n").as_bytes()).map_err(|e| e.to_string())?;
    Ok(t)
}

fn remove_from_profile(profile: &Path) -> Result<String, String> {
    let t = target_dir(profile);
    if t.is_dir() {
        if !t.join(MARKER).is_file() {
            return Err(format!("{} was not installed by the editor; leaving it alone", t.shown()));
        }
        fs::remove_dir_all(&t).map_err(|e| e.to_string())?;
    }
    let baks = backups(profile);
    if let Some(last) = baks.last() {
        fs::rename(last, &t).map_err(|e| e.to_string())?;
        return Ok(format!("removed; restored {}", last.file_name().unwrap().to_string_lossy()));
    }
    Ok("removed".into())
}

pub fn run_install_cli(root: &Path, args: &[String]) -> ToolOut {
    let Some(cmd) = args.first().map(String::as_str) else {
        return ToolOut {
            stdout: String::new(),
            stderr: "usage: azahar_install.py {status,install,remove}\n".into(),
            code: 2,
        };
    };
    let rest = &args[1..];
    let res = (|| -> Result<String, String> {
        if cmd == "status" {
            return Ok(format!("{}\n", serde_json::to_string(&status_json()).unwrap()));
        }
        let mut profile_name: Option<String> = None;
        let mut mod_dir = root.join("mod");
        let mut no_export = false;
        let mut i = 0;
        while i < rest.len() {
            match rest[i].as_str() {
                "--profile" => {
                    i += 1;
                    profile_name = rest.get(i).cloned();
                }
                "--mod" => {
                    i += 1;
                    if let Some(v) = rest.get(i) {
                        let p = PathBuf::from(v);
                        mod_dir = if p.is_absolute() { p } else { root.join(p) };
                    }
                }
                "--no-export" => no_export = true,
                other => return Err(format!("unrecognized argument: {other}")),
            }
            i += 1;
        }
        let profile = pick_profile(profile_name.as_deref())?;
        let pname = profile.file_name().unwrap().to_string_lossy().into_owned();
        let mut out = String::new();
        if cmd == "install" {
            let export_dir = root.join("build").join("azahar_export");
            if !no_export {
                export_mod::export(root, &mod_dir, &export_dir, "luma", "bin", false, true, &|_| {})?;
            }
            let t = install_to_profile(&profile, &export_dir, &mut out)?;
            out.push_str(&format!("installed into {pname}: {}\n", t.shown()));
        } else if cmd == "remove" {
            let msg = remove_from_profile(&profile)?;
            out.push_str(&format!("{pname}: {msg}\n"));
        } else {
            return Err(format!("unknown subcommand: {cmd}"));
        }
        out.push_str(&format!("{}\n", serde_json::to_string(&status_json()).unwrap()));
        Ok(out)
    })();
    match res {
        Ok(stdout) => ToolOut { stdout, stderr: String::new(), code: 0 },
        Err(msg) => ToolOut { stdout: String::new(), stderr: format!("{msg}\n"), code: 1 },
    }
}

// --------------------------------------------------------------------------- Project portable Azahar launch (no Python)

/// Installs a LayeredFS mod (or none) and a save (or none) into the project's portable Azahar profile, sets the
/// GPU backend in `qt-config.ini`, and starts `azahar.exe <rom>` for interactive play.
pub fn launch_project_azahar(
    root: &Path,
    rom: &Path,
    mod_dir: Option<&Path>,
    save_name: Option<&str>,
    gpu: &str,
    old_3ds: bool,
    log: &dyn Fn(String),
) -> Result<u32, String> {
    start_project_azahar(root, rom, mod_dir, save_name, gpu, old_3ds, log).map(|c| c.id())
}

/// What Play changes in the emulator's settings `now`, which the automatic tests may have left.
fn to_play(now: &str, gpu: &str, old_3ds: bool) -> Vec<(String, String)> {
    // the Old 3DS of the tests has no C-stick, ZL and ZR, and mods use them
    let mut set = vec![("enable_rpc_server".to_string(), "true".to_string()), ("is_new_3ds".into(), (!old_3ds).to_string())];
    set.extend(crate::emu::gpu_value(gpu).map(|api| ("graphics_api".to_string(), api.to_string())));
    // the boot check runs the game as fast as it goes; nobody can play that
    if now.lines().any(|l| l.trim() == "frame_limit=0") {
        set.push(("frame_limit".into(), "100".into()));
    }
    set
}

#[cfg(test)]
#[test]
fn play_has_the_buttons_of_a_new_3ds() {
    let has = |old: bool, k: &str, v: &str| to_play("frame_limit=0\nis_new_3ds=false", "opengl", old).contains(&(k.to_string(), v.to_string()));
    assert!(has(false, "is_new_3ds", "true") && has(true, "is_new_3ds", "false"));
    assert!(has(false, "frame_limit", "100") && has(false, "graphics_api", "1"));
}

/// [`launch_project_azahar`] with the process.
pub fn start_project_azahar(
    root: &Path,
    rom: &Path,
    mod_dir: Option<&Path>,
    save_name: Option<&str>,
    gpu: &str,
    old_3ds: bool,
    log: &dyn Fn(String),
) -> Result<std::process::Child, String> {
    let paths = crate::emu::Paths::new(root);
    if !paths.exe.is_file() {
        return Err(format!("Azahar is not installed at {} — run the Emulator setup first.", paths.exe.shown()));
    }
    if !rom.is_file() {
        return Err(format!("ROM not found: {}", rom.shown()));
    }
    let m = crate::emu::install_mod(&paths, mod_dir)?;
    if m.skipped_empty {
        log("Mod is empty (no files to overlay): starting the retail game".into());
    } else if m.files > 0 {
        log(format!("Installed LayeredFS mod ({} file(s), {:.1} MB) -> {}", m.files, m.bytes as f64 / 1e6, paths.mods.shown()));
    }
    // A named save snapshot, or none (the game starts fresh, as the boot harness does).
    let save = save_name.filter(|s| !s.is_empty());
    crate::emu::install_save(&paths, save)?;
    if let Some(save) = save {
        log(format!("Installed save '{save}' -> {}", paths.save_dir.shown()));
    }
    if paths.ini.is_file() {
        let now = std::fs::read_to_string(&paths.ini).map_err(|e| format!("{}: {e}", paths.ini.shown()))?;
        crate::emu::configure(&paths.ini, &to_play(&now, gpu, old_3ds))?;
    }

    log(format!("Launching {} {}", paths.exe.shown(), rom.shown()));
    let mut cmd = Command::new(&paths.exe);
    cmd.arg(rom)
        .current_dir(&paths.azahar)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0000_0008 | 0x0000_0200); // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
    }
    cmd.spawn().map_err(|e| format!("failed to launch {}: {e}", paths.exe.shown()))
}
