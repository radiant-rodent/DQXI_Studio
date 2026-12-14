//! Will a code.bin survive Luma3DS's own code patching on a real 3DS / 2DS?
//! Port of `tools/luma_check.py`.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::tools::ToolOut;

pub const BASE: u32 = 0x0010_0000;
pub const PAYLOAD_SIZE: usize = 0x114;
pub const PAYLOAD_RESERVE: usize = 0x200;
pub const PATH_SIZE: usize = 39;

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

pub fn segments(exheader: &[u8]) -> [(u32, u32, u32); 3] {
    let mut out = [(0, 0, 0); 3];
    for i in 0..3 {
        let base = 0x10 + i * 0x10;
        out[i] = (u32le(exheader, base), u32le(exheader, base + 4), u32le(exheader, base + 8));
    }
    out
}

fn func_start(code: &[u8], mut pos: usize) -> Option<usize> {
    while pos >= 4 {
        pos -= 4;
        if code[pos + 2..pos + 4] == [0x2D, 0xE9] {
            return Some(pos);
        }
    }
    None
}

pub fn hook_sites(code: &[u8], exheader: &[u8]) -> BTreeMap<&'static str, usize> {
    let size = segments(exheader)[0].2 as usize;
    let n = (size / 4).min(code.len() / 4);
    let w = |i: usize| u32le(code, i * 4);
    let mut found: BTreeMap<&'static str, usize> = BTreeMap::new();
    for i in 0..n {
        let v = w(i);
        let name = if v == 0xE597_0010 && i + 2 < n && w(i + 1) == 0xE1CD_20D8 && (w(i + 2) & 0x00FF_FFFF) == 0x008D_0000 {
            Some("fsMountArchive")
        } else if v == 0xE24D_D028 && i + 3 < n && w(i + 1) == 0xE1A0_4000 && w(i + 2) == 0xE59F_60A8 && w(i + 3) == 0xE3A0_C001 {
            Some("fsMountArchive")
        } else if v == 0xE284_4001 && i + 2 < n && w(i + 1) == 0xE354_0020 && w(i + 2) == 0x3AFF_FFF0 {
            Some("fsUnmountArchive")
        } else if v == 0xE353_003A && i + 2 < n && (w(i + 1) & 0xFFFF_FF0F) == 0x0A00_0009 && (w(i + 2) & 0xFFFF_0FF0) == 0xE1A0_0400 {
            Some("fsUnmountArchive")
        } else if v == 0xE350_0008 && i + 2 < n && (w(i + 1) & 0xFFF0_0FF0) == 0xE180_0400 && (w(i + 2) & 0xFFF0_0FF0) == 0xE180_0FC0 {
            Some("fsRegisterArchive")
        } else if v == 0xE351_003A && i + 0xF < n && w(i + 1) == 0x1AFF_FFFC && w(i + 0xD) == 0xE590_C000 && w(i + 0xF) == 0xE12F_FF3C {
            Some("fsTryOpenFile")
        } else if v == 0x0803_0204 {
            Some("fsOpenFileDirectly")
        } else {
            None
        };
        if let Some(nm) = name
            && !found.contains_key(nm)
                && let Some(f) = func_start(code, i * 4) {
                    found.insert(nm, f);
                    if found.len() == 5 {
                        break;
                    }
                }
    }
    found
}

pub fn regions(exheader: &[u8]) -> Result<Vec<(u32, u32, &'static str)>, String> {
    let [(ta, _tp, ts), (ra, _rp, rs), (da, _dp, ds)] = segments(exheader);
    let rnd = |x: u32| (x + 0xFFF) & !0xFFF;
    if (rnd(ts) - ts) < PAYLOAD_SIZE as u32 {
        return Err("Luma would place its LayeredFS payload over a game function (not modelled)".into());
    }
    let mut out = vec![(ta + ts, (ta + rnd(ts)).min(ta + ts + PAYLOAD_RESERVE as u32), "Luma LayeredFS payload")];
    if (rnd(rs) - rs) >= PATH_SIZE as u32 {
        out.push((ra + rs, ra + rs + PATH_SIZE as u32, "Luma LayeredFS path"));
    } else if (rnd(ds) - ds) >= PATH_SIZE as u32 {
        out.push((da + ds, da + ds + PATH_SIZE as u32, "Luma LayeredFS path"));
    } else {
        return Err("Luma would place its LayeredFS path over a game function (not modelled)".into());
    }
    Ok(out)
}

pub fn check(code: &[u8], original: &[u8], exheader: &[u8]) -> Result<Vec<String>, String> {
    if code.len() != original.len() {
        return Ok(vec![format!("code.bin is {:#x} bytes, the game's code {:#x}", code.len(), original.len())]);
    }
    let mut problems = Vec::new();
    for (start, end, what) in regions(exheader)? {
        let a = (start - BASE) as usize;
        let b = (end - BASE) as usize;
        let diff: Vec<usize> = (a..b).filter(|&i| code[i] != original[i]).collect();
        if !diff.is_empty() {
            problems.push(format!(
                "{what} {start:#x}-{end:#x} overwrites changed code at {:#x}..{:#x} ({} bytes)",
                BASE + diff[0] as u32,
                BASE + *diff.last().unwrap() as u32,
                diff.len()
            ));
        }
    }
    let mine = hook_sites(code, exheader);
    let theirs = hook_sites(original, exheader);
    if mine != theirs {
        problems.push(format!("Luma finds other fs functions than in the original game: {mine:?} vs {theirs:?}"));
    }
    for name in ["fsOpenFileDirectly", "fsTryOpenFile"] {
        let Some(&o) = theirs.get(name) else {
            problems.push(format!("Luma finds no {name}: LayeredFS would not load"));
            continue;
        };
        if code[o..o + 4] != original[o..o + 4] {
            problems.push(format!("Luma hooks {name} at {:#x}, which this code.bin changed", BASE + o as u32));
        }
    }
    Ok(problems)
}

pub fn run_cli(root: &Path, args: &[String]) -> ToolOut {
    let orig_path = root.join("original").join("exefs").join("code.decompressed.bin");
    let exh_path = root.join("original").join("exheader.bin");
    let orig = match fs::read(&orig_path) {
        Ok(b) => b,
        Err(e) => return ToolOut { stdout: String::new(), stderr: format!("error reading retail code: {e}\n"), code: 1 },
    };
    let exh = match fs::read(&exh_path) {
        Ok(b) => b,
        Err(e) => return ToolOut { stdout: String::new(), stderr: format!("error reading exheader: {e}\n"), code: 1 },
    };
    let targets: Vec<String> = if args.is_empty() {
        vec![root.join("mod").join("code").join("code.bin").to_string_lossy().into_owned()]
    } else {
        args.to_vec()
    };
    let mut out = String::new();
    let mut bad = 0usize;
    for t in targets {
        let p = Path::new(&t);
        let full = if p.is_absolute() { p.to_path_buf() } else { root.join(p) };
        if !full.is_file() {
            out.push_str(&format!("{t}: missing\n"));
            bad += 1;
            continue;
        }
        let code = match fs::read(&full) {
            Ok(b) => b,
            Err(e) => {
                out.push_str(&format!("{t}: {e}\n"));
                bad += 1;
                continue;
            }
        };
        match check(&code, &orig, &exh) {
            Ok(probs) if probs.is_empty() => out.push_str(&format!("{t}: safe for Luma's LayeredFS\n")),
            Ok(probs) => {
                out.push_str(&format!("{t}: UNSAFE\n  {}\n", probs.join("\n  ")));
                bad += 1;
            }
            Err(e) => {
                out.push_str(&format!("{t}: UNSAFE\n  {e}\n"));
                bad += 1;
            }
        }
    }
    ToolOut { stdout: out, stderr: String::new(), code: if bad > 0 { 1 } else { 0 } }
}
