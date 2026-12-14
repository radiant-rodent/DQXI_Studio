//! `dqxi setup`: the first-run setup without Python (port of `tools/setup_project.py`, RP2z).
//!
//! Same subcommands and the same `@@` lines the editor's setup wizard reads:
//! `@@step <n> <total> <id> <label>`, `@@done <id> <seconds>`, `@@skip <id> <why>`,
//! `@@fail <id> <why>`, `@@status <json>`, `@@finished`. Every step is this program run again with
//! the step's subcommand, so a step's crash cannot take the runner down and Stop (which ends the
//! process tree) works as before. Finished steps are kept in `build/setup_state.json` (same file
//! and format as the Python runner, so either one can resume the other's build).

use dqxi_formats::paths;
use serde_json::{json, Value};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

const TITLE_PRODUCT: &[u8] = b"CTR-P-BTZJ";
const REFERENCE_HASHES: [(&str, &str); 2] = [
    ("exefs/code.decompressed.bin", "dfcd1b7ad170eab3932abfaa702b694e6673dc0a8744bfc070765cc8c8cc24d8"),
    ("exheader.bin", "2e3524a5f34e1a809cf97576fab9da39ca0111c6d1af2bf45923b907896e5529"),
];
const NEEDED_FREE_GB: f64 = 25.0;
const TRANSLATE_URL: &str = "https://github.com/radiant-rodent/dq-xi-3ds-translation-tool.git";

/// Steps that may fail without stopping the setup (both need the .NET SpicaRef tool).
const OPTIONAL: [&str; 2] = ["spica", "anim_compat"];

/// (id, label, dqxi arguments); "hashes" is done in-process, OPTIONAL steps may fail.
fn steps(root: &Path) -> Vec<(&'static str, &'static str, Vec<String>)> {
    let rom = paths::rom(root).to_string_lossy().into_owned();
    let orig = root.join("original").to_string_lossy().into_owned();
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    vec![
        ("rom", "Unpack the cartridge", vec!["extract-rom".into(), "--rom".into(), rom, "--out".into(), orig]),
        ("hashes", "Check the game revision", vec![]),
        ("romfs", "Extract the game files", v(&["extract-game-data", "--all"])),
        ("arcs", "Open the UI archives", v(&["extract-arcs"])),
        ("spica", "Model material maps", v(&["model-maps"])),
        ("assets", "Convert textures, models, layouts, tables, audio", v(&["convert", "--all"])),
        ("scripts", "Decompile the game scripts", v(&["decompile-scripts", "--all"])),
        ("script_index", "Script function index (Scripts view)", v(&["tool", "tools.script_build", "index"])),
        ("maps", "Decode the level maps", v(&["maps-export", "--all"])),
        ("names", "In-game model and area names", v(&["model-names"])),
        ("faces", "Face expression catalogue", v(&["face-expressions"])),
        ("audio", "Audio catalogue", v(&["audio-catalog"])),
        ("fonts", "Game font sheets", v(&["fonts-export"])),
        ("text", "Text banks for the dialogue editor", v(&["text", "export"])),
        ("talk", "What NPCs say (Level Editor talk list)", v(&["tool", "tools.npc_talk"])),
        ("map_index", "Level names, encounters, free flags", v(&["map-index"])),
        ("map2d", "2D-mode maps (Level Editor 2D view)", v(&["map2d", "export"])),
        ("editor_data", "Level Editor add menu and script links", v(&["editor-data"])),
        ("titles", "Readable table names", v(&["table-titles"])),
        ("layouts", "Layout catalogue", v(&["layout-catalog"])),
        ("anim_compat", "Which animations fit which model", v(&["anim-compat"])),
        ("asm", "Disassemble the game code", v(&["disasm"])),
    ]
}

fn say(line: String) {
    println!("{line}");
}

// --------------------------------------------------------------------------------- checks

/// Cheap header check: a decrypted DQ XI cartridge image, without reading 4 GiB.
pub fn check_rom(path: &Path) -> Value {
    let mut out = json!({"path": path.to_string_lossy(), "ok": false, "problem": ""});
    let s = path.to_string_lossy();
    if s.is_empty() || !path.is_file() {
        out["problem"] = json!(if s.is_empty() || s == "." { "No file chosen yet.".to_string() } else { format!("File not found: {s}") });
        return out;
    }
    out["size"] = json!(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0));
    let read = || -> std::io::Result<Result<(Vec<u8>, [u8; 8]), &'static str>> {
        let mut f = std::fs::File::open(path)?;
        let mut at = |off: u64, n: usize| -> std::io::Result<Vec<u8>> {
            f.seek(SeekFrom::Start(off))?;
            let mut b = vec![0u8; n];
            f.read_exact(&mut b)?;
            Ok(b)
        };
        if at(0x100, 4)? != b"NCSD" {
            return Ok(Err("This is not a 3DS cartridge image (.3ds/.cci). A .cia or a folder is not enough: dump the cartridge itself with GodMode9."));
        }
        let part = at(0x120, 8)?;
        let ncch = u32::from_le_bytes(part[..4].try_into().unwrap()) as u64 * 0x200;
        if at(ncch + 0x100, 4)? != b"NCCH" {
            return Ok(Err("The cartridge image has no readable game partition."));
        }
        let mut product = at(ncch + 0x150, 16)?;
        while product.last() == Some(&0) {
            product.pop();
        }
        let flags: [u8; 8] = at(ncch + 0x188, 8)?.try_into().unwrap();
        Ok(Ok((product, flags)))
    };
    match read() {
        Err(e) => out["problem"] = json!(format!("Cannot read the file: {e}")),
        Ok(Err(problem)) => out["problem"] = json!(problem),
        Ok(Ok((product, flags))) => {
            let name = String::from_utf8_lossy(&product).into_owned();
            out["product"] = json!(name);
            if product != TITLE_PRODUCT {
                out["problem"] = json!(format!("This is {name}, not Dragon Quest XI (CTR-P-BTZJ, the Japanese 3DS release this project was built on)."));
            } else if flags[7] & 0x04 == 0 {
                out["problem"] = json!("The image is still encrypted. In GodMode9, select the file -> NCSD image options -> Decrypt file (SD output), then choose the decrypted copy here.");
            } else {
                out["ok"] = json!(true);
            }
        }
    }
    out
}

#[cfg(windows)]
fn free_bytes(p: &Path) -> u64 {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
    let w: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: a NUL-terminated wide path and three valid out pointers
    let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) };
    if ok != 0 { free } else { 0 }
}

#[cfg(not(windows))]
fn free_bytes(_p: &Path) -> u64 {
    u64::MAX
}

fn on_path(exe: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else { return false };
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT").unwrap_or(".EXE;.BAT;.CMD".into()).split(';').map(|s| s.to_lowercase()).collect()
    } else {
        vec![String::new()]
    };
    std::env::split_paths(&path).any(|d| exts.iter().any(|e| d.join(format!("{exe}{e}")).is_file()) || d.join(exe).is_file())
}

fn state_path(root: &Path) -> PathBuf {
    root.join("build").join("setup_state.json")
}

fn load_state(root: &Path) -> Value {
    std::fs::read_to_string(state_path(root)).ok().and_then(|s| serde_json::from_str(&s).ok()).filter(Value::is_object).unwrap_or(json!({}))
}

fn save_state(root: &Path, state: &Value) {
    let p = state_path(root);
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    let _ = dqxi_formats::extract::write_text(&p, &(serde_json::to_string_pretty(state).unwrap_or_default() + "\n"));
}

pub fn status(root: &Path) -> Value {
    let toolkit = paths::translate(root);
    let rom = paths::rom(root);
    let state = load_state(root);
    let free_gb = free_bytes(root) as f64 / (1u64 << 30) as f64;
    let have_data = root.join("game_data").join("romfs").is_dir() && root.join("game_assets").join("maps").is_dir();
    let emu_ready = dqxi_formats::emu::Paths::new(root).exe.is_file();
    let emu_source = dqxi_formats::emu::find_azahar_source(root, None)
        .map(|c| c.to_string_lossy().into_owned())
        .unwrap_or_default();
    let rom_v = if rom.is_file() {
        check_rom(&rom)
    } else {
        let cfg = std::fs::read_to_string(root.join("local_paths.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v.get("rom").and_then(Value::as_str).map(String::from))
            .unwrap_or_default();
        json!({"path": cfg, "ok": false, "problem": "No game dump chosen yet."})
    };
    let done: Vec<String> = {
        let mut d: Vec<String> = state.get("done").and_then(Value::as_object).map(|m| m.keys().cloned().collect()).unwrap_or_default();
        d.sort();
        d
    };
    let complete = state.get("complete").and_then(Value::as_bool).unwrap_or(have_data);
    json!({
        "native": true,
        "toolkit": {"ok": paths::is_toolkit(&toolkit), "optional": true, "path": toolkit.to_string_lossy(), "git": on_path("git"),
                    "clone_to": root.join("third_party").join("dq-xi-3ds-translation-tool").to_string_lossy(), "url": TRANSLATE_URL},
        "rom": rom_v,
        "disk": {"free_gb": (free_gb * 10.0).round() / 10.0, "ok": free_gb >= NEEDED_FREE_GB || have_data, "needed_gb": NEEDED_FREE_GB},
        "dotnet": on_path("dotnet"),
        "emulator": {"ok": emu_ready, "source": emu_source},
        "data": {"ok": have_data && complete, "steps_done": done, "total_steps": steps(root).len()},
    })
}

/// `local_paths.save(key=value)`: keeps the other keys.
fn save_local(root: &Path, key: &str, value: &str) -> Result<(), String> {
    let p = root.join("local_paths.json");
    let mut data = std::fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .filter(Value::is_object)
        .unwrap_or(json!({}));
    data[key] = json!(value);
    dqxi_formats::extract::write_text(&p, &(serde_json::to_string_pretty(&data).unwrap() + "\n")).map_err(|e| e.to_string())
}

fn absolute(p: &str) -> PathBuf {
    let p = PathBuf::from(p);
    std::path::absolute(&p).unwrap_or(p)
}

fn verify_hashes(root: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    for (rel, want) in REFERENCE_HASHES {
        let p = root.join("original").join(rel);
        let Ok(bytes) = std::fs::read(&p) else { return Some(format!("{rel} was not extracted")) };
        let got: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        if got != want {
            return Some(format!(
                "{rel} differs from the reference dump: this is another revision of the game. Names, offsets and patches in this project were made for the reference revision and may not fit."
            ));
        }
    }
    None
}

fn run_build(root: &Path, workers: Option<usize>, redo: bool, only: &[String]) -> i32 {
    let rom = paths::rom(root);
    let rc = check_rom(&rom);
    if rc["ok"] != json!(true) {
        say(format!("@@fail rom {}", rc["problem"].as_str().unwrap_or("")));
        return 2;
    }
    let mut state = if redo { json!({}) } else { load_state(root) };
    let rom_s = rom.to_string_lossy().into_owned();
    if state.get("rom").and_then(Value::as_str).is_some_and(|r| !r.is_empty() && r != rom_s) {
        state = json!({}); // another dump: start over
    }
    state["rom"] = json!(rom_s);
    if !state.get("done").is_some_and(Value::is_object) {
        state["done"] = json!({});
    }
    // a partial re-run (--only) keeps the project's state: a project set up before this file existed (or by the
    // old Python setup) has no "done" list, and must not turn incomplete because one step was re-run
    let have_data = root.join("game_data").join("romfs").is_dir() && root.join("game_assets").join("maps").is_dir();
    let was_complete = state.get("complete").and_then(Value::as_bool).unwrap_or(have_data);
    if only.is_empty() {
        state["complete"] = json!(false);
    }
    save_state(root, &state);
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("dqxi"));
    let workers = workers.unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).saturating_sub(1).clamp(2, 16));
    let all = steps(root);
    let chosen: Vec<_> = all.iter().filter(|s| only.is_empty() || only.iter().any(|o| o == s.0)).collect();
    for (n, (sid, label, args)) in chosen.iter().enumerate() {
        say(format!("@@step {} {} {sid} {label}", n + 1, chosen.len()));
        if state["done"].get(*sid).is_some() {
            say(format!("@@skip {sid} already done"));
            continue;
        }
        let start = Instant::now();
        let code = if *sid == "hashes" {
            if let Some(problem) = verify_hashes(root) {
                say(format!("warning: {problem}"));
            }
            0
        } else {
            let status = Command::new(&exe)
                .arg("--root")
                .arg(root)
                .arg("--workers")
                .arg(workers.to_string())
                .args(args)
                .current_dir(root)
                .env("DQXI_ROM", &rom)
                .env("DQXI_TRANSLATE_ROOT", paths::translate(root))
                .status();
            match status {
                Ok(s) => s.code().unwrap_or(1),
                Err(e) => {
                    say(format!("could not start {}: {e}", exe.display()));
                    1
                }
            }
        };
        if code != 0 && OPTIONAL.contains(sid) {
            say(format!("@@skip {sid} {label} failed (optional; continuing)"));
            continue;
        }
        if code != 0 {
            say(format!("@@fail {sid} {label} failed (exit {code}); see the log above. Run again to retry from here."));
            save_state(root, &state);
            return code;
        }
        let secs = (start.elapsed().as_secs_f64() * 10.0).round() / 10.0;
        state["done"][*sid] = json!(secs);
        save_state(root, &state);
        say(format!("@@done {sid} {secs}"));
    }
    let complete = all.iter().filter(|s| !OPTIONAL.contains(&s.0)).all(|s| state["done"].get(s.0).is_some());
    state["complete"] = json!(complete || (!only.is_empty() && was_complete));
    save_state(root, &state);
    say("@@finished".into());
    0
}

/// `dqxi setup <check | set-rom PATH | set-toolkit PATH | get-toolkit | emulator [--source DIR] | run [--redo] [--only ID ...]>`;
/// returns the exit code.
pub fn main(root: &Path, workers: Option<usize>, args: &[String]) -> i32 {
    // the steps run with the project as working directory: a relative --root would nest
    let root = &std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    match args.first().map(String::as_str) {
        Some("check") => {
            say(format!("@@status {}", status(root)));
            0
        }
        Some("set-rom") if args.len() == 2 => {
            let p = absolute(&args[1]);
            let res = check_rom(&p);
            if res["ok"] != json!(true) {
                eprintln!("{}", res["problem"].as_str().unwrap_or(""));
                return 1;
            }
            if let Err(e) = save_local(root, "rom", &p.to_string_lossy()) {
                eprintln!("{e}");
                return 1;
            }
            say(format!("Game dump set: {}", p.display()));
            0
        }
        Some("set-toolkit") if args.len() == 2 => {
            let p = absolute(&args[1]);
            if !paths::is_toolkit(&p) {
                eprintln!("{} has no dq11tool/ctr/formats.py; choose the folder of the translation tool checkout (the one that contains dq11tool/).", p.display());
                return 1;
            }
            if let Err(e) = save_local(root, "translate_root", &p.to_string_lossy()) {
                eprintln!("{e}");
                return 1;
            }
            say(format!("Translation toolkit set: {}", p.display()));
            0
        }
        Some("get-toolkit") => {
            let dest = root.join("third_party").join("dq-xi-3ds-translation-tool");
            if paths::is_toolkit(&dest) {
                let _ = save_local(root, "translate_root", &dest.to_string_lossy());
                say(format!("Already there: {}", dest.display()));
                return 0;
            }
            if !on_path("git") {
                eprintln!("git is not installed. Install it from https://git-scm.com/download/win, or download the toolkit as a ZIP from {} and choose its folder.", TRANSLATE_URL.trim_end_matches(".git"));
                return 1;
            }
            let _ = std::fs::create_dir_all(dest.parent().unwrap());
            say(format!("Cloning {TRANSLATE_URL} -> {}", dest.display()));
            let ok = Command::new("git").args(["clone", "--depth", "1", TRANSLATE_URL]).arg(&dest).status().is_ok_and(|s| s.success());
            if !ok || !paths::is_toolkit(&dest) {
                eprintln!("git clone failed; check your internet connection.");
                return 1;
            }
            let _ = save_local(root, "translate_root", &dest.to_string_lossy());
            say(format!("Translation toolkit ready: {}", dest.display()));
            0
        }
        Some("emulator") => {
            let source = args.iter().position(|a| a == "--source").and_then(|i| args.get(i + 1)).map(PathBuf::from);
            match dqxi_formats::emu::setup(root, source.as_deref(), &|l| say(l)) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        Some("run") => {
            let redo = args.iter().any(|a| a == "--redo");
            let only: Vec<String> = match args.iter().position(|a| a == "--only") {
                Some(i) => args[i + 1..].iter().take_while(|a| !a.starts_with("--")).cloned().collect(),
                None => vec![],
            };
            run_build(root, workers, redo, &only)
        }
        _ => {
            eprintln!("usage: dqxi setup check | set-rom PATH | set-toolkit PATH | get-toolkit | emulator [--source DIR] | run [--redo] [--only ID ...]");
            2
        }
    }
}
