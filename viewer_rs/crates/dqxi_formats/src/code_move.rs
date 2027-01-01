//! Two mods that put code of their own in the same place: the other mod's code moves somewhere else, and everything that
//! leads to it is pointed there. Room comes from functions that the game has twice. All but one of the copies become a
//! jump to the remaining one, and what is behind that jump is free.
//!
//! The code is followed instruction by instruction. Whatever cannot be followed for certain is refused.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use capstone::prelude::*;

use crate::mod_diff::Places;
use crate::program::{BASE, TEXT_END, word};

/// Luma writes here on a real console (see `luma_check`).
pub(crate) const LUMA: (u32, u32) = (TEXT_END, TEXT_END + crate::luma_check::PAYLOAD_RESERVE as u32);
/// A floating-point load reaches 1020 bytes.
const MOST: u32 = 1000;

/// Spare copy of a function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Spare {
    pub at: u32,
    pub size: u32,
    /// the copy that stays
    pub twin: u32,
}

/// What is known about the program of both mods, to move code of the other one.
#[derive(Clone, Debug, Default)]
pub(crate) struct Room {
    game: Vec<u8>,
    mine: Vec<u8>,
    theirs: Vec<u8>,
    /// first address, size, short instructions
    functions: Vec<(u32, u32, bool)>,
    /// (to, from), sorted: branches and addresses in the game
    refs: Vec<(u32, u32)>,
    /// biggest first
    spare: Vec<Spare>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Moved {
    /// the code at its new place, and the jumps to the copies that stay
    pub words: BTreeMap<u32, u32>,
    /// words of the other mod that lead to it: address -> what it has there, and what it has to be
    pub patches: BTreeMap<u32, (u32, u32)>,
    /// old address of each instruction -> new one
    pub places: BTreeMap<u32, u32>,
    pub used: Vec<Spare>,
}

/// Target of a branch in the same instruction set.
fn branch(at: u32, w: u32) -> Option<u32> {
    (w >> 28 != 0xF && (w >> 25) & 7 == 5).then(|| at.wrapping_add(8).wrapping_add(((w << 8) as i32 >> 6) as u32))
}

/// Target of a call that changes to short instructions.
fn exchange(at: u32, w: u32) -> Option<u32> {
    (w >> 25 == 0x7D).then(|| at.wrapping_add(8).wrapping_add(((w << 8) as i32 >> 6) as u32).wrapping_add((w >> 23) & 2))
}

pub(crate) fn jump(from: u32, to: u32, like: u32) -> u32 {
    (like & 0xFF00_0000) | (to.wrapping_sub(from).wrapping_sub(8) >> 2 & 0x00FF_FFFF)
}

const B: u32 = 0xEA00_0000;

/// A value that is loaded from beside the code: its address, and how many words it has.
fn literal(at: u32, w: u32) -> Option<(u32, u32)> {
    if w >> 28 == 0xF {
        return None;
    }
    let to = |by: u32| if w & (1 << 23) != 0 { at.wrapping_add(8).wrapping_add(by) } else { at.wrapping_add(8).wrapping_sub(by) };
    if w & 0x0F3F_0000 == 0x051F_0000 {
        return Some((to(w & 0xFFF), 1));
    }
    (w & 0x0F3F_0E00 == 0x0D1F_0A00).then(|| (to((w & 0xFF) * 4), if w & 0x100 != 0 { 2 } else { 1 }))
}

/// Anything else that works with an address near it.
fn near(at: u32, w: u32) -> Option<u32> {
    if let Some((to, _)) = literal(at, w) {
        return Some(to & !3);
    }
    if w >> 28 == 0xF {
        return None;
    }
    // add/sub rX, pc, #n
    if w & 0x0FFF_0000 == 0x028F_0000 || w & 0x0FFF_0000 == 0x024F_0000 {
        let n = (w & 0xFF).rotate_right((w >> 8 & 0xF) * 2);
        return Some(if w & 0x0080_0000 != 0 { at.wrapping_add(8).wrapping_add(n) } else { at.wrapping_add(8).wrapping_sub(n) } & !3);
    }
    // ldrh, ldrsb, ldrd ...
    if w & 0x0E5F_0090 == 0x005F_0090 || w & 0x0E5F_00D0 == 0x004F_00D0 {
        let n = (w >> 4 & 0xF0) | (w & 0xF);
        return Some(if w & 0x0080_0000 != 0 { at.wrapping_add(8).wrapping_add(n) } else { at.wrapping_add(8).wrapping_sub(n) } & !3);
    }
    None
}

/// A function without where it stands, to find it again elsewhere. `None`: it uses something beside itself.
fn shape(code: &[u8], at: u32, size: u32) -> Option<Vec<u32>> {
    let inside = |to: u32| (at..at + size).contains(&to);
    let mut out = Vec::with_capacity(size as usize / 2);
    for a in (at..at + size).step_by(4) {
        let w = word(code, a);
        if near(a, w).is_some_and(|to| !inside(to)) {
            return None;
        }
        match branch(a, w).or_else(|| exchange(a, w)) {
            Some(to) => out.extend([w & 0xFF00_0000, u32::from(inside(to)), if inside(to) { to - at } else { to }]),
            None => out.push(w),
        }
    }
    Some(out)
}

/// Places that Studio changes itself when there are new entries, or that Luma changes.
fn reserved() -> Vec<u32> {
    let mut out = crate::save_ext::places();
    out.extend(crate::table_extend::places());
    out.extend([0x0011_1AA0, 0x0012_0778, 0x0050_4DB4]);
    out.extend((0x001C_0F54..0x001C_0FF0).step_by(4));
    out
}

impl Room {
    pub fn new(places: &Places, game: &[u8], mine: &[u8], theirs: &[u8]) -> Room {
        let mut out = Room { game: game.to_vec(), mine: mine.to_vec(), theirs: theirs.to_vec(), functions: places.all().collect(), ..Default::default() };
        let end = TEXT_END.min(BASE + game.len() as u32 & !3);
        let mut refs: HashSet<(u32, u32)> = HashSet::new();
        for a in (BASE..BASE + game.len() as u32 & !3).step_by(4) {
            let w = word(game, a);
            let others = [word(mine, a), word(theirs, a)];
            for w in [Some(w), Some(others[0]).filter(|o| *o != w), Some(others[1]).filter(|o| *o != w)].into_iter().flatten() {
                let to = if a < crate::program::DATA_START { branch(a, w).or_else(|| exchange(a, w)).or_else(|| near(a, w)) } else { None };
                refs.extend(to.map(|t| (t & !3, a)));
                if (BASE..end).contains(&w) {
                    refs.insert((w & !3, a));
                }
            }
        }
        out.refs = refs.into_iter().collect();
        out.refs.sort_unstable();
        out.spare = out.find_spare(end);
        out
    }

    fn refs_to(&self, from: u32, to: u32) -> &[(u32, u32)] {
        let at = |x: u32| self.refs.partition_point(|r| r.0 < x);
        &self.refs[at(from)..at(to)]
    }

    fn find_spare(&self, end: u32) -> Vec<Spare> {
        let reserved = reserved();
        let mut same: HashMap<Vec<u32>, Vec<(u32, u32)>> = HashMap::new();
        for (i, &(at, size, thumb)) in self.functions.iter().enumerate() {
            let alone = self.functions.get(i + 1).is_none_or(|n| n.0 >= at + size) && self.functions[..i].last().is_none_or(|p| p.0 + p.1 <= at);
            if thumb || size < 64 || size % 4 != 0 || at % 4 != 0 || at + size > end || !alone {
                continue;
            }
            if let Some(s) = shape(&self.game, at, size) {
                same.entry(s).or_default().push((at, size));
            }
        }
        let mut out = Vec::new();
        for mut list in same.into_values().filter(|l| l.len() > 1) {
            list.sort_unstable();
            let bytes = |c: &[u8], at: u32, size: u32| c.get((at - BASE) as usize..(at - BASE + size) as usize).map(<[u8]>::to_vec);
            list.retain(|(at, size)| bytes(&self.game, *at, *size) == bytes(&self.mine, *at, *size) && bytes(&self.game, *at, *size) == bytes(&self.theirs, *at, *size));
            let Some(&(twin, _)) = list.first() else { continue };
            for &(at, size) in &list[1..] {
                let inside = self.refs_to(at + 4, at + size).iter().all(|(_, from)| (at..at + size).contains(from));
                if inside && !reserved.iter().any(|r| (at..at + size).contains(r)) {
                    out.push(Spare { at, size, twin });
                }
            }
        }
        out.sort_by_key(|s| (std::cmp::Reverse(s.size), s.at));
        out
    }

    /// The function that this address is in, or else what the other mod changed around it.
    pub fn region(&self, at: u32) -> (u32, u32) {
        let i = self.functions.partition_point(|f| f.0 <= at);
        if let Some(f) = self.functions[..i].last().filter(|f| at < f.0 + f.1) {
            return (f.0, f.0 + f.1);
        }
        let own = |a: u32| word(&self.game, a) != word(&self.theirs, a);
        let (mut from, mut to) = (at, at + 4);
        // a few words in between may be as they were
        while (1..=8).any(|k| own(from.wrapping_sub(4 * k))) && from > BASE + 32 {
            from -= 4;
        }
        while (0..8).any(|k| own(to + 4 * k)) {
            to += 4;
        }
        while !own(from) && from < at {
            from += 4;
        }
        (from, to)
    }

    /// Words that the other mod has changed.
    fn changed(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        let words = self.game.len().min(self.theirs.len()) as u32 / 4;
        (0..words).map(|i| BASE + 4 * i).filter_map(|a| Some((a, word(&self.theirs, a))).filter(|(_, w)| *w != word(&self.game, a)))
    }

    /// Moves the other mod's code out of these regions.
    pub fn take_out(&self, regions: &[(u32, u32)]) -> Result<Moved, String> {
        let mut walk = Walk { room: self, regions, ops: BTreeMap::new(), todo: VecDeque::new(), stay: BTreeSet::new() };
        let cs = Capstone::new().arm().mode(arch::arm::ArchMode::Arm).build().map_err(|e| e.to_string())?;
        for &(from, to) in regions {
            walk.beginning(from, to)?;
        }
        // how the rest of their mod gets there
        let mut leads: Vec<(u32, u32, Goal)> = Vec::new();
        for (a, w) in self.changed() {
            if walk.inside(a) {
                continue;
            }
            let goal = match branch(a, w).filter(|to| walk.inside(*to)) {
                Some(to) => walk.goal(to),
                None if walk.inside(w) => walk.pointer(w)?,
                None => continue,
            };
            if matches!(goal, Goal::Old(_)) {
                if word(&self.mine, a) == w {
                    return Err("both mods lead to their own code from the same place".into());
                }
                leads.push((a, w, goal));
            }
        }
        for f in self.functions.iter().filter(|f| f.2) {
            self.short_calls(*f, &walk)?;
        }
        while let Some(a) = walk.todo.pop_front() {
            walk.follow(a, &cs)?;
        }
        let mut out = self.lay_out(&walk.ops)?;
        for (a, w, goal) in leads {
            let to = out.address(&goal)?;
            out.patches.insert(a, (w, if branch(a, w).is_some_and(|t| walk.inside(t)) { jump(a, to, w) } else { to }));
        }
        Ok(out)
    }

    /// Short instructions that the other mod wrote cannot be pointed somewhere else here.
    fn short_calls(&self, (at, size, _): (u32, u32, bool), walk: &Walk) -> Result<(), String> {
        let range = (at - BASE) as usize..((at - BASE + size) as usize).min(self.game.len()).min(self.theirs.len());
        if self.game.get(range.clone()) == self.theirs.get(range) {
            return Ok(());
        }
        let half = |a: u32| word(&self.theirs, a & !3) >> (8 * (a & 2)) & 0xFFFF;
        for a in (at..at + size).step_by(2) {
            let (h, l) = (half(a), half(a + 2));
            if h >> 11 == 0x1E && l >> 13 == 7 {
                let by = ((h & 0x7FF) << 21) as i32 >> 9;
                let to = a.wrapping_add(4).wrapping_add(by as u32).wrapping_add((l & 0x7FF) << 1);
                if walk.inside(to & !3) {
                    return Err("short (Thumb) instructions lead to their code".into());
                }
            }
        }
        Ok(())
    }

    fn lay_out(&self, ops: &BTreeMap<u32, Op>) -> Result<Moved, String> {
        struct Piece {
            at: Spare,
            code: Vec<(Option<u32>, Kind)>,
            values: Vec<Vec<Goal>>,
        }
        impl Piece {
            fn words(&self) -> u32 {
                (self.code.len() + self.values.iter().map(Vec::len).sum::<usize>()) as u32
            }
        }
        let free = |s: &Spare| (s.size - 4).min(MOST) / 4;
        // nothing that leads anywhere, and nothing that stays, is overwritten
        let mut spare: VecDeque<Spare> = self.spare.iter().copied().collect();
        let mut pieces: Vec<Piece> = Vec::new();
        let full = "there is not enough free space in the game's code";
        let mut falls = false;
        for (&a, op) in ops {
            let mut add = vec![(Some(a), op.kind.clone())];
            if op.falls && !ops.contains_key(&(a + 4)) {
                add.push((None, Kind::Jump(B, Goal::Fixed(a + 4))));
            }
            let goes_on = op.falls && add.len() == 1;
            let value = if let Kind::Load(_, v, _) = &op.kind { Some(v) } else { None };
            let need = |p: &Piece| {
                let v = value.filter(|v| !p.values.contains(v)).map_or(0, Vec::len);
                p.words() + (add.len() + v + usize::from(goes_on)) as u32
            };
            if pieces.last().is_none_or(|p| need(p) > free(&p.at)) {
                if falls && let Some(p) = pieces.last_mut() {
                    p.code.push((None, Kind::Jump(B, Goal::Old(a))));
                }
                let next = Piece { at: spare.pop_front().ok_or(full)?, code: Vec::new(), values: Vec::new() };
                if need(&next) > free(&next.at) {
                    return Err(full.into());
                }
                pieces.push(next);
            }
            let p = pieces.last_mut().ok_or(full)?;
            if let Some(v) = value.filter(|v| !p.values.contains(v)) {
                p.values.push(v.clone());
            }
            p.code.extend(add);
            falls = goes_on;
        }
        // the last piece is small: the big places stay free for another mod
        if let Some(p) = pieces.last_mut()
            && let Some(s) = spare.iter().rev().find(|s| free(s) >= p.words())
        {
            p.at = *s;
        }
        let mut out = Moved::default();
        for p in &pieces {
            out.used.push(p.at);
            out.words.insert(p.at.at, jump(p.at.at, p.at.twin, B));
            for (i, (old, _)) in p.code.iter().enumerate() {
                if let Some(old) = old {
                    out.places.insert(*old, p.at.at + 4 + 4 * i as u32);
                }
            }
        }
        for p in &pieces {
            let mut at = p.at.at + 4 + 4 * p.code.len() as u32;
            let mut stand = Vec::new();
            for v in &p.values {
                stand.push(at);
                for g in v {
                    let w = out.address(g)?;
                    out.words.insert(at, w);
                    at += 4;
                }
            }
            for (i, (_, kind)) in p.code.iter().enumerate() {
                let here = p.at.at + 4 + 4 * i as u32;
                let w = match kind {
                    Kind::Plain(w) => *w,
                    Kind::Jump(w, g) => jump(here, out.address(g)?, *w),
                    Kind::Exchange(to) => 0xFA00_0000 | (to & 2) << 23 | (to.wrapping_sub(here).wrapping_sub(8) >> 2 & 0x00FF_FFFF),
                    Kind::Load(w, v, byte) => {
                        let to = p.values.iter().position(|x| x == v).map(|k| stand[k]).ok_or("a value is missing")?;
                        let by = to + byte - here - 8;
                        // the floating-point ones count in words
                        if w & 0x0C00_0000 == 0x0C00_0000 { (w & !0x0080_00FF) | 1 << 23 | by >> 2 } else { (w & !0x0080_0FFF) | 1 << 23 | by }
                    }
                };
                out.words.insert(here, w);
            }
        }
        Ok(out)
    }
}

impl Moved {
    fn address(&self, g: &Goal) -> Result<u32, String> {
        match g {
            Goal::Fixed(a) => Ok(*a),
            Goal::Old(a) => self.places.get(a).copied().ok_or_else(|| format!("their code at 0x{a:08X} was not found")),
        }
    }
}

/// An address that stays as it is (or any other number), or one in the code that moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Goal {
    Fixed(u32),
    Old(u32),
}

#[derive(Clone, Debug)]
enum Kind {
    Plain(u32),
    Jump(u32, Goal),
    /// a call of short instructions
    Exchange(u32),
    /// the instruction, the value, and which byte of it
    Load(u32, Vec<Goal>, u32),
}

struct Op {
    kind: Kind,
    /// the next instruction can follow
    falls: bool,
}

struct Walk<'a> {
    room: &'a Room,
    regions: &'a [(u32, u32)],
    ops: BTreeMap<u32, Op>,
    todo: VecDeque<u32>,
    /// beginnings of functions where the other mod only jumps to another copy of the same function
    stay: BTreeSet<u32>,
}

impl Walk<'_> {
    fn inside(&self, a: u32) -> bool {
        self.regions.iter().any(|(from, to)| (*from..*to).contains(&a))
    }

    fn goal(&mut self, to: u32) -> Goal {
        if !self.inside(to) || self.stay.contains(&to) {
            return Goal::Fixed(to);
        }
        self.todo.push_back(to);
        Goal::Old(to)
    }

    /// An address of their code as a value. It has to be the beginning of a function: a table could not be followed.
    fn pointer(&mut self, to: u32) -> Result<Goal, String> {
        let w = word(&self.room.theirs, to & !3);
        let begins = w & 0xFFFF_0000 == 0xE92D_0000 && w & (1 << 14) != 0 || w == 0xE52D_E004;
        if to % 4 != 0 || !begins && !self.stay.contains(&to) {
            return Err(format!("their code uses the address 0x{to:08X} in a way that Studio cannot follow"));
        }
        Ok(self.goal(to))
    }

    /// Who uses the function of the game has to get it also when this mod's code is what is there.
    fn beginning(&mut self, from: u32, to: u32) -> Result<(), String> {
        let r = self.room;
        let w = word(&r.theirs, from);
        if let Some(t) = branch(from, w).filter(|t| w >> 24 == 0xEA && !self.inside(*t))
            && shape(&r.game, from, to - from).is_some_and(|s| Some(s) == shape(&r.game, t, to - from))
        {
            self.stay.insert(from);
            return Ok(());
        }
        let same = |a: u32| word(&r.game, a) == word(&r.theirs, a);
        if r.refs_to(from, from + 4).iter().any(|(_, a)| !(from..to).contains(a) && same(*a)) {
            return Err("the game still uses this function, and their mod makes another one of it".into());
        }
        Ok(())
    }

    fn follow(&mut self, a: u32, cs: &Capstone) -> Result<(), String> {
        if self.ops.contains_key(&a) {
            return Ok(());
        }
        let no = |why: &str| Err(format!("their code at 0x{a:08X} {why}"));
        let code = &self.room.theirs;
        let w = word(code, a);
        let always = w >> 28 == 0xE;
        let (mut falls, kind);
        if let Some(to) = branch(a, w) {
            kind = Kind::Jump(w, self.goal(to));
            falls = !always || w & (1 << 24) != 0;
        } else if let Some(to) = exchange(a, w) {
            if self.inside(to & !3) {
                return no("calls short (Thumb) instructions that would have to move");
            }
            kind = Kind::Exchange(to);
            falls = true;
        } else {
            let list = cs.disasm_count(&w.to_le_bytes(), a as u64, 1).map_err(|e| e.to_string())?;
            let Some(i) = list.iter().next() else { return no("is no instruction that Studio knows") };
            let (name, text) = (i.mnemonic().unwrap_or(""), i.op_str().unwrap_or(""));
            let uses = text.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| *t == "pc").count();
            // pop {.., pc} / ldr pc, [..] / mov pc, lr
            let leaves = name.starts_with("bx") || uses == 1 && (text.starts_with("pc, ") && !name.starts_with("cmp") || text.ends_with("pc}") && (name.starts_with("pop") || name.starts_with("ldm")));
            falls = !(leaves && always);
            if let Some((from, n)) = literal(a, w) {
                let base = from & !3;
                let mut v = Vec::new();
                for k in 0..n {
                    let x = word(code, base + 4 * k);
                    v.push(if n == 1 && self.inside(x) { self.pointer(x)? } else { Goal::Fixed(x) });
                }
                if w & 0x0C00_0000 == 0x0400_0000 && w >> 12 & 0xF == 15 {
                    falls = !always;
                }
                kind = Kind::Load(w, v, from & 3);
            } else if uses > usize::from(leaves) {
                return no("depends on where it stands");
            } else {
                kind = Kind::Plain(w);
            }
        }
        if falls && self.inside(a + 4) {
            self.todo.push_back(a + 4);
        }
        self.ops.insert(a, Op { kind, falls });
        Ok(())
    }
}

/// Goes through the code before and after the move side by side: every step has to be the same one. For tests.
#[doc(hidden)]
pub fn same_program(was: &[u8], now: &[u8], pairs: &[(u32, u32)], places: &BTreeMap<u32, u32>) -> Result<usize, String> {
    let to_new = |a: u32| places.get(&a).copied().unwrap_or(a);
    let skip = |mut a: u32| {
        // jumps between the pieces
        while word(now, a) >> 24 == 0xEA && !places.values().any(|p| *p == a) {
            a = branch(a, word(now, a)).unwrap_or(a);
        }
        a
    };
    let mut todo: Vec<(u32, u32)> = pairs.to_vec();
    let mut seen = BTreeSet::new();
    while let Some((a, b)) = todo.pop() {
        let b = if places.contains_key(&a) { skip(b) } else { b };
        if to_new(a) != b {
            return Err(format!("{a:08X} is at {b:08X} and should be at {:08X}", to_new(a)));
        }
        if !places.contains_key(&a) || !seen.insert(a) {
            continue;
        }
        let (x, y) = (word(was, a), word(now, b));
        if let Some(t) = branch(a, x) {
            let u = branch(b, y).filter(|_| x >> 24 == y >> 24).ok_or_else(|| format!("{a:08X}: no branch at {b:08X}"))?;
            todo.push((t, u));
            if x >> 24 != 0xEA {
                todo.push((a + 4, b + 4));
            }
            continue;
        }
        if exchange(a, x) != exchange(b, y) {
            return Err(format!("{a:08X}: another call"));
        }
        if let Some((t, n)) = literal(a, x) {
            let (u, m) = literal(b, y).ok_or_else(|| format!("{a:08X}: no value at {b:08X}"))?;
            let same = (0..n).all(|k| to_new(word(was, (t & !3) + 4 * k)) == word(now, (u & !3) + 4 * k));
            if n != m || t & 3 != u & 3 || !same || (x ^ y) & 0xFF7F_F000 != 0 {
                return Err(format!("{a:08X}: another value"));
            }
        } else if exchange(a, x).is_none() && x != y {
            return Err(format!("{a:08X}: {x:08X} became {y:08X}"));
        }
        let ends = x & 0xFFFF_FFF0 == 0xE12F_FF10 || x & 0xFE10_8000 == 0xE810_8000 || x & 0xFC10_F000 == 0xE410_F000 || x & 0xFFFF_FFF0 == 0xE1A0_F000;
        if !ends {
            todo.push((a + 4, b + 4));
        }
    }
    Ok(seen.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real mods: DQXI_MOVE="<copy of a project>|<other mod>[|<where to write the merged code.bin>]"
    #[test]
    #[ignore]
    fn real() {
        let v = std::env::var("DQXI_MOVE").unwrap();
        let v: Vec<&str> = v.split('|').collect();
        let root = std::path::Path::new(v[0]);
        let plan = crate::edits::plan(root, std::path::Path::new(v[1])).unwrap();
        println!("whose: {:?}, open {}, broken {:?}", plan.whose_code(), plan.open(), plan.broken_jumps());
        let now = plan.merged_code(root).unwrap();
        let (theirs, mine) = (plan.their_code(root).unwrap(), std::fs::read(root.join("mod/code/code.bin")).unwrap());
        let game = std::fs::read(crate::edits::game_path(root, crate::edits::CODE)).unwrap();
        let regions: Vec<(u32, u32)> = plan.hunks.iter().filter(|h| h.moves()).filter_map(|h| h.region).collect();
        let room = Room::new(&Places::load(root), &game, &mine, &theirs);
        let m = room.take_out(&regions).unwrap();
        println!("regions {regions:08X?}, used {:08X?}, {} instructions, {} of {} copies", m.used, m.places.len(), m.used.len(), room.spare.len());
        let mut pairs: Vec<(u32, u32)> = Vec::new();
        for (a, (was, w)) in &m.patches {
            assert_eq!((word(&theirs, *a), word(&now, *a)), (*was, *w));
            pairs.push(match (branch(*a, *was), branch(*a, *w)) {
                (Some(x), Some(y)) => (x, y),
                _ => (*was, *w),
            });
        }
        println!("{} places lead to it; {} steps are the same", pairs.len(), same_program(&theirs, &now, &pairs, &m.places).unwrap());
        // everything else is what one of the two has
        let spare = |a: u32| m.used.iter().any(|s| (s.at..s.at + s.size).contains(&a));
        for a in (BASE..BASE + game.len() as u32 & !3).step_by(4) {
            let (g, x, y, n) = (word(&game, a), word(&mine, a), word(&theirs, a), word(&now, a));
            let moved = regions.iter().any(|(f, t)| (*f..*t).contains(&a));
            let want = if moved || x != g { x } else { y };
            assert!(spare(a) || m.patches.contains_key(&a) || n == want, "{a:08X}: {n:08X}, not {want:08X}");
        }
        if let Some(out) = v.get(2) {
            std::fs::write(out, &now).unwrap();
        }
    }
}
