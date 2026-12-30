//! Functions and calls, read straight from the machine code.

use std::collections::{BTreeMap, HashMap, HashSet};

pub const BASE: u32 = 0x0010_0000;
/// Where the game's code ends; what mods add stands behind it, before `DATA_START`.
pub const TEXT_END: u32 = 0x0072_403c;
pub const DATA_START: u32 = 0x0072_5000;

/// What a function nobody has named is called.
pub fn no_name(at: u32) -> String {
    format!("func_{at:08X}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Func {
    pub address: u32,
    pub size: u32,
    pub thumb: bool,
}

impl Func {
    pub fn end(&self) -> u32 {
        self.address + self.size
    }
}

/// A call, or a jump to the start of another function (which is a call at the end of a function).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Call {
    /// index of the calling function
    pub from: u32,
    pub at: u32,
    pub to: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Call,
    /// a jump that is always taken
    Jump,
    /// a jump that depends on something
    Maybe,
}

struct Branch {
    at: u32,
    to: u32,
    thumb: bool,
    kind: Kind,
}

fn half(code: &[u8], at: u32) -> u32 {
    let i = at.wrapping_sub(BASE) as usize;
    code.get(i..i + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as u32)
}

pub fn word(code: &[u8], at: u32) -> u32 {
    let i = at.wrapping_sub(BASE) as usize;
    code.get(i..i + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn branches(code: &[u8], f: &Func, mut each: impl FnMut(Branch)) {
    let signed = |v: u32, bits: u32| ((v << (32 - bits)) as i32) >> (32 - bits);
    let end = f.end().min(BASE + code.len() as u32);
    let mut q = f.address;
    if f.thumb {
        while q + 2 <= end {
            let (a, b) = (half(code, q), half(code, q + 2));
            if a >> 11 == 0x1e && b >> 11 & 0x1d == 0x1d {
                let to = (q + 4).wrapping_add((signed(a & 0x7ff, 11) << 12) as u32).wrapping_add((b & 0x7ff) << 1);
                let stays = b >> 11 == 0x1f;
                each(Branch { at: q, to: if stays { to } else { to & !3 }, thumb: stays, kind: Kind::Call });
                q += 4;
                continue;
            }
            if a >> 11 == 0x1c {
                each(Branch { at: q, to: (q + 4).wrapping_add((signed(a & 0x7ff, 11) << 1) as u32), thumb: true, kind: Kind::Jump });
            } else if a >> 12 == 0xd && a >> 8 & 15 < 14 {
                each(Branch { at: q, to: (q + 4).wrapping_add((signed(a & 0xff, 8) << 1) as u32), thumb: true, kind: Kind::Maybe });
            }
            q += 2;
        }
        return;
    }
    while q + 4 <= end {
        let w = word(code, q);
        let to = (q + 8).wrapping_add((signed(w & 0xff_ffff, 24) << 2) as u32);
        match (w >> 28, w >> 24 & 15) {
            (15, 10 | 11) => each(Branch { at: q, to: to + (w >> 23 & 2), thumb: true, kind: Kind::Call }),
            (15, _) => {}
            (_, 11) => each(Branch { at: q, to, thumb: false, kind: Kind::Call }),
            (14, 10) => each(Branch { at: q, to, thumb: false, kind: Kind::Jump }),
            (_, 10) => each(Branch { at: q, to, thumb: false, kind: Kind::Maybe }),
            _ => {}
        }
        q += 4;
    }
}

/// Was the stack put back right before this place, or never used by the function? Then a jump leaves it for good.
fn leaves(code: &[u8], f: &Func, at: u32) -> bool {
    if f.thumb {
        return false;
    }
    let words = |from: u32, to: u32| (from..to).step_by(4).map(|a| word(code, a));
    let restores = |w: u32| w & 0x0fff_0000 == 0x08bd_0000 || w & 0x0fff_0fff == 0x049d_0004;
    let saves = |w: u32| w & 0x0fff_0000 == 0x092d_0000 || w & 0x0fff_0fff == 0x052d_0004;
    words(at.saturating_sub(12).max(f.address), at).any(restores) || !words(f.address, at).any(saves)
}

/// The functions with sizes that end where the next one starts. `known`: sorted by address.
fn cut(known: &mut [Func], text_end: u32) {
    for i in 0..known.len() {
        let next = known.get(i + 1).map_or(text_end.max(known[i].address), |n| n.address);
        let size = next - known[i].address;
        known[i].size = if known[i].size == 0 { size } else { known[i].size.min(size) };
    }
}

/// `list` with the functions it misses: places that are called, or jumped to at the end of a function, although
/// none starts there. The list had them as a part of the function before. The new ones are the second result.
pub fn complete(code: &[u8], list: &[Func], text_end: u32) -> (Vec<Func>, Vec<u32>) {
    let mut all: BTreeMap<u32, Func> = list.iter().filter(|f| f.address >= BASE && f.address < text_end).map(|f| (f.address, *f)).collect();
    let mut found = Vec::new();
    // a new function can be the end of one the list has too long: look again with the right sizes
    for _ in 0..4 {
        let mut funcs: Vec<Func> = all.values().copied().collect();
        cut(&mut funcs, text_end);
        let mut called: HashMap<(u32, bool), (u32, u32)> = HashMap::new();
        for f in &funcs {
            branches(code, f, |b| {
                if b.to < BASE || b.to >= text_end || all.contains_key(&b.to) || (b.to >= f.address && b.to < f.end() && b.kind != Kind::Call) {
                    return;
                }
                let sure = match b.kind {
                    Kind::Call => f.thumb || word(code, b.at) >> 28 >= 14,
                    Kind::Jump => leaves(code, f, b.at),
                    Kind::Maybe => return,
                };
                let c = called.entry((b.to, b.thumb)).or_default();
                c.0 += 1;
                c.1 += u32::from(sure);
            });
        }
        let mut new: Vec<(u32, bool, u32)> = called.into_iter().filter(|(_, (n, sure))| *sure > 0 && *n > 0).map(|((at, t), (n, _))| (at, t, n)).collect();
        // data that looks like a call has one "caller" and points at something that is no instruction
        new.retain(|(at, thumb, n)| {
            let first = if *thumb { half(code, *at) } else { word(code, *at) };
            let sane = if *thumb { first != 0 && first != 0xffff } else { at % 4 == 0 && first != 0 && (first >> 28 != 15 || first >> 25 == 0x7d) };
            let i = funcs.partition_point(|f| f.address <= *at);
            // the other kind of code in the middle of a function is a misread value
            let fits = i == 0 || funcs[i - 1].thumb == *thumb || *at >= funcs[i - 1].end();
            sane && (fits || *n > 2)
        });
        new.sort_unstable();
        if new.is_empty() {
            break;
        }
        for (at, thumb, _) in new {
            let end = funcs[..funcs.partition_point(|f| f.address <= at)].last().map_or(0, Func::end);
            let size = end.saturating_sub(at);
            if all.insert(at, Func { address: at, size, thumb }).is_none() {
                found.push(at);
            }
        }
    }
    let mut funcs: Vec<Func> = all.into_values().collect();
    cut(&mut funcs, text_end);
    found.sort_unstable();
    (funcs, found)
}

/// Every call from one function to another (or to itself).
pub fn calls(code: &[u8], funcs: &[Func]) -> Vec<Call> {
    let starts: HashSet<u32> = funcs.iter().map(|f| f.address).collect();
    let mut out = Vec::new();
    for (i, f) in funcs.iter().enumerate() {
        branches(code, f, |b| {
            if starts.contains(&b.to) && (b.kind == Kind::Call || b.to != f.address) {
                out.push(Call { from: i as u32, at: b.at, to: b.to });
            }
        });
    }
    out
}

/// Changes when the C of this function may change: its bytes, and those of code it goes on in that belongs to others.
pub fn key(code: &[u8], funcs: &[Func], index: usize, version: u64) -> i64 {
    let f = &funcs[index];
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ version;
    let mut eat = |v: u32| h = (h ^ v as u64).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(5);
    let range = |f: &Func, eat: &mut dyn FnMut(u32)| (f.address..f.end()).step_by(2).for_each(|a| eat(half(code, a)));
    eat(f.address);
    eat(f.size ^ (f.thumb as u32) << 31);
    range(f, &mut eat);
    let mut others = Vec::new();
    branches(code, f, |b| {
        if b.kind != Kind::Call && !(b.to >= f.address && b.to < f.end()) {
            let i = funcs.partition_point(|g| g.address <= b.to);
            if i > 0 && funcs[i - 1].address != b.to && !others.contains(&(i - 1)) {
                others.push(i - 1);
            }
        }
    });
    others.iter().for_each(|i| range(&funcs[*i], &mut eat));
    h as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn a_called_place_in_a_function_is_a_function() {
        // f: push, bl +0x10 (g), pop | h: mov, bx lr | g: mov, bx lr -- the list has h and g as one
        let c = code(&[0xe92d4010, 0xeb000002, 0xe8bd8010, 0xe1a00000, 0xe12fff1e, 0xe3a00001, 0xe12fff1e]);
        let list = [Func { address: BASE, size: 12, thumb: false }, Func { address: BASE + 12, size: 16, thumb: false }];
        let (all, found) = complete(&c, &list, BASE + 28);
        assert_eq!(found, [BASE + 20]);
        assert_eq!(all[1].size, 8, "the one before ends there");
        assert_eq!(calls(&c, &all), [Call { from: 0, at: BASE + 4, to: BASE + 20 }]);
    }

    #[test]
    fn a_jump_inside_a_function_is_not_a_call() {
        let c = code(&[0xe92d4010, 0x0a000000, 0xe1a00000, 0xe1a00000, 0xe8bd8010]);
        let list = [Func { address: BASE, size: 20, thumb: false }];
        let (all, found) = complete(&c, &list, BASE + 20);
        assert!(found.is_empty() && calls(&c, &all).is_empty());
    }

    #[test]
    fn keys_follow_the_bytes() {
        let mut c = code(&[0xe3a00001, 0xe12fff1e, 0xe3a00002, 0xe12fff1e]);
        let f = [Func { address: BASE, size: 8, thumb: false }, Func { address: BASE + 8, size: 8, thumb: false }];
        let (a, b) = (key(&c, &f, 0, 1), key(&c, &f, 1, 1));
        c[8] = 7;
        assert_eq!(key(&c, &f, 0, 1), a);
        assert_ne!(key(&c, &f, 1, 1), b);
        assert_ne!(key(&c, &f, 0, 2), a);
    }
}
