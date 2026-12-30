//! Starts the game at a chosen spot of a level (Play in the Level Editor).
//!
//! "Continue" puts the hero at arrival point 101 of the level the save names as its respawn point (that is how churches
//! work), or at the map's origin when the level has none. So a test run gets two throwaway files: a copy of the exported mod
//! whose level has point 101 at the spot, and a copy of a save that names the level. The keys to get there are pressed
//! through a small input hook in the copy's `code.bin` and the emulator's memory interface. The mod, the export and the
//! player's saves are only read.

use crate::paths::Shown;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::emu::{self, Paths, Rpc};
use crate::level_records::Level;
use crate::pack::Pack;
use crate::playtest_build::{map_id, member_now, stage};

type R<T> = Result<T, String>;

/// Folder of the test copy, and name of the test save in `third_party/emutest/saves`.
pub const NAME: &str = "start_here";
const ARRIVAL: u8 = 101;
/// a level that has the point, for levels without any
const DONOR: &str = "b002_101a";

#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub level: String,
    /// the 2D version of the level; `at` is then the cell (x, y)
    pub flat: bool,
    pub at: [f32; 3],
    /// rotation about the vertical axis (3D only)
    pub facing: f32,
}

// ------------------------------------------------------------------------------------------- level

/// Where a level file keeps its arrival points.
struct Kind {
    container: usize,
    field: usize,
    size: usize,
    number: usize,
}

const DEEP: Kind = Kind { container: 1092, field: 0x1B8, size: 48, number: 0x28 };
const FLAT: Kind = Kind { container: 804, field: 0xC0, size: 36, number: 0x19 };

pub(crate) fn has_layer(l: &Level) -> bool {
    !containers(l, &DEEP).is_empty()
}

fn containers(l: &Level, k: &Kind) -> Vec<usize> {
    let mut all: Vec<usize> =
        l.arrays.iter().filter(|a| a.esize == k.container).flat_map(|a| (0..a.count).map(|i| a.block + i * a.esize)).collect();
    all.sort_unstable();
    all.dedup();
    all
}

fn points(l: &Level, k: &Kind, container: usize) -> Vec<usize> {
    let a = l.arrays.iter().find(|a| a.desc == container + k.field && a.esize == k.size);
    a.map(|a| (0..a.count).map(|i| a.block + i * a.esize).collect()).unwrap_or_default()
}

/// The 3D or 2D version of a level as the mod has it, else the game's.
fn level_file(root: &Path, level: &str, flat: bool) -> Option<Vec<u8>> {
    let d = if flat { "level2d" } else { "level3d" };
    let (pack, member) = (format!("{d}/{level}.pack"), format!("{d}.bxon"));
    let own = || {
        let raw = std::fs::read(root.join("mod/romfs").join(&pack)).ok()?;
        let p = Pack::parse(&raw).ok()?;
        Some(p.data(p.entries.iter().find(|e| e.name == member)?).to_vec())
    };
    own().or_else(|| std::fs::read(root.join("game_data/packs").join(d).join(level).join(&member)).ok()).or_else(|| retail_member(root, &pack, &member).ok())
}

/// Whether the hero can be put into the level's 3D or 2D version. About a quarter of the levels have only one of them.
/// `None`: there is no file to tell from.
pub fn playable(root: &Path, level: &str, flat: bool) -> Option<bool> {
    let raw = level_file(root, level, flat)?;
    Some(!containers(&Level::new(&raw).ok()?, if flat { &FLAT } else { &DEEP }).is_empty())
}

/// The level with arrival point 101 at the spot, in every layer that has arrival points.
pub fn with_arrival(raw: &[u8], donor: &[u8], spot: &Spot) -> R<Vec<u8>> {
    let k = if spot.flat { FLAT } else { DEEP };
    let mut raw = raw.to_vec();
    let first = Level::new(&raw)?;
    let all = containers(&first, &k);
    let mut own: Vec<usize> = all.iter().copied().filter(|&c| !points(&first, &k, c).is_empty()).collect();
    let bare = own.is_empty();
    if bare {
        own.extend(all.first());
    }
    if own.is_empty() {
        return Err(format!("{} has no spawn point in the mod yet. Save the level with Ctrl+S, then press Play again", spot.level));
    }
    for c in own {
        let mut l = Level::new(&raw)?;
        let there = points(&l, &k, c);
        let at = match there.iter().find(|&&p| raw[p + k.number] == ARRIVAL) {
            Some(&p) => p,
            None => {
                let at = if bare {
                    let d = Level::new(donor)?;
                    let from = containers(&d, &k).into_iter().flat_map(|c| points(&d, &k, c)).next().ok_or("the donor level has no arrival point")?;
                    l.import_record(&d, from, Some(c))?
                } else {
                    l.duplicate(there[0])?
                };
                raw = l.finish()?;
                at
            }
        };
        raw[at + k.number] = ARRIVAL;
        if spot.flat {
            for (o, v) in [(0x10, spot.at[0]), (0x12, spot.at[1])] {
                raw[at + o..at + o + 2].copy_from_slice(&(v.max(0.0) as u16).to_le_bytes());
            }
            raw[at + 0x18] = 0;
        } else {
            for (i, v) in spot.at.iter().chain(&[0.0, spot.facing, 0.0]).enumerate() {
                raw[at + 0x10 + i * 4..at + 0x14 + i * 4].copy_from_slice(&v.to_le_bytes());
            }
        }
    }
    Ok(raw)
}

fn retail_member(root: &Path, pack: &str, member: &str) -> R<Vec<u8>> {
    let path = root.join("game_data/romfs").join(pack);
    let raw = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.shown()))?;
    let p = Pack::parse(&raw)?;
    let e = p.entries.iter().find(|e| e.name == member).ok_or_else(|| format!("{pack} has no {member}"))?;
    Ok(p.data(e).to_vec())
}

// -------------------------------------------------------------------------------------------- save

const SLOT_SIZE: usize = 51376;
const AREA: usize = 0x6FC4;
const MODE: usize = 0x6FCC;
const RESPAWN: usize = 0x6FD8;

/// One slot of a save the test can start with.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    /// the `00000001` folder
    pub dir: PathBuf,
    pub slot: usize,
    pub hero: String,
    pub level: u16,
    pub seconds: u32,
    /// where it comes from, for the list
    pub source: String,
}

impl Slot {
    pub fn id(&self) -> String {
        format!("{}|{}", self.source, self.slot)
    }
    pub fn label(&self) -> String {
        if self.source == TEST_SAVE {
            return format!("the test save ({}, level {})", self.hero, self.level);
        }
        format!("{}, level {}, {}:{:02} h ({})", self.hero, self.level, self.seconds / 3600, self.seconds / 60 % 60, self.source)
    }
}

fn u16_at(d: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([d[o], d[o + 1]])
}

fn slots_in(dir: &Path, source: &str, out: &mut Vec<Slot>) {
    for slot in 0..3 {
        let Ok(d) = std::fs::read(dir.join(format!("Data{slot}"))) else { continue };
        if d.len() != SLOT_SIZE {
            continue;
        }
        let name: Vec<u16> = (0..7).map(|i| u16_at(&d, 2 + i * 2)).take_while(|&c| c != 0).collect();
        let hero = String::from_utf16_lossy(&name);
        let seconds = u32::from_le_bytes(d[0x3E24..0x3E28].try_into().unwrap());
        if !hero.trim().is_empty() {
            out.push(Slot { dir: dir.to_path_buf(), slot, hero, level: u16_at(&d, 0x10), seconds, source: source.into() });
        }
    }
}

/// Saves of the project's test emulator and of the emulators installed for this user, the longest played first.
pub fn saves(root: &Path, app_data: Option<&Path>) -> Vec<Slot> {
    let mut out = vec![];
    for e in std::fs::read_dir(Paths::new(root).saves).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name != NAME {
            slots_in(&e.path().join("00000001"), &name, &mut out);
        }
    }
    for app in ["Azahar", "AzaharPlus", "Lime3DS", "Citra"] {
        let Some(base) = app_data else { break };
        let zeros = "0".repeat(32);
        let dir = base.join(app).join("sdmc/Nintendo 3DS").join(&zeros).join(&zeros).join("title/00040000/00199200/data/00000001");
        slots_in(&dir, app, &mut out);
    }
    out.sort_by(|a, b| b.seconds.cmp(&a.seconds).then_with(|| a.id().cmp(&b.id())));
    out
}

/// `slot` with the hero's respawn point in level `map`.
pub fn save_at(slot: &[u8], map: u16, flat: bool) -> R<Vec<u8>> {
    if slot.len() != SLOT_SIZE {
        return Err("this is not a save slot of the game".into());
    }
    let mut d = slot.to_vec();
    let [lo, hi] = map.to_le_bytes();
    d[AREA..AREA + 2].copy_from_slice(&[lo, hi]);
    d[MODE] = !flat as u8;
    d[RESPAWN..RESPAWN + 12].copy_from_slice(&[0, 0, lo, hi, ARRIVAL, 0, lo, hi, ARRIVAL, 2, 1, 0xFF]);
    let end = SLOT_SIZE - 8;
    let mut sum = flate2::Crc::new();
    sum.update(&d[..end]);
    d[end + 4..].copy_from_slice(&sum.sum().to_le_bytes());
    Ok(d)
}

/// Writes the test save: every slot is the chosen one, so it does not matter which the game offers first.
fn write_save(root: &Path, from: &Slot, map: u16, flat: bool) -> R<()> {
    let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.shown());
    // before the last test save is replaced: otherwise it would look like the player's own
    emu::keep_session(&Paths::new(root))?;
    let to = Paths::new(root).saves.join(NAME);
    if to.is_dir() {
        std::fs::remove_dir_all(&to).map_err(|e| err(&to, e))?;
    }
    let dir = to.join("00000001");
    std::fs::create_dir_all(&dir).map_err(|e| err(&dir, e))?;
    let raw = std::fs::read(from.dir.join(format!("Data{}", from.slot))).map_err(|e| err(&from.dir, e))?;
    let data = save_at(&raw, map, flat)?;
    let mini = std::fs::read(from.dir.join(format!("mini_{}", from.slot))).ok();
    for e in std::fs::read_dir(&from.dir).map_err(|e| err(&from.dir, e))?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let to = dir.join(&name);
        let done = match (&mini, &name) {
            (_, n) if n.starts_with("Data") => std::fs::write(&to, &data),
            (Some(m), n) if n.starts_with("mini_") => std::fs::write(&to, m),
            _ if e.path().is_file() => std::fs::copy(e.path(), &to).map(|_| ()),
            _ => Ok(()),
        };
        done.map_err(|e| err(&to, e))?;
    }
    let meta = from.dir.with_file_name("00000001.metadata");
    if meta.is_file() {
        std::fs::copy(&meta, to.join("00000001.metadata")).map_err(|e| err(&meta, e))?;
    }
    Ok(())
}

// --------------------------------------------------------------------------------------------- keys

const CODE_BASE: usize = 0x10_0000;
/// end of nn::hid::PadReader::Read: `ldr r1, [sp, #0x20]`
const PAD_READ: usize = 0x11_AD3C;
const PAD_READ_WAS: [u8; 4] = [0x20, 0x10, 0x9D, 0xE5];
/// adds the buttons in the mailbox to every pad entry the game reads (tools/emu/testhook.py)
const HOOK: &str = "1d402de988009fe5002090e5043090e5184090e5000054e3050000da000059e3030000da014044e2184080e5144090e5042082e10040a0e3\
000059e3044080c5090054e10c0000aa04c281e000e09ce502e08ee100e08ce504e09ce503e08ee104e08ce50ce090e501001ee308e090150ce08c15014084e2\
f0ffffea104090e5014084e2104080e51d40bde820109de51eff2fe1009f8300";
const MAILBOX: u32 = 0x0083_9F00;
/// `Os_GetGameWork` and `Game_GetWork` keep their objects here
const GAME: u32 = 0x007B_E300;
const WORK: u32 = 0x007B_E320;
/// the loaded save's area number in the work object, and the respawn level after it
const WORK_AREA: u32 = 0x27C5C;
const BUTTON_A: u32 = 1;
const BUTTON_B: u32 = 2;

/// `code` with the input hook.
pub fn with_keys(code: &[u8]) -> R<Vec<u8>> {
    let hook: Vec<u8> = (0..HOOK.len() / 2).map(|i| u8::from_str_radix(&HOOK[i * 2..i * 2 + 2], 16).unwrap_or(0)).collect();
    let site = PAD_READ - CODE_BASE;
    if code.get(site..site + 4) != Some(&PAD_READ_WAS) {
        return Err("the mod changes how the game reads its buttons".into());
    }
    // the end of .text is empty, except for the English translation's additions and what Luma puts there
    let free = |at: &usize| code.get(at - CODE_BASE..at - CODE_BASE + hook.len()).is_some_and(|c| c.iter().all(|&b| b == 0));
    let at = std::iter::once(0x72_4F00).chain((0x72_4240..0x72_5000 - hook.len()).step_by(8)).find(free).ok_or("the mod's code leaves no room")?;
    let mut out = code.to_vec();
    out[at - CODE_BASE..at - CODE_BASE + hook.len()].copy_from_slice(&hook);
    let jump = 0xEB00_0000u32 | (((at - (PAD_READ + 8)) >> 2) as u32 & 0xFF_FFFF);
    out[site..site + 4].copy_from_slice(&jump.to_le_bytes());
    Ok(out)
}

/// The game's state while it starts.
#[derive(Debug, PartialEq)]
enum Now {
    Menus,
    /// the save is loaded, the level is not
    Loading,
    In(u16),
}

fn state(rpc: &mut Rpc, map: u16) -> Now {
    let mut word = |at: u32| rpc.read_memory(at, 4).filter(|d| d.len() == 4).map_or(0, |d| u32::from_le_bytes(d.try_into().unwrap()));
    let game = word(GAME);
    let field = if game == 0 { 0 } else { word(game + 8) };
    let level = if field == 0 { 0 } else { word(field + 0xB4) };
    if level != 0 {
        let id = word(level + 0x14) as u16;
        if id != 0xFFFF {
            return Now::In(id);
        }
    }
    let work = word(WORK);
    let map = map as u32;
    if work != 0 && word(work + WORK_AREA) & 0xFFFF == map && word(work + WORK_AREA + 0x14) >> 16 == map {
        return Now::Loading;
    }
    Now::Menus
}

/// Presses A through the opening and the menus, then B at the story recap, until a level is there. Returns the level's
/// number.
pub fn press_to_level(rpc: &mut Rpc, map: u16, limit: Duration, mut alive: impl FnMut() -> bool) -> R<u16> {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if !alive() {
            return Err("the emulator was closed".into());
        }
        let button = match state(rpc, map) {
            Now::In(id) => return Ok(id),
            Now::Loading => BUTTON_B,
            Now::Menus => BUTTON_A,
        };
        let _ = rpc.write_memory(MAILBOX + 20, &[button.to_le_bytes(), 3u32.to_le_bytes()].concat());
        std::thread::sleep(Duration::from_millis(400));
    }
    Err("the level did not load in time".into())
}

// ------------------------------------------------------------------------------------------- launch

/// One step of `check`'s `then`. True when it changed the picture.
fn do_step(rpc: &mut Rpc, step: &str) -> R<bool> {
    let bad = || format!("unknown step {step}");
    if step == "shot" {
        return Ok(true);
    }
    if let Some(s) = step.strip_prefix("wait=") {
        std::thread::sleep(Duration::from_secs_f32(s.parse().map_err(|_| bad())?));
        return Ok(false);
    }
    if let Some((at, v)) = step.strip_prefix("flag=").and_then(|f| f.split_once(':')) {
        let (at, v) = (u32::from_str_radix(at, 16).map_err(|_| bad())?, v.parse::<u8>().map_err(|_| bad())?);
        let work = rpc.read_memory(WORK, 4).and_then(|d| d.try_into().ok()).map(u32::from_le_bytes).filter(|w| *w != 0).ok_or("the game has no save data yet")?;
        rpc.write_memory(work + at, &[v])?;
        return Ok(false);
    }
    // `A!`: the next step follows at once. `DOWN*60`: held for that many frames
    let (step, rush) = step.strip_suffix('!').map_or((step, false), |s| (s, true));
    let (step, frames) = step.split_once('*').map_or(Ok((step, 3)), |(b, n)| n.parse::<u32>().map(|n| (b, n)).map_err(|_| bad()))?;
    let button: u32 = match step {
        "A" => BUTTON_A,
        "B" => BUTTON_B,
        "RIGHT" => 0x10,
        "LEFT" => 0x20,
        "UP" => 0x40,
        "DOWN" => 0x80,
        "START" => 8,
        "R" => 0x100,
        "L" => 0x200,
        "X" => 0x400,
        "Y" => 0x800,
        _ => return Err(bad()),
    };
    let _ = rpc.write_memory(MAILBOX + 20, &[button.to_le_bytes(), frames.to_le_bytes()].concat());
    if rush {
        return Ok(false);
    }
    std::thread::sleep(Duration::from_millis(1500 + u64::from(frames) * 1000 / 60));
    Ok(true)
}

/// What [`prepare`] made.
#[derive(Debug)]
pub struct Ready {
    /// the test copy of the exported mod
    pub dir: PathBuf,
    pub map: u16,
    /// why nobody will press the keys, if so
    pub no_keys: Option<String>,
}

/// Makes the test copy of `export` (`out/luma`) and the test save.
pub fn prepare(root: &Path, export: Option<&Path>, spot: &Spot, save: &Slot) -> R<Ready> {
    let dir = root.join("build").join(NAME);
    if dir.is_dir() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.shown()))?;
    }
    std::fs::create_dir_all(dir.join("romfs")).map_err(|e| format!("{}: {e}", dir.shown()))?;
    if let Some(e) = export {
        emu::copy_dir_all(&emu::resolve_mod(e)?, &dir)?;
    }
    let packs = root.join("game_data/packs");
    let map = map_id(root, &dir, &spot.level)? as u16;
    let (folder, member) = if spot.flat { ("level2d", "level2d.bxon") } else { ("level3d", "level3d.bxon") };
    let pack = format!("{folder}/{}.pack", spot.level);
    let raw = member_now(&dir, &pack, member, &packs.join(folder).join(&spot.level).join(member)).or_else(|_| retail_member(root, &pack, member))?;
    let donor = retail_member(root, &format!("{folder}/{DONOR}.pack"), member)?;
    stage(root, &dir, &pack, member, &with_arrival(&raw, &donor, spot)?)?;
    write_save(root, save, map, spot.flat)?;
    let at = [dir.join("code.bin"), dir.join("exefs/code.bin")].into_iter().find(|p| p.is_file());
    let from = at.clone().unwrap_or_else(|| crate::game_version::code_path(root, None));
    let code = std::fs::read(&from).map_err(|e| format!("{}: {e}", from.shown())).and_then(|c| with_keys(&c));
    let no_keys = match code {
        Ok(code) => std::fs::write(at.unwrap_or_else(|| dir.join("code.bin")), code).err().map(|e| e.to_string()),
        Err(e) => Some(e),
    };
    Ok(Ready { dir, map, no_keys })
}

/// The save that comes with Studio (hero "Hero", early in the story), in `saves/`.
pub const TEST_SAVE: &str = "test_save";

/// Deflated: a slot, its `mini` file, `system` and the folder's metadata. No timestamps or names of a real player.
const TEST_SAVE_DATA: &[u8] = include_bytes!("../data/test_save.bin");

/// Puts the test save into `saves/` unless it is there.
pub fn ensure_test_save(root: &Path) -> R<()> {
    use std::io::Read;
    let to = Paths::new(root).saves.join(TEST_SAVE);
    if to.is_dir() {
        return Ok(());
    }
    let mut all = vec![];
    flate2::read::DeflateDecoder::new(TEST_SAVE_DATA).read_to_end(&mut all).map_err(|e| e.to_string())?;
    let (slot, rest) = all.split_at(SLOT_SIZE);
    let (mini, rest) = rest.split_at(20);
    let (system, meta) = rest.split_at(rest.len() - 16);
    // two slots: the game does not always offer the first one
    let files = [("Data0", slot), ("Data1", slot), ("mini_0", mini), ("mini_1", mini), ("system", system)];
    // complete or not at all; the unfinished copy is not among the saves
    let part = Paths::new(root).saves.with_file_name("test_save.part");
    let dir = part.join("00000001");
    let write = || {
        std::fs::create_dir_all(&dir)?;
        std::fs::create_dir_all(Paths::new(root).saves)?;
        for (name, data) in files {
            std::fs::write(dir.join(name), data)?;
        }
        std::fs::write(part.join("00000001.metadata"), meta)?;
        std::fs::rename(&part, &to)
    };
    write().map_err(|e: std::io::Error| format!("{}: {e}", to.shown()))
}

/// The save a run starts with: the chosen one, else the test save, else the longest played.
pub fn pick(all: &[Slot], chosen: &str) -> Option<Slot> {
    let test = || all.iter().find(|s| s.source == TEST_SAVE);
    all.iter().find(|s| s.id() == chosen).or_else(test).or_else(|| all.first()).cloned()
}

/// `dqxi emu here`: the same without a visible window, ends with a picture.
///
/// `then`: what to do in the level, e.g. `flag=27508:1;A;A;DOWN;wait=2`: buttons (a picture `<shot>_<n>.png` after each,
/// `DOWN*60` holds one for 60 frames, `A!` does not wait), `shot` (a picture right away), seconds to wait, and bytes of the game's save data in memory (hex offset:value).
#[allow(clippy::too_many_arguments)]
pub fn check(root: &Path, export: Option<&Path>, spot: &Spot, chosen: &str, shot: &Path, gpu: &str, then: &str, log: &dyn Fn(String)) -> R<()> {
    let app_data = std::env::var_os("APPDATA").map(PathBuf::from);
    ensure_test_save(root)?;
    let save = pick(&saves(root, app_data.as_deref()), chosen).ok_or("there is no save to start with")?;
    log(format!("save: {}", save.label()));
    let paths = Paths::new(root);
    emu::kill_test_emulators(&paths);
    let ready = prepare(root, export, spot, &save)?;
    if let Some(why) = ready.no_keys {
        return Err(why);
    }
    let api = emu::gpu_value(gpu).ok_or("unknown GPU backend")?;
    let settings = emu::profile(&[("graphics_api".into(), api.into())]);
    let work = shot.parent().unwrap_or(root).to_path_buf();
    let mut e = emu::Emu::start(paths, &crate::paths::boot_rom(root), Some(&ready.dir), Some(NAME), &settings, None, &work, log)?;
    let mut rpc = Rpc::new(Duration::from_secs(2), 2)?;
    let begun = Instant::now();
    let there = press_to_level(&mut rpc, ready.map, Duration::from_secs(60), || e.crashed().is_none());
    log(format!("level {there:?} (wanted {}) after {:.1} s, {:.1} s in the game", ready.map, begun.elapsed().as_secs_f64(), e.game_time()));
    std::thread::sleep(Duration::from_secs(2));
    let mut done = Ok(());
    for (n, step) in then.split(';').filter(|s| !s.is_empty()).enumerate() {
        let picture = shot.with_file_name(format!("{}_{n}.png", shot.file_stem().unwrap_or_default().to_string_lossy()));
        done = done.and_then(|()| do_step(&mut rpc, step)).and_then(|shows| if shows { e.shot(&picture).map(|_| ()) } else { Ok(()) });
    }
    let crash = e.crashed();
    let shot = e.shot(shot);
    e.stop();
    if let Some(c) = crash {
        return Err(format!("crash: {c}"));
    }
    shot?;
    done?;
    match there? {
        id if id == ready.map => Ok(()),
        id => Err(format!("the game went to level {id}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap().to_path_buf()
    }
    fn member(level: &str, flat: bool) -> Option<Vec<u8>> {
        let d = if flat { "level2d" } else { "level3d" };
        retail_member(&root(), &format!("{d}/{level}.pack"), &format!("{d}.bxon")).ok()
    }
    fn spot(level: &str, flat: bool) -> Spot {
        Spot { level: level.into(), flat, at: if flat { [21.0, 34.0, 0.0] } else { [1.5, 0.25, -7.0] }, facing: 1.0 }
    }
    /// every arrival point: container, number, record
    fn all(raw: &[u8], flat: bool) -> Vec<(usize, u8, Vec<u8>)> {
        let (l, k) = (Level::new(raw).unwrap(), if flat { FLAT } else { DEEP });
        containers(&l, &k)
            .into_iter()
            .enumerate()
            .flat_map(|(i, c)| points(&l, &k, c).into_iter().map(move |p| (i, p)))
            .map(|(i, p)| (i, raw[p + k.number], raw[p..p + k.size].to_vec()))
            .collect()
    }
    fn is_there(r: &[u8], s: &Spot) -> bool {
        if s.flat {
            return (u16_at(r, 0x10), u16_at(r, 0x12)) == (s.at[0] as u16, s.at[1] as u16);
        }
        (0..3).all(|i| r[0x10 + i * 4..0x14 + i * 4] == s.at[i].to_le_bytes()) && r[0x20..0x24] == s.facing.to_le_bytes()
    }

    #[test]
    fn the_arrival_point_moves_and_the_others_stay() {
        for (level, flat) in [("b002_101a", false), ("b002_001a", false), ("b002_101a", true), ("d002_002a", true)] {
            let (Some(raw), Some(donor)) = (member(level, flat), member("b002_101a", flat)) else { return };
            let s = spot(level, flat);
            let new = with_arrival(&raw, &donor, &s).unwrap();
            let (before, after) = (all(&raw, flat), all(&new, flat));
            let hits: Vec<_> = after.iter().filter(|p| p.1 == ARRIVAL).collect();
            assert!(!hits.is_empty() && hits.iter().all(|p| is_there(&p.2, &s)), "{level} {flat}");
            for p in before.iter().filter(|p| p.1 != ARRIVAL) {
                assert!(after.iter().any(|q| q.1 == p.1 && q.0 == p.0), "{level} {flat}: point {} is gone", p.1);
            }
        }
    }

    /// All level files of the game, on a few threads.
    #[test]
    fn every_level_takes_an_arrival_point() {
        let mut none = vec![];
        for flat in [false, true] {
            let dir = if flat { "level2d" } else { "level3d" };
            let Some(donor) = member("b002_101a", flat) else { return };
            let Ok(files) = std::fs::read_dir(root().join("game_data/romfs").join(dir)) else { return };
            let names: Vec<String> = files.flatten().filter_map(|e| e.file_name().to_str()?.strip_suffix(".pack").map(String::from)).collect();
            let found = std::thread::scope(|t| {
                let jobs: Vec<_> = names
                    .chunks(names.len() / 4 + 1)
                    .map(|part| {
                        let donor = &donor;
                        t.spawn(move || {
                            let mut none = vec![];
                            for n in part {
                                let Some(raw) = member(n, flat) else { continue };
                                let s = spot(n, flat);
                                match with_arrival(&raw, donor, &s) {
                                    Ok(new) => assert!(all(&new, flat).iter().any(|p| p.1 == ARRIVAL && is_there(&p.2, &s)), "{n} {flat}"),
                                    Err(e) => none.push((n.clone(), flat, e)),
                                }
                            }
                            none
                        })
                    })
                    .collect();
                jobs.into_iter().flat_map(|j| j.join().unwrap()).collect::<Vec<_>>()
            });
            println!("{dir}: {} levels, {} without a layer", names.len(), found.len());
            none.extend(found);
        }
        println!("{none:?}");
        assert!(none.iter().all(|n| n.2.contains("no spawn point in the mod yet")), "{none:?}");
    }

    fn slot(level: u8, seconds: u32) -> Vec<u8> {
        let mut d = vec![0; SLOT_SIZE];
        d[2..6].copy_from_slice(&[b'A', 0, b'b', 0]);
        d[0x10] = level;
        d[0x3E24..0x3E28].copy_from_slice(&seconds.to_le_bytes());
        d[SLOT_SIZE - 8] = 0x5E;
        d
    }

    #[test]
    fn the_save_points_at_the_level_and_checks_out() {
        let old = slot(7, 60);
        let new = save_at(&old, 0x1234, true).unwrap();
        assert_eq!((u16_at(&new, AREA), new[MODE], u16_at(&new, RESPAWN + 2), new[RESPAWN + 4]), (0x1234, 0, 0x1234, ARRIVAL));
        let mut sum = flate2::Crc::new();
        sum.update(&new[..SLOT_SIZE - 8]);
        assert_eq!((new[SLOT_SIZE - 8], &new[SLOT_SIZE - 4..]), (0x5E, &sum.sum().to_le_bytes()[..]));
        let touched = (0..SLOT_SIZE).filter(|&i| old[i] != new[i]).all(|i| (AREA..RESPAWN + 12).contains(&i) || i >= SLOT_SIZE - 4);
        assert!(touched, "the party or the story changed");
        assert!(save_at(&old[1..], 1, false).is_err());
    }

    #[test]
    fn saves_are_found_and_picked() {
        let root = std::env::temp_dir().join(format!("dqxi_here_{}", std::process::id()));
        let base = root.join("third_party/emutest/saves");
        for (name, seconds) in [("short", 100), ("long", 9000), (NAME, 99999)] {
            std::fs::create_dir_all(base.join(name).join("00000001")).unwrap();
            std::fs::write(base.join(name).join("00000001/Data1"), slot(3, seconds)).unwrap();
        }
        std::fs::write(base.join("short/00000001/Data0"), b"broken").unwrap();
        // DQ11_EMUTEST would point somewhere else
        if std::env::var_os("DQ11_EMUTEST").is_none() {
            let all = saves(&root, None);
            assert_eq!(all.iter().map(Slot::id).collect::<Vec<_>>(), ["long|1", "short|1"]);
            assert_eq!(all[0].label(), "Ab, level 3, 2:30 h (long)");
            assert_eq!(pick(&all, "").unwrap().source, "long");
            assert_eq!(pick(&all, "short|1").unwrap().source, "short");
            assert_eq!(pick(&all, "gone|0").unwrap().source, "long");
            assert!(pick(&[], "").is_none());
            write_save(&root, &all[1], 5, false).unwrap();
            assert_eq!(std::fs::read(base.join(NAME).join("00000001/Data1")).unwrap(), save_at(&slot(3, 100), 5, false).unwrap());
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_test_save_is_there_and_comes_first() {
        let root = std::env::temp_dir().join(format!("dqxi_testsave_{}", std::process::id()));
        if std::env::var_os("DQ11_EMUTEST").is_some() {
            return;
        }
        let paths = Paths::new(&root);
        std::fs::create_dir_all(paths.saves.join("long/00000001")).unwrap();
        std::fs::write(paths.saves.join("long/00000001/Data0"), slot(9, u32::MAX)).unwrap();
        ensure_test_save(&root).unwrap();
        let all = saves(&root, None);
        let save = pick(&all, "").unwrap();
        assert_eq!((save.source.as_str(), save.hero.as_str()), (TEST_SAVE, "Hero"));
        assert_eq!(pick(&all, "long|0").unwrap().source, "long");
        let dir = paths.saves.join(TEST_SAVE).join("00000001");
        for f in ["Data0", "Data1"] {
            let d = std::fs::read(dir.join(f)).unwrap();
            let mut sum = flate2::Crc::new();
            sum.update(&d[..SLOT_SIZE - 8]);
            assert_eq!(d[SLOT_SIZE - 4..], sum.sum().to_le_bytes(), "{f}: the game would call it damaged");
            // the StreetPass profile has the name again
            assert_eq!(d[0xC46C..0xC476], *b"H\0e\0r\0o\0\0\0");
        }
        assert!(["mini_0", "mini_1", "system"].iter().all(|f| dir.join(f).is_file()));
        // a run with it leaves nothing behind that looks like the player's own save
        emu::install_save(&paths, Some(TEST_SAVE)).unwrap();
        emu::install_save(&paths, None).unwrap();
        assert!(!paths.saves.join(emu::LAST_SESSION).exists());
        // what the user puts there instead stays
        std::fs::write(dir.join("Data0"), slot(5, 1)).unwrap();
        ensure_test_save(&root).unwrap();
        assert_eq!(std::fs::read(dir.join("Data0")).unwrap(), slot(5, 1));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_keys_fit_into_the_game_and_leave_the_rest() {
        let mut seen = 0;
        for f in ["original/exefs/code.decompressed.bin", "versions/en/code/code.decompressed.bin"] {
            let Ok(code) = std::fs::read(root().join(f)) else { continue };
            let new = with_keys(&code).unwrap();
            let changed: Vec<usize> = (0..code.len()).filter(|&i| code[i] != new[i]).collect();
            assert!(new.len() == code.len() && changed.len() <= 4 + HOOK.len() / 2);
            assert!(changed.iter().filter(|&&i| i >= PAD_READ - CODE_BASE + 4).all(|&i| code[i] == 0), "{f}: code was overwritten");
            assert!(with_keys(&new).is_err(), "twice");
            seen += 1;
        }
        assert!(seen > 0 || !root().join("original/exefs").is_dir(), "no code file was tested");
    }

    #[test]
    fn a_save_made_while_testing_is_kept_but_test_saves_are_not() {
        let root = std::env::temp_dir().join(format!("dqxi_kept_{}", std::process::id()));
        if std::env::var_os("DQ11_EMUTEST").is_some() {
            return;
        }
        let paths = Paths::new(&root);
        let old = paths.saves.join("old/00000001");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("Data0"), slot(3, 100)).unwrap();
        let all = saves(&root, None);
        for map in [5, 6, 7] {
            write_save(&root, &all[0], map, false).unwrap();
            emu::install_save(&paths, Some(NAME)).unwrap();
        }
        assert!(!paths.saves.join(emu::LAST_SESSION).exists(), "a test save was taken for the player's");
        // the player saves in the game
        std::fs::write(paths.save_dir.join("00000001/Data0"), slot(4, 200)).unwrap();
        write_save(&root, &all[0], 8, false).unwrap();
        emu::install_save(&paths, Some(NAME)).unwrap();
        assert_eq!(std::fs::read(paths.saves.join(emu::LAST_SESSION).join("00000001/Data0")).unwrap(), slot(4, 200));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
