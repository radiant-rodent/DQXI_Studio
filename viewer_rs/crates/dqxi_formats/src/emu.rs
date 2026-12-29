//! The project's Azahar test harness: `python -m tools.emu boot` (tools/emu/__main__.py + extras.py) and the
//! parts of the translation toolkit it drives (emutest/az.py: input movies, qt-config, saves, crash log;
//! azahar/scripting/AzaharRPC.py: the RPC client for guest memory and screenshots).
//!
//! `boot` reports exactly one outcome, with the same exit codes as the Python tool:
//! title-screen reached 0, CRASH 1, HANG 2, ERROR 3. A JSON report is written next to the screenshot.

use std::fs;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

pub const TITLE_ID: u64 = 0x0004_0000_0019_9200;
pub const TITLE_HEX: &str = "0004000000199200";

/// Where the portable emulator and its data live (`DQ11_EMUTEST` overrides `<root>/third_party/emutest`).
#[derive(Clone, Debug)]
pub struct Paths {
    pub data_root: PathBuf,
    pub azahar: PathBuf,
    pub exe: PathBuf,
    pub user: PathBuf,
    pub ini: PathBuf,
    pub log: PathBuf,
    pub mods: PathBuf,
    pub saves: PathBuf,
    pub save_dir: PathBuf,
    pub runs: PathBuf,
    pub session: PathBuf,
}

impl Paths {
    pub fn new(root: &Path) -> Paths {
        let data_root = crate::paths::emutest(root);
        let data_root = std::path::absolute(&data_root).unwrap_or(data_root);
        let azahar = data_root.join("azahar");
        let user = azahar.join("user");
        let zeros = "0".repeat(32);
        Paths {
            exe: azahar.join("azahar.exe"),
            ini: user.join("config").join("qt-config.ini"),
            log: user.join("log").join("azahar_log.txt"),
            mods: user.join("load").join("mods").join(TITLE_HEX),
            save_dir: user
                .join("sdmc")
                .join("Nintendo 3DS")
                .join(&zeros)
                .join(&zeros)
                .join("title")
                .join("00040000")
                .join("00199200")
                .join("data"),
            saves: data_root.join("saves"),
            runs: data_root.join("runs"),
            session: data_root.join("runs").join("ctl").join("session.json"),
            user,
            azahar,
            data_root,
        }
    }
}

// ------------------------------------------------------------------------------------------- RPC client

const RPC_PORT: u16 = 45987;
const RPC_VERSION: u32 = 2;
const MAX_DATA: usize = 32 * 1024;
const HEADER: usize = 0x10;
const READ_MEMORY: u32 = 1;
const WRITE_MEMORY: u32 = 2;
const PROCESS_LIST: u32 = 3;
const SET_GET_PROCESS: u32 = 4;
const TAKE_SCREENSHOT: u32 = 5;
const READ_SCREENSHOT: u32 = 6;
const GET_PERF_STATS: u32 = 7;
const SCREENSHOT_RAW_RGB: u32 = 1 << 1;
const SCREENSHOT_RESULTS: [&str; 6] = ["Success", "Unsupported", "Busy", "Timeout", "EncodeFailed", "InvalidArgument"];
const PERF_FIELDS: [&str; 11] = [
    "system_fps", "game_fps", "time_vblank_interval", "time_hle_svc", "time_hle_ipc", "time_gpu", "time_swap",
    "time_remaining", "emulation_speed", "artic_transmitted", "artic_events",
];

/// UDP client for Azahar's RPC server (`AzaharRPC(timeout=2, retries=2)`).
///
/// On Windows a UDP socket that once sent to a closed port (while Azahar is still starting) reports
/// WSAECONNRESET on a later receive; that is treated like a lost reply (tools/emu/extras.py does the same by
/// turning SIO_UDP_CONNRESET off).
pub struct Rpc {
    sock: UdpSocket,
    timeout: Duration,
    retries: u32,
    next_id: u32,
}

impl Rpc {
    pub fn new(timeout: Duration, retries: u32) -> Result<Rpc, String> {
        let sock = UdpSocket::bind("127.0.0.1:0").map_err(|e| format!("RPC socket: {e}"))?;
        sock.connect(("127.0.0.1", RPC_PORT)).map_err(|e| format!("RPC socket: {e}"))?;
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() ^ d.as_secs() as u32)
            .unwrap_or(0x1234_5678);
        Ok(Rpc { sock, timeout, retries, next_id: seed | 1 })
    }

    fn request_id(&mut self) -> u32 {
        // xorshift32: request ids only need to differ between consecutive requests
        let mut x = self.next_id;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.next_id = x;
        x
    }

    fn request(&mut self, kind: u32, data: &[u8], timeout: Duration, resend: bool) -> Result<Vec<u8>, String> {
        let id = self.request_id();
        let mut packet = Vec::with_capacity(HEADER + data.len());
        for v in [RPC_VERSION, id, kind, data.len() as u32] {
            packet.extend_from_slice(&v.to_le_bytes());
        }
        packet.extend_from_slice(data);
        let attempts = if resend { self.retries + 1 } else { 1 };
        let mut buf = vec![0u8; MAX_DATA + HEADER];
        for _ in 0..attempts {
            let _ = self.sock.send(&packet);
            let deadline = Instant::now() + timeout;
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                let _ = self.sock.set_read_timeout(Some(left));
                match self.sock.recv(&mut buf) {
                    Ok(n) if n >= HEADER => {
                        let w = |o: usize| u32::from_le_bytes(buf[o..o + 4].try_into().unwrap());
                        if w(0) == RPC_VERSION && w(4) == id && w(8) == kind && w(12) as usize == n - HEADER {
                            return Ok(buf[HEADER..n].to_vec());
                        }
                    }
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => break, // timed out
                }
            }
        }
        Err(format!("No reply from the server after {attempts} attempts"))
    }

    fn req(&mut self, kind: u32, a: u32, b: u32) -> Result<Vec<u8>, String> {
        let mut d = a.to_le_bytes().to_vec();
        d.extend_from_slice(&b.to_le_bytes());
        self.request(kind, &d, self.timeout, true)
    }

    /// `{process id: (title id, name)}` of the emulated system.
    pub fn process_list(&mut self) -> Result<Vec<(u32, u64, String)>, String> {
        let mut out = vec![];
        let mut read = 0u32;
        loop {
            let reply = self.req(PROCESS_LIST, read, 0x7FFF_FFFF)?;
            if reply.len() < 4 {
                break;
            }
            let count = u32::from_le_bytes(reply[0..4].try_into().unwrap());
            if count == 0 {
                break;
            }
            read += count;
            for i in 0..count as usize {
                let Some(p) = reply.get(4 + i * 0x14..4 + (i + 1) * 0x14) else { break };
                let pid = u32::from_le_bytes(p[0..4].try_into().unwrap());
                let tid = u64::from_le_bytes(p[4..12].try_into().unwrap());
                let name = String::from_utf8_lossy(&p[12..20]).trim_end_matches('\0').to_string();
                out.push((pid, tid, name));
            }
        }
        Ok(out)
    }

    /// Waits until the game runs and selects it for memory access.
    pub fn wait_for_game(&mut self, limit: Duration, mut alive: impl FnMut() -> bool) -> Result<(), String> {
        let end = Instant::now() + limit;
        while Instant::now() < end {
            if !alive() {
                return Err("the emulator closed while starting".into());
            }
            if let Some(&(pid, _, _)) = self.process_list().ok().and_then(|l| l.into_iter().find(|(_, tid, _)| *tid == TITLE_ID)).as_ref() {
                return self.set_process(pid);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Err("the emulator does not answer".into())
    }

    pub fn set_process(&mut self, pid: u32) -> Result<(), String> {
        self.req(SET_GET_PROCESS, 1, pid).map(|_| ())
    }

    /// Guest memory of the selected process; None when the range is unmapped or the emulator does not answer.
    pub fn read_memory(&mut self, mut addr: u32, mut size: usize) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(size);
        while size > 0 {
            let part = size.min(MAX_DATA);
            let reply = self.req(READ_MEMORY, addr, part as u32).ok()?;
            if reply.is_empty() {
                return None;
            }
            size = size.saturating_sub(reply.len());
            addr = addr.wrapping_add(reply.len() as u32);
            out.extend_from_slice(&reply);
        }
        Some(out)
    }

    pub fn write_memory(&mut self, addr: u32, data: &[u8]) -> Result<(), String> {
        let mut d = addr.to_le_bytes().to_vec();
        d.extend_from_slice(&(data.len() as u32).to_le_bytes());
        d.extend_from_slice(data);
        self.request(WRITE_MEMORY, &d, self.timeout, true).map(|_| ())
    }

    /// The next rendered frame: PNG bytes, or raw RGB888 with `raw` (width, height, data).
    pub fn screenshot(&mut self, raw: bool) -> Result<(u32, u32, Vec<u8>), String> {
        // never resent: a missed reply would come back as Busy; wait long enough for the server to time out
        let mut d = 0u32.to_le_bytes().to_vec();
        d.extend_from_slice(&(if raw { SCREENSHOT_RAW_RGB } else { 0 }).to_le_bytes());
        let reply = self.request(TAKE_SCREENSHOT, &d, self.timeout.max(Duration::from_secs(30)), false)?;
        if reply.len() < 16 {
            return Err("Screenshot request failed".into());
        }
        let w = |o: usize| u32::from_le_bytes(reply[o..o + 4].try_into().unwrap());
        let (result, width, height, total) = (w(0), w(4), w(8), w(12) as usize);
        if result != 0 {
            let name = SCREENSHOT_RESULTS.get(result as usize).copied().unwrap_or("Unknown");
            return Err(format!("Screenshot failed: {name}"));
        }
        let mut data = Vec::with_capacity(total);
        while data.len() < total {
            let part = (total - data.len()).min(MAX_DATA);
            let chunk = self.req(READ_SCREENSHOT, data.len() as u32, part as u32)?;
            if chunk.is_empty() {
                return Err("Screenshot request failed".into());
            }
            data.extend_from_slice(&chunk);
        }
        Ok((width, height, data))
    }

    pub fn perf_stats(&mut self) -> Option<Map<String, Value>> {
        let reply = self.req(GET_PERF_STATS, 0, 0).ok()?;
        if reply.len() < 0x54 {
            return None;
        }
        let mut m = Map::new();
        for (i, name) in PERF_FIELDS.iter().enumerate() {
            let v = if i < 10 {
                json!(f64::from_le_bytes(reply[i * 8..i * 8 + 8].try_into().unwrap()))
            } else {
                json!(u32::from_le_bytes(reply[80..84].try_into().unwrap()))
            };
            m.insert(name.to_string(), v);
        }
        Some(m)
    }
}

// --------------------------------------------------------------------------------------- input movies

/// HID pad updates per emulated second; each takes a pad+circle and a touch entry.
const RATE: f64 = 234.0;

fn button_bit(name: &str) -> Option<u16> {
    Some(match name {
        "A" => 1,
        "B" => 2,
        "SELECT" => 4,
        "START" => 8,
        "RIGHT" => 16,
        "LEFT" => 32,
        "UP" => 64,
        "DOWN" => 128,
        "R" => 256,
        "L" => 512,
        "X" => 1024,
        "Y" => 2048,
        _ => return None,
    })
}

fn circle(name: &str) -> Option<(i16, i16)> {
    Some(match name {
        "CU" => (0, 156),
        "CD" => (0, -156),
        "CL" => (-156, 0),
        "CR" => (156, 0),
        "CUR" => (110, 110),
        "CUL" => (-110, 110),
        "CDR" => (110, -110),
        "CDL" => (-110, -110),
        _ => return None,
    })
}

struct Event {
    at: f64,
    dur: f64,
    buttons: u16,
    circle: Option<(i16, i16)>,
    touch: Option<(u16, u16)>,
}

/// Input movie (`az.Movie`): times are emulated seconds from boot.
#[derive(Default)]
pub struct Movie {
    events: Vec<Event>,
    t: f64,
}

impl Movie {
    /// `buttons`: "A", "START+B", circle pad "CU".."CDL", touch "T120/200".
    pub fn hold(&mut self, buttons: &str, at: f64, dur: f64) -> Result<&mut Movie, String> {
        let (mut m, mut c, mut touch) = (0u16, None, None);
        for nm in buttons.to_uppercase().split('+').filter(|s| !s.is_empty()) {
            if let Some(cp) = circle(nm) {
                c = Some(cp);
            } else if let Some(xy) = nm.strip_prefix('T').filter(|s| s.contains('/')) {
                let (x, y) = xy.split_once('/').unwrap();
                touch = Some((x.parse().map_err(|_| format!("bad touch {nm}"))?, y.parse().map_err(|_| format!("bad touch {nm}"))?));
            } else {
                m |= button_bit(nm).ok_or_else(|| format!("unknown button {nm}"))?;
            }
        }
        self.events.push(Event { at, dur, buttons: m, circle: c, touch });
        self.t = self.t.max(at + dur);
        Ok(self)
    }

    pub fn press(&mut self, buttons: &str, at: f64) -> Result<&mut Movie, String> {
        self.hold(buttons, at, 0.12)
    }

    /// The `.ctm` file Azahar plays with `-p` (header + one pad and one touch entry per HID update).
    pub fn bytes(&self, tail: f64) -> Vec<u8> {
        let n = ((self.t + tail) * RATE) as usize;
        let pad_len = ((self.t + 1.0) * RATE) as usize + 1;
        let mut pad = vec![(0u16, 0i16, 0i16); pad_len];
        let mut touches: std::collections::HashMap<usize, (u16, u16)> = Default::default();
        for e in &self.events {
            let start = (e.at * RATE) as usize;
            let end = (((e.at + e.dur) * RATE) as usize + 1).min(pad.len());
            for (i, p) in pad.iter_mut().enumerate().take(end).skip(start) {
                p.0 |= e.buttons;
                if let Some((x, y)) = e.circle {
                    p.1 = x;
                    p.2 = y;
                }
                if let Some(t) = e.touch {
                    touches.insert(i, t);
                }
            }
        }
        let mut out = Vec::with_capacity(256 + n * 14);
        out.extend_from_slice(b"CTM\x1B");
        out.extend_from_slice(&TITLE_ID.to_le_bytes());
        out.extend_from_slice(&[0u8; 20]);
        out.extend_from_slice(&946_681_277u64.to_le_bytes());
        out.extend_from_slice(&0x1234u64.to_le_bytes());
        let mut author = b"emutest".to_vec();
        author.resize(32, 0);
        out.extend_from_slice(&author);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(2 * n as u64).to_le_bytes());
        out.resize(256, 0);
        for i in 0..n {
            let (b, cx, cy) = pad.get(i).copied().unwrap_or((0, 0, 0));
            out.push(0);
            out.extend_from_slice(&b.to_le_bytes());
            out.extend_from_slice(&cx.to_le_bytes());
            out.extend_from_slice(&cy.to_le_bytes());
            out.push(1);
            match touches.get(&i) {
                Some(&(x, y)) => {
                    out.extend_from_slice(&x.to_le_bytes());
                    out.extend_from_slice(&y.to_le_bytes());
                    out.extend_from_slice(&[1, 0]);
                }
                None => out.extend_from_slice(&[0, 0, 0, 0, 0, 0]),
            }
        }
        out
    }
}

// ----------------------------------------------------------------------------------- emulator setup

/// The test profile (az.SETTINGS): native resolution, Old 3DS, unlimited speed, no vsync/audio, RPC on,
/// no dialogs, fixed clock (movies replay deterministically).
const SETTINGS: [(&str, &str); 15] = [
    ("graphics_api", "2"),
    ("resolution_factor", "1"),
    ("frame_limit", "0"),
    ("use_vsync", "false"),
    ("is_new_3ds", "false"),
    ("enable_rpc_server", "true"),
    ("output_type", "1"),
    ("confirmClose", "false"),
    ("firstStart", "false"),
    ("saveStateWarning", "false"),
    ("pauseWhenInBackground", "false"),
    ("async_shader_compilation", "false"),
    ("init_clock", "1"),
    ("region_value", "0"),
    ("check_for_update_on_start", "false"),
];

pub fn gpu_value(gpu: &str) -> Option<&'static str> {
    match gpu.to_ascii_lowercase().as_str() {
        "software" => Some("0"),
        "opengl" => Some("1"),
        "vulkan" => Some("2"),
        _ => None,
    }
}

/// Writes `settings` into qt-config.ini: `key=value`, and `key\default=false` so Azahar keeps the value.
pub fn configure(ini: &Path, settings: &[(String, String)]) -> Result<(), String> {
    let text = fs::read_to_string(ini).map_err(|e| format!("{}: {e}", ini.display()))?;
    let mut lines: Vec<String> = text.replace("\r\n", "\n").split('\n').map(str::to_string).collect();
    for (k, v) in settings {
        let default = format!("{k}\\default=");
        let plain = format!("{k}=");
        for line in lines.iter_mut() {
            if line.starts_with(&default) {
                *line = format!("{k}\\default=false");
            } else if line.starts_with(&plain) {
                *line = format!("{k}={v}");
            }
        }
    }
    fs::write(ini, lines.join("\n")).map_err(|e| format!("{}: {e}", ini.display()))
}

/// The test profile plus overrides (later entries win; new keys are appended, like `dict(SETTINGS, **extra)`).
pub fn profile(extra: &[(String, String)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = SETTINGS.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let env: Vec<(String, String)> = std::env::var("AZ_SETTINGS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|kv| kv.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
        .collect();
    for (k, v) in extra.iter().chain(env.iter()) {
        match out.iter_mut().find(|(ok, _)| ok == k) {
            Some(e) => e.1 = v.clone(),
            None => out.push((k.clone(), v.clone())),
        }
    }
    out
}

pub(crate) fn copy_dir_all(src: &Path, dst: &Path) -> Result<(usize, u64), String> {
    fs::create_dir_all(dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    let (mut files, mut bytes) = (0usize, 0u64);
    for entry in fs::read_dir(src).map_err(|e| format!("{}: {e}", src.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let to = dst.join(entry.file_name());
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            let (f, b) = copy_dir_all(&entry.path(), &to)?;
            files += f;
            bytes += b;
        } else {
            bytes += fs::copy(entry.path(), &to).map_err(|e| format!("{}: {e}", to.display()))?;
            files += 1;
        }
    }
    Ok((files, bytes))
}

/// The folder holding `romfs/` and/or `exefs/` for a mod (`extras.resolve_mod`): `out/luma`,
/// `out/luma/titles/<TitleID>`, any LayeredFS root, or a `romfs` folder itself.
pub fn resolve_mod(mod_dir: &Path) -> Result<PathBuf, String> {
    let p = std::path::absolute(mod_dir).unwrap_or_else(|_| mod_dir.to_path_buf());
    if !p.is_dir() {
        return Err(format!("mod folder not found: {}", p.display()));
    }
    if p.file_name().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("romfs")) {
        return Ok(p.parent().unwrap().to_path_buf());
    }
    if p.join("romfs").is_dir() || p.join("exefs").is_dir() {
        return Ok(p);
    }
    let lower = TITLE_HEX.to_ascii_lowercase();
    for cand in [p.join("titles").join(TITLE_HEX), p.join("titles").join(&lower), p.join(TITLE_HEX), p.join(&lower)] {
        if cand.is_dir() {
            return Ok(cand);
        }
    }
    if p.join("titles").is_dir() {
        return Err(format!("{}/titles does not contain title {TITLE_HEX}", p.display()));
    }
    Err(format!("cannot find romfs/ or titles/{TITLE_HEX}/ in {}", p.display()))
}

/// What `install_mod` did.
#[derive(Debug, Default)]
pub struct ModInstall {
    pub files: usize,
    pub bytes: u64,
    pub skipped_empty: bool,
}

/// Installs a Luma/Azahar mod into `user/load/mods/<TitleID>/` (`extras.install_mod`). `None` removes the
/// previous one, so a retail boot never inherits an old experiment. An empty mod is not installed: Azahar's
/// LayeredFS does not like an empty overlay (unmapped WriteBlock at boot).
pub fn install_mod(paths: &Paths, mod_dir: Option<&Path>) -> Result<ModInstall, String> {
    if paths.mods.is_dir() {
        fs::remove_dir_all(&paths.mods).map_err(|e| format!("{}: {e}", paths.mods.display()))?;
    }
    let Some(mod_dir) = mod_dir else { return Ok(ModInstall::default()) };
    let src = resolve_mod(mod_dir)?;
    for name in ["code.ips", "code.bps"] {
        if src.join(name).is_file() {
            return Err(format!(
                "{} is a patch file; Azahar LayeredFS needs a decompressed exefs/code.bin (Luma applies {name} itself). \
                 Export/replace with a rebuilt code.bin instead.",
                src.join(name).display()
            ));
        }
    }
    let mut done = ModInstall::default();
    for sub in ["romfs", "exefs"] {
        let d = src.join(sub);
        if d.is_dir() {
            let (f, b) = copy_dir_all(&d, &paths.mods.join(sub))?;
            done.files += f;
            done.bytes += b;
        }
    }
    // Luma keeps the executable next to romfs/ as code.bin; Azahar wants exefs/code.bin.
    let code = src.join("code.bin");
    if code.is_file() {
        let exefs = paths.mods.join("exefs");
        fs::create_dir_all(&exefs).map_err(|e| e.to_string())?;
        done.bytes += fs::copy(&code, exefs.join("code.bin")).map_err(|e| e.to_string())?;
        done.files += 1;
    }
    if done.files == 0 {
        let _ = fs::remove_dir_all(&paths.mods);
        done.skipped_empty = true;
    }
    Ok(done)
}

/// What was saved in the emulator since the last start, so the next start does not throw it away.
pub const LAST_SESSION: &str = "last_session";

/// Copies the emulated card's save to `saves/last_session`, unless it is one of the snapshots already.
pub(crate) fn keep_session(paths: &Paths) -> Result<(), String> {
    let slots = |dir: &Path| (0..3).map(|i| fs::read(dir.join("00000001").join(format!("Data{i}"))).ok()).collect::<Vec<_>>();
    let now = slots(&paths.save_dir);
    if now.iter().all(Option::is_none) {
        return Ok(());
    }
    let known = fs::read_dir(&paths.saves).into_iter().flatten().flatten().any(|e| slots(&e.path()) == now);
    if known {
        return Ok(());
    }
    let to = paths.saves.join(LAST_SESSION);
    if to.is_dir() {
        fs::remove_dir_all(&to).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    copy_dir_all(&paths.save_dir, &to).map(|_| ())
}

/// Copies `saves/<name>` (`00000001/` + `00000001.metadata`) into the emulated SD card (`az.install_save`);
/// `None` leaves no save, so the game starts fresh.
pub fn install_save(paths: &Paths, name: Option<&str>) -> Result<(), String> {
    // `start_here` has looked already, before it replaced its own test save
    if name != Some(crate::start_here::NAME) {
        keep_session(paths)?;
    }
    if paths.save_dir.is_dir() {
        fs::remove_dir_all(&paths.save_dir).map_err(|e| format!("{}: {e}", paths.save_dir.display()))?;
    }
    if let Some(name) = name.filter(|n| !n.is_empty()) {
        let src = paths.saves.join(name);
        if !src.is_dir() {
            return Err(format!("no game save named '{name}' in {}", paths.saves.display()));
        }
        copy_dir_all(&src, &paths.save_dir)?;
    }
    Ok(())
}

/// Stops running instances of the project's test emulator (matched by executable path; any other Azahar,
/// such as the user's own, is never touched).
pub fn kill_test_emulators(paths: &Paths) {
    crate::procs::kill_by_path(&paths.exe);
}

/// `python -m tools.emu ctl stop`: ends a step-by-step session the developer harness started.
pub fn stop_ctl_session(paths: &Paths) -> Option<String> {
    let text = fs::read_to_string(&paths.session).ok()?;
    let pid = serde_json::from_str::<Value>(&text).ok()?.get("pid")?.as_u64()?;
    crate::procs::kill(pid as u32);
    let _ = fs::remove_file(&paths.session);
    Some(format!("stopped session pid {pid}"))
}

// ------------------------------------------------------------------------------- emulator process

/// The emulator process, started without taking focus (minimizing it stops rendering, so it stays visible).
pub struct Process {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(not(windows))]
    child: std::process::Child,
    pub pid: u32,
}

/// An invisible Windows desktop for the test emulator (`winsta0\DQXI_Emu_<pid>_rust`).
///
/// Azahar is a desktop app: even started with `SW_SHOWNOACTIVATE` its window pops up on every
/// boot. Windows still renders a visible window that lives on a non-active desktop (same GPU,
/// same RPC, screenshots unchanged), and the user never sees it. Created once per process and
/// kept alive for its lifetime (the handle is intentionally not closed). `DQXI_EMU_VISIBLE=1`
/// (or `DQXI_EMU_HEADLESS=0`) restores the old visible window for debugging.
#[cfg(windows)]
fn hidden_desktop() -> Option<Vec<u16>> {
    let off = |v: &str| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no" | "off");
    if std::env::var("DQXI_EMU_VISIBLE").map(|v| !v.trim().is_empty() && !off(&v)).unwrap_or(false) {
        return None;
    }
    if std::env::var("DQXI_EMU_HEADLESS").map(|v| off(&v)).unwrap_or(false) {
        return None;
    }
    use std::sync::OnceLock;
    use windows_sys::Win32::System::StationsAndDesktops::CreateDesktopW;
    static DESK: OnceLock<Option<Vec<u16>>> = OnceLock::new();
    DESK.get_or_init(|| {
        let name = format!("DQXI_Emu_{}_rust", std::process::id());
        let wname: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: plain Win32 call with NUL-terminated strings; GENERIC_ALL | DESKTOP_ALL_ACCESS
        // (0x000F01FF) is what CreateDesktopW needs to create and use the desktop.
        let h = unsafe {
            CreateDesktopW(
                wname.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                0x000F_01FF,
                std::ptr::null(),
            )
        };
        if h.is_null() {
            return None;
        }
        // Not closed on purpose: the desktop lives until this process exits.
        Some(format!("winsta0\\{name}").encode_utf16().chain(std::iter::once(0)).collect())
    })
    .clone()
}

impl Process {
    #[cfg(windows)]
    pub fn spawn(exe: &Path, args: &[String], cwd: &Path) -> Result<Process, String> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::System::Threading::{
            CreateProcessW, PROCESS_INFORMATION, STARTF_USESHOWWINDOW, STARTUPINFOW,
        };
        let quote = |s: &str| {
            if s.is_empty() || s.contains([' ', '\t', '"']) {
                format!("\"{}\"", s.replace('"', "\\\""))
            } else {
                s.to_string()
            }
        };
        let mut line = quote(&exe.display().to_string());
        for a in args {
            line.push(' ');
            line.push_str(&quote(a));
        }
        let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let mut cmdline = wide(std::ffi::OsStr::new(&line));
        let app = wide(exe.as_os_str());
        let dir = wide(cwd.as_os_str());
        // SAFETY: plain Win32 call with zero-initialised structs and NUL-terminated buffers that outlive it.
        unsafe {
            let mut si: STARTUPINFOW = std::mem::zeroed();
            si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
            si.dwFlags = STARTF_USESHOWWINDOW;
            si.wShowWindow = 4; // SW_SHOWNOACTIVATE
            let desk = hidden_desktop(); // invisible desktop (unless DQXI_EMU_VISIBLE=1)
            if let Some(d) = desk.as_ref() {
                si.lpDesktop = d.as_ptr() as *mut u16;
            }
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            let ok = CreateProcessW(
                app.as_ptr(),
                cmdline.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                0,
                std::ptr::null(),
                dir.as_ptr(),
                &si,
                &mut pi,
            );
            if ok == 0 {
                return Err(format!("failed to start {}: {}", exe.display(), std::io::Error::last_os_error()));
            }
            windows_sys::Win32::Foundation::CloseHandle(pi.hThread);
            Ok(Process { handle: pi.hProcess, pid: pi.dwProcessId })
        }
    }

    #[cfg(not(windows))]
    pub fn spawn(exe: &Path, args: &[String], cwd: &Path) -> Result<Process, String> {
        let child = std::process::Command::new(exe)
            .args(args)
            .current_dir(cwd)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to start {}: {e}", exe.display()))?;
        let pid = child.id();
        Ok(Process { child, pid })
    }

    /// The exit code once the process has ended.
    #[cfg(windows)]
    pub fn exit_code(&mut self) -> Option<i64> {
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
        // SAFETY: the handle is owned by this struct and open until drop.
        unsafe {
            if WaitForSingleObject(self.handle, 0) != 0 {
                return None;
            }
            let mut code = 0u32;
            GetExitCodeProcess(self.handle, &mut code);
            Some(code as i32 as i64)
        }
    }

    #[cfg(not(windows))]
    pub fn exit_code(&mut self) -> Option<i64> {
        self.child.try_wait().ok().flatten().map(|s| s.code().unwrap_or(-1) as i64)
    }

    #[cfg(windows)]
    pub fn kill(&mut self) {
        use windows_sys::Win32::System::Threading::{TerminateProcess, WaitForSingleObject};
        if self.exit_code().is_none() {
            // SAFETY: as above.
            unsafe {
                TerminateProcess(self.handle, 1);
                WaitForSingleObject(self.handle, 10_000);
            }
        }
    }

    #[cfg(not(windows))]
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(windows)]
impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: closes the handle this struct owns; the process itself keeps running.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.handle);
        }
    }
}

/// Guest crash signatures in the Azahar log (az.CRASH_RE, case-insensitive; `ReadBlock` lines are the
/// harness's own probing of unmapped memory and never count).
const CRASH_SIGNS: [&str; 11] = [
    "data abort",
    "prefetch abort",
    "unmapped read",
    "unmapped write",
    "undefined instruction",
    "svcbreak",
    "arm11 caught",
    "fatal",
    "unhandled",
    "invalid memory",
    "unknown instruction",
];

fn crash_line(text: &str) -> Option<String> {
    text.lines()
        .find(|line| {
            let low = line.to_lowercase();
            !line.contains("ReadBlock") && CRASH_SIGNS.iter().any(|s| low.contains(s))
        })
        .map(|l| l.trim().to_string())
}

/// The running test emulator (`az.Azahar` + `extras._Evidence`).
pub struct Emu {
    pub paths: Paths,
    pub proc: Process,
    pub rpc: Rpc,
    gt: f64,
}

/// The retail title menu strings (ui/title.pack): their UTF-16 copies in the live UI heap prove the title
/// screen is up. Japanese on purpose: a modded Japanese ROM keeps them unless a translation replaces them.
pub const TITLE_TEXTS: [&str; 5] = ["冒険の書をつくる", "ふっかつのじゅもん", "プレゼントコード入力", "冒険をする", "中断した冒険をする"];
const TITLE_SCAN: (u32, u32) = (0x3000_0000, 0x3400_0000);

impl Emu {
    /// Configures the profile, installs mod and save, writes the movie and starts Azahar, then selects the
    /// game process for RPC memory access.
    pub fn start(
        paths: Paths,
        rom: &Path,
        mod_dir: Option<&Path>,
        save: Option<&str>,
        settings: &[(String, String)],
        movie: Option<&Movie>,
        workdir: &Path,
        log: &dyn Fn(String),
    ) -> Result<Emu, String> {
        if !paths.exe.is_file() {
            return Err(format!("portable Azahar is missing at {}; run the emulator setup first", paths.exe.display()));
        }
        if !rom.is_file() {
            return Err(format!("ROM not found: {}", rom.display()));
        }
        if let Some(s) = save.filter(|s| !s.is_empty())
            && !paths.saves.join(s).is_dir()
        {
            return Err(format!("no game save named '{s}' in {}", paths.saves.display()));
        }
        // Azahar reads user/load/mods at process start, so install before launching.
        let m = install_mod(&paths, mod_dir)?;
        if m.skipped_empty {
            log("mod: empty (no files to overlay), booting retail".into());
        } else if m.files > 0 {
            log(format!("mod: {} file(s), {:.1} MB -> {}", m.files, m.bytes as f64 / 1e6, paths.mods.display()));
        }
        fs::create_dir_all(workdir).map_err(|e| format!("{}: {e}", workdir.display()))?;
        kill_test_emulators(&paths); // one instance only: the RPC port is fixed
        configure(&paths.ini, settings)?;
        install_save(&paths, save)?;
        let mut args = vec![];
        if let Some(movie) = movie {
            let mp = workdir.join("input.ctm");
            fs::write(&mp, movie.bytes(3600.0)).map_err(|e| format!("{}: {e}", mp.display()))?;
            args.push("-p".to_string());
            args.push(mp.display().to_string());
        }
        args.push(rom.display().to_string());
        let _ = fs::remove_file(&paths.log);
        let proc = Process::spawn(&paths.exe, &args, &paths.azahar)?;
        let rpc = Rpc::new(Duration::from_secs(2), 2)?;
        let mut emu = Emu { paths, proc, rpc, gt: 0.0 };
        if let Err(e) = emu.attach(Duration::from_secs(60)) {
            emu.stop();
            return Err(e);
        }
        Ok(emu)
    }

    fn attach(&mut self, timeout: Duration) -> Result<u32, String> {
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            if self.proc.exit_code().is_some() {
                return Err("emulator exited during boot".into());
            }
            if let Ok(list) = self.rpc.process_list()
                && let Some(&(pid, _, _)) = list.iter().find(|(_, tid, _)| *tid == TITLE_ID)
            {
                self.rpc.set_process(pid)?;
                return Ok(pid);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Err("game process not found".into())
    }

    pub fn stop(&mut self) {
        self.proc.kill();
    }

    /// The emulator log (only its last `tail` bytes when given: a crash loop grows it by megabytes a second).
    pub fn log_tail(&self, tail: u64) -> String {
        use std::io::{Read, Seek, SeekFrom};
        let Ok(mut f) = fs::File::open(&self.paths.log) else { return String::new() };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        let _ = f.seek(SeekFrom::Start(len.saturating_sub(tail)));
        let mut buf = vec![];
        let _ = f.read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    }

    /// A crash description: the emulator exited, or the log shows a guest abort / unmapped access.
    pub fn crashed(&mut self) -> Option<String> {
        if let Some(code) = self.proc.exit_code() {
            return Some(format!("emulator exited ({code})"));
        }
        crash_line(&self.log_tail(200_000))
    }

    /// Emulated seconds since boot: the tick of the latest HID pad update (HID shared memory at 0x10002000;
    /// the ARM11 ticks at 268,111,856 Hz). Movie inputs are consumed one per update, so this is the movie clock.
    pub fn game_time(&mut self) -> f64 {
        if let Some(d) = self.rpc.read_memory(0x1000_2000, 8).filter(|d| d.len() == 8) {
            self.gt = u64::from_le_bytes(d.try_into().unwrap()) as f64 / 268_111_856.0;
        }
        self.gt
    }

    pub fn perf(&mut self) -> Option<Map<String, Value>> {
        self.rpc.perf_stats()
    }

    /// Cheap liveness/visual statistics of the current framebuffer.
    pub fn screen_stats(&mut self) -> Option<Map<String, Value>> {
        let (w, h, data) = self.rpc.screenshot(true).ok()?;
        let n = data.len() / 3;
        if n == 0 {
            return None;
        }
        let step = (n / 20000).max(1);
        let (mut rs, mut gs, mut bs, mut nonblack, mut samples) = (0u64, 0u64, 0u64, 0u64, 0u64);
        for i in (0..n).step_by(step) {
            let (r, g, b) = (data[i * 3], data[i * 3 + 1], data[i * 3 + 2]);
            rs += r as u64;
            gs += g as u64;
            bs += b as u64;
            if r.max(g).max(b) > 8 {
                nonblack += 1;
            }
            samples += 1;
        }
        let s = samples as f64;
        let mut m = Map::new();
        m.insert("width".into(), json!(w));
        m.insert("height".into(), json!(h));
        m.insert("mean".into(), json!((rs + gs + bs) as f64 / (3.0 * s)));
        m.insert("r".into(), json!(rs as f64 / s));
        m.insert("g".into(), json!(gs as f64 / s));
        m.insert("b".into(), json!(bs as f64 / s));
        m.insert("nonblack".into(), json!(nonblack as f64 / s));
        m.insert("pixels_sampled".into(), json!(samples));
        Some(m)
    }

    /// Every UTF-16LE occurrence of each text in guest RAM `start..end` (32 KiB reads with an overlap, so a
    /// string straddling two reads is still found; unmapped reads are skipped).
    pub fn find_utf16_all(&mut self, texts: &[&str], start: u32, end: u32) -> Vec<(String, Vec<u32>)> {
        let needles: Vec<(String, Vec<u8>)> =
            texts.iter().map(|t| (t.to_string(), t.encode_utf16().flat_map(u16::to_le_bytes).collect())).collect();
        let maxlen = needles.iter().map(|(_, n)| n.len()).max().unwrap_or(2);
        let mut found: Vec<(String, Vec<u32>)> = needles.iter().map(|(t, _)| (t.clone(), vec![])).collect();
        let mut prev: Vec<u8> = vec![];
        let mut a = start;
        while a < end {
            let size = (MAX_DATA as u32).min(end - a);
            match self.rpc.read_memory(a, size as usize) {
                Some(data) if !data.is_empty() => {
                    let mut buf = std::mem::take(&mut prev);
                    let before = buf.len() as u32;
                    buf.extend_from_slice(&data);
                    for ((_, needle), (_, addrs)) in needles.iter().zip(found.iter_mut()) {
                        let mut pos = 0;
                        while let Some(i) = find(&buf[pos..], needle) {
                            let addr = a - before + (pos + i) as u32;
                            if addrs.last() != Some(&addr) {
                                addrs.push(addr);
                            }
                            pos += i + 1;
                        }
                    }
                    prev = buf[buf.len().saturating_sub(maxlen - 1)..].to_vec();
                }
                _ => prev.clear(),
            }
            a += size;
        }
        found
    }

    /// Title-menu proof: at least `need` menu strings copied into the dynamic UI heap (from 0x33000000).
    /// The title.pack text table sits in RAM from boot, so only the extra copies the live menu panes get count.
    pub fn title_evidence(&mut self) -> Option<Vec<(String, Vec<u32>)>> {
        let live: Vec<(String, Vec<u32>)> = self
            .find_utf16_all(&TITLE_TEXTS, TITLE_SCAN.0, TITLE_SCAN.1)
            .into_iter()
            .map(|(t, a)| (t, a.into_iter().filter(|&x| x >= 0x3300_0000).collect::<Vec<_>>()))
            .filter(|(_, a)| !a.is_empty())
            .collect();
        (live.len() >= 2).then_some(live)
    }

    /// Fallback for translations that replace the menu strings: the title menu is the only full-screen warm
    /// parchment in the boot sequence.
    pub fn title_screen_visual(&mut self) -> bool {
        self.screen_stats().is_some_and(|s| {
            let g = |k: &str| s.get(k).and_then(Value::as_f64).unwrap_or(0.0);
            g("nonblack") > 0.80 && g("r") > 150.0 && g("r") - g("b") > 70.0
        })
    }

    /// Both screens as the window lays them out, as PNG.
    pub fn shot(&mut self, path: &Path) -> Result<(), String> {
        for _ in 0..20 {
            match self.rpc.screenshot(false) {
                Ok((_, _, png)) => return fs::write(path, png).map_err(|e| format!("{}: {e}", path.display())),
                Err(e) if e.contains("Busy") => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return Err(e),
            }
        }
        Err("busy".into())
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

// --------------------------------------------------------------------------------------------- boot

/// `tools.emu boot` options.
pub struct BootOptions {
    pub rom: PathBuf,
    pub mod_dir: Option<PathBuf>,
    pub seconds: f64,
    pub hang_seconds: f64,
    pub shot: Option<PathBuf>,
    pub save: Option<String>,
    pub gpu: String,
    pub extra: Vec<(String, String)>,
    pub no_start: bool,
    pub keep_open: bool,
}

impl BootOptions {
    pub fn new(rom: PathBuf) -> BootOptions {
        BootOptions {
            rom,
            mod_dir: None,
            seconds: 90.0,
            hang_seconds: 30.0,
            shot: None,
            save: None,
            gpu: "opengl".into(),
            extra: vec![],
            no_start: false,
            keep_open: false,
        }
    }
}

/// The boot verdict: exit code (0 title, 1 crash, 2 hang, 3 error) and the report written beside the shot.
pub struct BootResult {
    pub code: i32,
    pub shot: PathBuf,
    pub report: Option<Value>,
}

fn printable(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// The boot input: (button, emulated second).
const BOOT_PRESSES: [(&str, f64); 4] = [("A", 30.0), ("START", 45.0), ("START", 180.0), ("START", 430.0)];

/// Boots the ROM with the project's portable Azahar and reports whether it reaches the title screen.
/// Retail timeline without input: the opening movie runs from ~20 s, the title card shows at ~170-260 s, then the
/// movie loops and the card returns at ~420 s. A skips the movie, so the input is A at 30 s and START at 45 s
/// (title menu); START at 180 s and 430 s are fallbacks for a mod that changes the timing. The run stops as soon
/// as the menu is detected, so a later press never acts on an open menu. The emulator is closed unless `keep_open`.
pub fn boot(root: &Path, o: &BootOptions, log: &dyn Fn(String)) -> BootResult {
    let paths = Paths::new(root);
    let rom = std::path::absolute(&o.rom).unwrap_or_else(|_| o.rom.clone());
    let shot = o.shot.clone().unwrap_or_else(|| {
        let stem = rom.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        paths.runs.join("boot").join(format!("{stem}-{secs}.png"))
    });
    let shot = std::path::absolute(&shot).unwrap_or(shot);
    let workdir = shot.parent().map(Path::to_path_buf).unwrap_or_else(|| paths.runs.join("boot"));
    log(format!("ROM:    {}", rom.display()));
    log(format!("mod:    {}", o.mod_dir.as_ref().map(|p| p.display().to_string()).unwrap_or("(none - retail boot)".into())));
    log(format!("output: {}", shot.display()));
    let error = |msg: String| {
        log(format!("ERROR: {msg}"));
        BootResult { code: 3, shot: shot.clone(), report: None }
    };
    if !rom.is_file() {
        return error(format!("ROM not found: {}", rom.display()));
    }
    let Some(api) = gpu_value(&o.gpu) else { return error(format!("unknown GPU backend {}", o.gpu)) };
    let mut extra = vec![("use_gdbstub".to_string(), "false".to_string()), ("graphics_api".to_string(), api.to_string())];
    extra.extend(o.extra.iter().cloned());
    let settings = profile(&extra);

    let mut movie = Movie::default();
    if !o.no_start {
        for (button, t) in BOOT_PRESSES {
            let _ = movie.press(button, t);
        }
    }
    let t_start = Instant::now();
    let elapsed = || t_start.elapsed().as_secs_f64();
    let mut emu = match Emu::start(paths, &rom, o.mod_dir.as_deref(), o.save.as_deref(), &settings, (!o.no_start).then_some(&movie), &workdir, log) {
        Ok(e) => e,
        Err(e) => return error(e),
    };
    log(format!("emulator started (pid {}); waiting up to {}s real (game runs ~10-20x)", emu.proc.pid, o.seconds));

    let (mut outcome, mut detail, mut basis, mut evidence): (Option<&str>, String, Option<String>, Option<Vec<(String, Vec<u32>)>>) =
        (None, String::new(), None, None);
    let mut visual_hits = 0;
    let mut last_gt = emu.game_time();
    let mut last_progress = Instant::now();
    let mut next_scan = elapsed() + 5.0;
    let mut next_visual = elapsed() + 7.0;
    let mut next_report = elapsed() + 10.0;
    while elapsed() < o.seconds {
        if let Some(c) = emu.crashed() {
            outcome = Some("crash");
            detail = c;
            break;
        }
        let gt = emu.game_time();
        if gt > last_gt + 0.05 {
            last_gt = gt;
            last_progress = Instant::now();
        }
        if elapsed() >= next_report {
            let frame = emu
                .screen_stats()
                .map(|s| {
                    let g = |k: &str| s.get(k).and_then(Value::as_f64).unwrap_or(0.0);
                    format!(" screen {}x{} mean={:.1} nonblack={:.0}%", g("width"), g("height"), g("mean"), g("nonblack") * 100.0)
                })
                .unwrap_or_default();
            log(format!("  t={gt:.1}s real={:.1}s{frame}", elapsed()));
            next_report = elapsed() + 10.0;
        }
        if elapsed() >= next_scan {
            evidence = emu.title_evidence();
            if evidence.is_some() {
                outcome = Some("title");
                basis = Some("menu strings in the UI heap".into());
                break;
            }
            next_scan = elapsed() + 3.0;
        }
        // Visual fallback for translated builds: only after the START press could have opened the menu, and only
        // when two samples ~1 s apart both show the parchment title background.
        if !o.no_start && gt > BOOT_PRESSES[1].1 && elapsed() >= next_visual {
            if emu.title_screen_visual() {
                visual_hits += 1;
                if visual_hits >= 2 {
                    // the parchment shows a little before the panes hold the text: say which proof was used
                    evidence = emu.title_evidence();
                    outcome = Some("title");
                    basis = Some(if evidence.is_some() {
                        "menu strings in the UI heap".into()
                    } else {
                        "title background (visual fallback; no live menu strings found)".into()
                    });
                    break;
                }
            } else {
                visual_hits = 0;
            }
            next_visual = elapsed() + 1.0;
        }
        if last_progress.elapsed().as_secs_f64() > o.hang_seconds {
            outcome = Some("hang");
            detail = format!("game clock stopped at {gt:.1}s for {:.0}s real", last_progress.elapsed().as_secs_f64());
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let outcome = match outcome {
        Some(o) => o,
        None => {
            detail = format!("no title screen within {}s real (game clock {:.1}s)", o.seconds, emu.game_time());
            "hang"
        }
    };
    let shot_ok = match emu.shot(&shot) {
        Ok(()) => true,
        Err(e) => {
            log(format!("screenshot failed: {e}"));
            false
        }
    };
    let stats = emu.screen_stats();
    let game_time = emu.game_time();
    let perf = emu.perf();
    if o.keep_open {
        log(format!("emulator left running (pid {}); close it with Stop emulator or Task Manager", emu.proc.pid));
    } else {
        emu.stop();
    }

    let title_strings = evidence.as_ref().map(|ev| {
        let mut m = Map::new();
        for (t, a) in ev {
            m.insert(t.clone(), json!(a));
        }
        Value::Object(m)
    });
    let report = json!({
        "rom": rom.display().to_string(),
        "mod": o.mod_dir.as_ref().map(|p| p.display().to_string()),
        "outcome": outcome,
        "detail": detail,
        "basis": basis,
        "game_seconds": (game_time * 100.0).round() / 100.0,
        "real_seconds": (elapsed() * 10.0).round() / 10.0,
        "screenshot": shot_ok.then(|| shot.display().to_string()),
        "title_strings": title_strings,
        "screen": stats,
        "emulation_speed": perf.as_ref().and_then(|p| p.get("emulation_speed")).cloned(),
    });
    if let Ok(text) = serde_json::to_string_pretty(&report) {
        let _ = fs::write(shot.with_extension("json"), text);
    }
    let code = match outcome {
        "title" => {
            log(format!("title-screen reached at game t={game_time:.1}s ({:.1}s real; {})", elapsed(), basis.as_deref().unwrap_or("")));
            for (t, a) in evidence.iter().flatten() {
                log(format!("  title text '{}' in UI heap at 0x{:08X}", printable(t), a[0]));
            }
            0
        }
        "crash" => {
            log(format!("CRASH: {detail}"));
            1
        }
        _ => {
            log(format!("HANG: {detail}"));
            2
        }
    };
    log(format!("screenshot: {}", shot.display()));
    BootResult { code, shot, report: Some(report) }
}

// -------------------------------------------------------------------------------------------- setup

/// Moves the pre-dedupe layout (`third_party/azahar` with `saves/` and `runs/` inside) into the data root.
fn adopt_legacy_layout(root: &Path, paths: &Paths, log: &dyn Fn(String)) -> Result<(), String> {
    let legacy = root.join("third_party").join("azahar");
    if legacy.is_dir() && !paths.azahar.is_dir() {
        fs::create_dir_all(&paths.data_root).map_err(|e| e.to_string())?;
        fs::rename(&legacy, &paths.azahar).map_err(|e| format!("{}: {e}", legacy.display()))?;
        log(format!("moved {} -> {}", legacy.display(), paths.azahar.display()));
    }
    for (src, dst) in [(paths.azahar.join("saves"), &paths.saves), (paths.azahar.join("runs"), &paths.runs)] {
        if src.is_dir() && !dst.is_dir() {
            fs::rename(&src, dst).map_err(|e| format!("{}: {e}", src.display()))?;
            log(format!("moved {} -> {}", src.display(), dst.display()));
        }
    }
    Ok(())
}

/// Where an Azahar install can be copied from: `--source`, `DQXI_AZAHAR_SRC`, the translation toolkit's test
/// emulator, the default install folders.
pub fn find_azahar_source(root: &Path, explicit: Option<&Path>) -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let mut cands: Vec<PathBuf> = explicit.map(Path::to_path_buf).into_iter().collect();
    cands.extend(env("DQXI_AZAHAR_SRC"));
    cands.push(root.join("third_party").join("azahar"));
    cands.push(crate::paths::translate(root).join("_emutest").join("azahar"));
    cands.push(PathBuf::from(r"C:\azahar"));
    cands.extend(env("LOCALAPPDATA").map(|p| p.join("Programs").join("Azahar")));
    cands.push(env("ProgramFiles").unwrap_or_else(|| PathBuf::from(r"C:\Program Files")).join("Azahar"));
    cands.into_iter().find(|c| c.join("azahar.exe").is_file())
}

fn copy_tree_skipping(src: &Path, dst: &Path, skip: &[&str]) -> Result<u64, String> {
    fs::create_dir_all(dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    let mut bytes = 0;
    for entry in fs::read_dir(src).map_err(|e| format!("{}: {e}", src.display()))?.flatten() {
        let name = entry.file_name();
        if skip.iter().any(|s| name.to_string_lossy().eq_ignore_ascii_case(s)) {
            continue;
        }
        let to = dst.join(&name);
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            bytes += copy_tree_skipping(&entry.path(), &to, skip)?;
        } else {
            bytes += fs::copy(entry.path(), &to).map_err(|e| format!("{}: {e}", to.display()))?;
        }
    }
    Ok(bytes)
}

/// One-time emulator setup (`python -m tools.emu setup` + the toolkit's `setup_azahar.py`): places one copy of
/// Azahar in the data root (never its `user/` folder: another profile must not leak into our runs), lets it
/// write its default config once, applies the test profile and extracts the Japanese `.code` to
/// `code_jp.bin` for the developer ARM tools.
pub fn setup(root: &Path, source: Option<&Path>, log: &dyn Fn(String)) -> Result<(), String> {
    let paths = Paths::new(root);
    adopt_legacy_layout(root, &paths, log)?;
    for d in [&paths.data_root, &paths.saves, &paths.runs, &paths.user.join("load").join("mods")] {
        fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    if !paths.exe.is_file() {
        let src = find_azahar_source(root, source)
            .ok_or("no Azahar install found; choose the folder that contains azahar.exe")?;
        log(format!("installing Azahar from {} -> {} (once, ~320 MB)", src.display(), paths.azahar.display()));
        copy_tree_skipping(&src, &paths.azahar, &["user", "saves", "runs", "__pycache__"])?;
    }
    if !paths.ini.is_file() {
        log("writing the default config (Azahar opens without focus for a few seconds)".into());
        let mut p = Process::spawn(&paths.exe, &[], &paths.azahar)?;
        for _ in 0..40 {
            if paths.ini.is_file() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        std::thread::sleep(Duration::from_secs(2));
        p.kill();
        if !paths.ini.is_file() {
            return Err(format!("Azahar did not write {}", paths.ini.display()));
        }
    }
    configure(&paths.ini, &profile(&[]))?;
    let code = paths.data_root.join("code_jp.bin");
    let rom = std::env::var_os("DQ11_ROM").map(PathBuf::from).unwrap_or_else(|| crate::paths::boot_rom(root));
    if !code.is_file() && rom.is_file() {
        let img = crate::ctr::Image::open(&rom).map_err(|e| format!("{}: {e}", rom.display()))?;
        let exefs = img.ncch.exefs().map_err(|e| e.to_string())?.ok_or("the ROM has no ExeFS")?;
        let mut c = exefs.read(".code").map_err(|e| e.to_string())?;
        if img.ncch.exheader().map_err(|e| e.to_string())?.get(0x0D).is_some_and(|f| f & 1 == 1) {
            c = crate::blz::decompress(&c).map_err(|e| e.to_string())?;
        }
        fs::write(&code, c).map_err(|e| format!("{}: {e}", code.display()))?;
        log(format!("extracted {}", code.display()));
    }
    fs::write(
        paths.user.join("DQXI_EMU_PROFILE.txt"),
        "DQXI_Disassemblr emulator data root\nemulator binary copied once by `dqxi setup emulator` (dqxi_formats::emu::setup)\n",
    )
    .map_err(|e| e.to_string())?;
    log(format!("ready: {}", paths.exe.display()));
    log(format!("user:  {}", paths.user.display()));
    log(format!("saves: {}", paths.saves.display()));
    log(format!("runs:  {}", paths.runs.display()));
    Ok(())
}

/// `dqxi emu boot <rom> [--mod DIR] [--seconds N] [--hang-seconds N] [--shot PNG] [--save NAME] [--gpu G]
/// [--extra k=v,..] [--no-start] [--keep-open]` and `dqxi emu stop`.
pub fn run_cli(root: &Path, args: &[String]) -> crate::tools::ToolOut {
    use std::cell::RefCell;
    let out = RefCell::new(String::new());
    let say = |s: String| {
        out.borrow_mut().push_str(&s);
        out.borrow_mut().push('\n');
    };
    let fail = |msg: String, code: i32| crate::tools::ToolOut { stdout: String::new(), stderr: msg + "\n", code };
    match args.first().map(String::as_str) {
        Some("stop") => {
            let paths = Paths::new(root);
            let msg = stop_ctl_session(&paths).unwrap_or_else(|| "no step-by-step session".into());
            kill_test_emulators(&paths);
            crate::tools::ToolOut { stdout: format!("{msg}\n"), stderr: String::new(), code: 0 }
        }
        Some("boot") => {
            let mut o = BootOptions::new(crate::paths::boot_rom(root));
            let mut it = args[1..].iter();
            let mut positional = false;
            while let Some(a) = it.next() {
                let mut val = |name: &str| it.next().cloned().ok_or_else(|| format!("{name} needs a value"));
                let r: Result<(), String> = (|| {
                    match a.as_str() {
                        "--mod" => o.mod_dir = Some(PathBuf::from(val("--mod")?)),
                        "--seconds" => o.seconds = val("--seconds")?.parse().map_err(|_| "bad --seconds".to_string())?,
                        "--hang-seconds" => o.hang_seconds = val("--hang-seconds")?.parse().map_err(|_| "bad --hang-seconds".to_string())?,
                        "--shot" => o.shot = Some(PathBuf::from(val("--shot")?)),
                        "--save" => o.save = Some(val("--save")?),
                        "--gpu" => o.gpu = val("--gpu")?,
                        "--extra" => {
                            o.extra = val("--extra")?
                                .split(',')
                                .filter_map(|kv| kv.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
                                .collect()
                        }
                        "--no-start" => o.no_start = true,
                        "--keep-open" => o.keep_open = true,
                        s if !s.starts_with("--") && !positional => {
                            o.rom = PathBuf::from(s);
                            positional = true;
                        }
                        s => return Err(format!("unknown argument {s}")),
                    }
                    Ok(())
                })();
                if let Err(e) = r {
                    return fail(e, 2);
                }
            }
            let r = boot(root, &o, &say);
            crate::tools::ToolOut { stdout: out.into_inner(), stderr: String::new(), code: r.code }
        }
        Some("here") => {
            let r = (|| {
                let get = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
                let numbers: Vec<f32> = get("--at").ok_or("--at is missing")?.split(',').filter_map(|v| v.parse().ok()).collect();
                let spot = crate::start_here::Spot {
                    level: get("--level").ok_or("--level is missing")?,
                    flat: args.iter().any(|a| a == "--2d"),
                    at: [0, 1, 2].map(|i| numbers.get(i).copied().unwrap_or(0.0)),
                    facing: get("--facing").and_then(|v| v.parse().ok()).unwrap_or(0.0),
                };
                let shot = get("--shot").map(PathBuf::from).unwrap_or_else(|| Paths::new(root).runs.join("here.png"));
                let (export, save, gpu) = (get("--mod").map(PathBuf::from), get("--save").unwrap_or_default(), get("--gpu").unwrap_or("opengl".into()));
                crate::start_here::check(root, export.as_deref(), &spot, &save, &shot, &gpu, &get("--then").unwrap_or_default(), &say)
            })();
            let (code, stderr) = r.map_or_else(|e: String| (1, e + "\n"), |_| (0, String::new()));
            crate::tools::ToolOut { stdout: out.take(), stderr, code }
        }
        _ => fail("usage: dqxi emu boot <rom> [options] | dqxi tool tools.emu here --level <id> --at x,y,z [--2d] [--facing r] [--mod dir] [--save id] [--shot png] [--then \"A;DOWN;wait=2;flag=27508:1\"] | dqxi emu stop".into(), 2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_signatures_match_the_harness() {
        assert!(crash_line("[  12.3] Core.ARM11 <Critical> Data Abort at 0x00123456").is_some());
        assert!(crash_line("Unmapped Write32 0x0C1A8000").is_some());
        assert!(crash_line("ReadBlock: Unmapped Read from 0x34000000").is_none());
        assert!(crash_line("all fine\nnothing here").is_none());
    }

    #[test]
    fn configure_sets_values_and_pins_defaults() {
        let dir = std::env::temp_dir().join(format!("dqxi_emu_cfg_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let ini = dir.join("qt-config.ini");
        fs::write(&ini, "[Renderer]\r\ngraphics_api\\default=true\r\ngraphics_api=2\r\nframe_limit=100\r\nother=1\r\n").unwrap();
        configure(&ini, &profile(&[("graphics_api".into(), "1".into())])).unwrap();
        let text = fs::read_to_string(&ini).unwrap();
        assert_eq!(text, "[Renderer]\ngraphics_api\\default=false\ngraphics_api=1\nframe_limit=0\nother=1\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn movie_layout_matches_az_movie() {
        let mut m = Movie::default();
        m.press("START", 1.0).unwrap();
        let b = m.bytes(0.0);
        let n = ((1.12f64) * RATE) as usize;
        assert_eq!(b.len(), 256 + n * 14);
        assert_eq!(&b[0..4], b"CTM\x1B");
        assert_eq!(u64::from_le_bytes(b[84..92].try_into().unwrap()), 2 * n as u64);
        let at = |i: usize| u16::from_le_bytes(b[256 + i * 14 + 1..256 + i * 14 + 3].try_into().unwrap());
        assert_eq!(at(233), 0);
        assert_eq!(at(234), 8);
        assert_eq!(at(n - 1), 8);
    }

    /// Headless default: the emulator is started on an invisible desktop (`CreateDesktopW`), not on
    /// the user's desktop. `DQXI_EMU_VISIBLE=1` turns that off (then no desktop is created).
    #[cfg(windows)]
    #[test]
    fn hidden_desktop_is_created_and_runs_processes() {
        if hidden_desktop().is_none() {
            return; // visible window requested through the environment
        }
        let desk = hidden_desktop().expect("hidden desktop");
        let name = String::from_utf16_lossy(&desk[..desk.len() - 1]);
        assert!(name.starts_with("winsta0\\DQXI_Emu_"), "{name}");
        let cmd = std::env::var_os("ComSpec").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"));
        let mut p = Process::spawn(&cmd, &["/c".into(), "exit".into(), "7".into()], Path::new(r"C:\Windows")).expect("spawn on hidden desktop");
        let t0 = std::time::Instant::now();
        let code = loop {
            if let Some(c) = p.exit_code() {
                break c;
            }
            assert!(t0.elapsed().as_secs() < 10, "child on hidden desktop did not exit");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(code, 7);
    }

    /// Byte-identical to emutest/az.Movie: set DQXI_CTM_REF to a folder holding `ref_small.ctm`
    /// (START at 1 s, tail 0) and `ref_boot.ctm` (START at 430 s and 520 s, default tail) written by az.py.
    #[test]
    fn movie_bytes_equal_az_movie_when_reference_given() {
        let Some(dir) = std::env::var_os("DQXI_CTM_REF").map(PathBuf::from) else { return };
        let mut small = Movie::default();
        small.press("START", 1.0).unwrap();
        assert!(small.bytes(0.0) == fs::read(dir.join("ref_small.ctm")).unwrap(), "ref_small.ctm differs");
        let mut boot = Movie::default();
        boot.press("START", 430.0).unwrap();
        boot.press("START", 520.0).unwrap();
        assert!(boot.bytes(3600.0) == fs::read(dir.join("ref_boot.ctm")).unwrap(), "ref_boot.ctm differs");
    }
}
