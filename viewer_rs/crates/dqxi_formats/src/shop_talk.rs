//! Sets of shop lines ("talking styles") beyond the game's seven.
//!
//! `ui/common_3d|2d/shop_msg` is 40 lines x 7 styles; a shop row names its style in byte 1. The one reader of the table
//! (0x1C0F28) shows nothing for a style above 6. Own sets go behind the game's data: the free word in front of the table
//! leads to `{count, count x {name, 40 x line}}`, and the reader is rewritten in its own place to look there from style 7 on.
//! The game's own table stays as it is, so nobody else's lines change, and the sets travel with the mod's pack.

use crate::paths::Shown;
use std::path::Path;

use crate::codebin::ModCode;
use crate::pack::Pack;
use crate::text::{cstr, game_bytes};

/// styles of the game; own set 0 is style 7
pub const STYLES: usize = 7;
pub const LINES: usize = 40;
/// a shop names its style in one byte
pub const MOST: usize = 64;
/// the two banks (3D and 2D mode): pack and member
pub const BANKS: [(&str, &str); 2] = [("ui/common_3d.pack", MEMBER), ("ui/common_2d.pack", MEMBER)];
const MEMBER: &str = "shop_msg.bxon";
const LINK: usize = 0x28;
const TABLE: usize = 0x2C;
const FREE: u32 = 0x2626_2626;
/// name + lines, eight bytes each
const SET: usize = 8 + LINES * 8;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Set {
    pub name: String,
    /// tagged text of each line
    pub lines: Vec<String>,
}

fn word(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// Where the self-relative pointer at `at` leads.
fn follow(d: &[u8], at: usize) -> Option<usize> {
    let v = word(d, at)?;
    if v == 0 {
        return None;
    }
    let to = (at as i64 + i64::from(v as i32)) as usize;
    (to < d.len()).then_some(to)
}

pub fn is_bank(d: &[u8]) -> bool {
    d.starts_with(b"BXON") && d.get(0x0C..0x14) == Some(&b"ShopMsg\0"[..]) && word(d, 0x20) == Some(LINES as u32) && word(d, 0x24) == Some(8)
}

/// Start of the own sets.
fn block(d: &[u8]) -> Option<usize> {
    if !is_bank(d) || word(d, LINK)? == FREE {
        return None;
    }
    follow(d, LINK)
}

/// The item of a line: `{argument count, -> arguments, -> text, 0}`.
fn item(d: &[u8], entry: usize) -> Option<usize> {
    if word(d, entry)? == 0 { None } else { follow(d, entry + 4) }
}

fn text(d: &[u8], entry: usize) -> String {
    item(d, entry).and_then(|i| follow(d, i + 8)).map(|t| cstr(d, Some(t))).unwrap_or_default()
}

fn arguments(d: &[u8], entry: usize) -> Vec<u8> {
    let read = || {
        let i = item(d, entry)?;
        let n = word(d, i)? as usize;
        d.get(follow(d, i + 4)?..)?.get(..n.min(16)).map(<[u8]>::to_vec)
    };
    read().unwrap_or_default()
}

/// The game's lines of a style.
pub fn style_lines(d: &[u8], style: usize) -> Vec<String> {
    (0..LINES).map(|l| text(d, TABLE + (l * STYLES + style.min(STYLES - 1)) * 8)).collect()
}

pub fn sets(d: &[u8]) -> Vec<Set> {
    let Some(at) = block(d) else { return Vec::new() };
    let n = word(d, at).unwrap_or(0) as usize;
    if n > MOST {
        return Vec::new();
    }
    (0..n)
        .map(|s| {
            let s = at + 4 + s * SET;
            Set { name: follow(d, s + 4).map(|t| cstr(d, Some(t))).unwrap_or_default(), lines: (0..LINES).map(|l| text(d, s + 8 + l * 8)).collect() }
        })
        .collect()
}

/// The bank with exactly these own sets.
pub fn with_sets(d: &[u8], sets: &[Set]) -> Result<Vec<u8>, String> {
    if !is_bank(d) {
        return Err("this is not the list of shop lines".into());
    }
    if sets.len() > MOST {
        return Err(format!("there is room for {MOST} own sets of shop lines"));
    }
    let mut out = d[..block(d).unwrap_or(d.len())].to_vec();
    out[LINK..LINK + 4].copy_from_slice(&FREE.to_le_bytes());
    if sets.is_empty() {
        return Ok(out);
    }
    pad(&mut out);
    let at = out.len();
    link(&mut out, LINK, at);
    out.extend_from_slice(&(sets.len() as u32).to_le_bytes());
    out.resize(at + 4 + sets.len() * SET, 0);
    for (s, set) in sets.iter().enumerate() {
        let s = at + 4 + s * SET;
        let name = put_text(&mut out, &set.name)?;
        link(&mut out, s + 4, name);
        for l in 0..LINES {
            // what the line does besides its text is the same in every style (line 15, never shown, aside)
            let args = arguments(d, TABLE + l * STYLES * 8);
            let entry = s + 8 + l * 8;
            let i = out.len();
            out.resize(i + 16, 0);
            out[entry..entry + 4].copy_from_slice(&1u32.to_le_bytes());
            link(&mut out, entry + 4, i);
            if !args.is_empty() {
                out[i..i + 4].copy_from_slice(&(args.len() as u32).to_le_bytes());
                let a = out.len();
                link(&mut out, i + 4, a);
                out.extend_from_slice(&args);
                pad(&mut out);
            }
            let t = put_text(&mut out, set.lines.get(l).map_or("", String::as_str)).map_err(|e| format!("{}: {e}", set.name))?;
            link(&mut out, i + 8, t);
        }
    }
    Ok(out)
}

fn pad(out: &mut Vec<u8>) {
    while !out.len().is_multiple_of(4) {
        out.push(b'@');
    }
}

fn link(out: &mut [u8], at: usize, to: usize) {
    out[at..at + 4].copy_from_slice(&((to - at) as u32).to_le_bytes());
}

fn put_text(out: &mut Vec<u8>, t: &str) -> Result<usize, String> {
    pad(out);
    let at = out.len();
    out.extend_from_slice(&game_bytes(t)?);
    out.extend_from_slice(&[0, 0]);
    pad(out);
    Ok(at)
}

// ------------------------------------------------------------------------------------------------- the reader

const READER: u32 = 0x001C_0F54;
/// Up to the shared end of the function at 0x1C0FF0. r0 = window, r1 = line, r2 = flag to keep, r3 = the loaded file.
const CODE: &str = "\
ldr r3, [r3, #0x58]
ldr ip, [r3, #0x24]!
cmp ip, #0
beq 0x1c0f80
add r3, r3, ip
ldrb ip, [r0, #0x7c]
cmp ip, #7
bhs 0x1c0f90
rsb r1, r1, r1, lsl #3
add r1, r3, r1, lsl #3
b 0x1c0f84
bx lr
add r1, r1, ip, lsl #3
add r0, r0, #0x88
b 0x1c0ff0
sub ip, ip, #7
str r4, [sp, #-4]!
ldr r4, [r3, #-4]!
cmp r4, #0x1000000
ldrlo r4, [r3, r4]!
cmplo ip, r4
ldr r4, [sp], #4
bxhs lr
add r1, r1, ip, lsl #5
add r1, r1, ip, lsl #3
add r1, r1, ip
add r3, r3, #12
add r1, r3, r1, lsl #3
add r0, r0, #0x88
b 0x1c0ff0";

fn reader() -> Result<Vec<u8>, String> {
    crate::code_edit::assemble(CODE, READER, "arm")
}

fn code_range(len: usize) -> std::ops::Range<usize> {
    let at = (READER - crate::codebin::BASE) as usize;
    at..at + len
}

/// The game's own reader, to tell a game version it was changed in.
const ORIGINAL: [u32; 4] = [0xE593_3058, 0xE061_1181, 0xE5B3_C024, 0xE35C_0000];

/// Puts the reader for own sets in, or (`on` = false) the one of `base` back.
fn set_reader(code: &mut [u8], base: &[u8], on: bool) -> Result<(), String> {
    let new = reader()?;
    let r = code_range(new.len());
    let was = base.get(r.clone()).ok_or("the game's program is too short")?;
    if on && was.chunks(4).zip(ORIGINAL).any(|(b, w)| b != w.to_le_bytes()) {
        return Err("this version of the game reads shop lines in its own way, so own lines cannot be added to it".into());
    }
    let here = code.get_mut(r).ok_or("the game's program is too short")?;
    if here != was && here != &new[..] {
        return Err("the mod already changes the part of the program that shows shop lines".into());
    }
    here.copy_from_slice(if on { &new } else { was });
    Ok(())
}

/// The mod's bank of shop lines, or the game's.
pub fn bank(root: &Path, flat: bool) -> Result<Vec<u8>, String> {
    let (pack, member) = BANKS[usize::from(flat)];
    let file = [root.join("mod/romfs").join(pack), root.join("game_data/romfs").join(pack)].into_iter().find(|p| p.is_file()).ok_or_else(|| format!("{pack} is missing"))?;
    let p = Pack::parse(&std::fs::read(&file).map_err(|e| format!("{}: {e}", file.shown()))?)?;
    p.entries.iter().find(|e| e.name == member).map(|e| p.data(e).to_vec()).ok_or_else(|| format!("{pack} has no {member}"))
}

/// Writes the own sets into both banks of the mod and makes the game read them.
pub fn save(root: &Path, sets: &[Set]) -> Result<(), String> {
    // deleted ones at the end
    let sets = &sets[..sets.iter().rposition(|s| !s.name.is_empty()).map_or(0, |i| i + 1)];
    let mc = ModCode::new(root);
    mc.check_base(root)?;
    let mut code = mc.current(root)?;
    let was = code.clone();
    let base = std::fs::read(crate::codebin::version_code_path(root)).map_err(|e| e.to_string())?;
    set_reader(&mut code, &base, !sets.is_empty())?;
    let banks = [with_sets(&bank(root, false)?, sets)?, with_sets(&bank(root, true)?, sets)?];
    if code != was {
        let problems = crate::codebin::luma_check(root, &code)?;
        if !problems.is_empty() {
            return Err(format!("the changed program would crash a real 3DS: {}", problems.join("; ")));
        }
        mc.save(root, &code, mc.edits())?;
    }
    for ((pack, member), data) in BANKS.iter().zip(&banks) {
        crate::modfs::stage_member(root, pack, member, data, &root.join("mod"), None)?;
    }
    Ok(())
}

/// Three-way merge: the game's lines with `lines`, own sets each as a whole.
pub(crate) fn merge(was: &[u8], edit: &[u8], now: &[u8], lines: impl FnOnce(&[u8], &[u8], &[u8]) -> Result<Vec<u8>, String>) -> Result<Vec<u8>, String> {
    let (w, e, n) = (sets(was), sets(edit), sets(now));
    let out = lines(&with_sets(was, &[])?, &with_sets(edit, &[])?, &with_sets(now, &[])?)?;
    let mut all = Vec::new();
    for i in 0..e.len().max(n.len()) {
        let (w, e, n) = (w.get(i), e.get(i), n.get(i));
        // shops name a set by its place, so two different new ones cannot share one
        let one = if e == w || e == n { n } else if n == w { e } else { return Err("both have own shop lines".into()) };
        all.push(one.cloned().unwrap_or_default());
    }
    with_sets(&out, &all)
}

/// Is this place of the program the reader of shop lines?
pub fn in_reader(address: usize) -> bool {
    (READER as usize..0x001C_0FF0).contains(&address)
}

/// `built`, a bank made again from the game's, with the own sets the mod has.
pub fn keep(built: Vec<u8>, in_mod: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let own = in_mod.map(sets).unwrap_or_default();
    if own.is_empty() { Ok(built) } else { with_sets(&built, &own) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn retail() -> Option<Vec<u8>> {
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game_data/packs/ui/common_3d/shop_msg.bxon")).ok()
    }

    #[test]
    fn own_sets_come_back_and_leave_the_games_lines_alone() {
        let Some(d) = retail() else { return };
        assert!(is_bank(&d) && sets(&d).is_empty());
        let mut a = Set { name: "Grumpy".into(), lines: style_lines(&d, 0) };
        a.lines[2] = "*: Buy or leave!".into();
        let b = Set { name: "Kind".into(), lines: style_lines(&d, 3) };
        let one = with_sets(&d, std::slice::from_ref(&a)).unwrap();
        let two = with_sets(&one, &[a.clone(), b.clone()]).unwrap();
        assert_eq!(sets(&one), [a.clone()]);
        assert_eq!(sets(&two), [a.clone(), b]);
        assert_eq!(two[TABLE..d.len()], d[TABLE..]);
        assert_eq!(style_lines(&two, 5), style_lines(&d, 5));
        // no sets left: the game's file again
        assert_eq!(with_sets(&two, &[]).unwrap()[..d.len()], d[..]);
        assert_eq!(sets(&keep(d.clone(), Some(&two)).unwrap()), sets(&two));
        assert_eq!(keep(d.clone(), Some(&d)).unwrap(), d);
    }

    #[test]
    fn own_sets_go_along_to_another_version_of_the_game() {
        let Some(d) = retail() else { return };
        let mine = [Set { name: "Mine".into(), lines: style_lines(&d, 0) }];
        let theirs = [Set { name: "Theirs".into(), lines: style_lines(&d, 1) }];
        let (a, b) = (with_sets(&d, &mine).unwrap(), with_sets(&d, &theirs).unwrap());
        let go = |w: &[u8], e: &[u8], n: &[u8]| crate::merge::member("shop_msg.bxon", w, e, n, &mut Vec::new());
        assert_eq!(sets(&go(&d, &a, &d).unwrap()), mine);
        assert_eq!(sets(&go(&d, &d, &b).unwrap()), theirs);
        assert_eq!(go(&d, &a, &a).unwrap(), a);
        assert!(go(&d, &a, &b).is_err());
    }

    #[test]
    fn the_reader_fits_its_place_and_goes_back() {
        assert_eq!(reader().unwrap().len(), 30 * 4, "0x1C0F54..0x1C0FCC");
        let Ok(base) = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../original/exefs/code.decompressed.bin")) else { return };
        let mut c = base.clone();
        set_reader(&mut c, &base, true).unwrap();
        assert_ne!(c, base);
        set_reader(&mut c, &base, true).unwrap();
        set_reader(&mut c, &base, false).unwrap();
        assert_eq!(c, base);
    }
}
