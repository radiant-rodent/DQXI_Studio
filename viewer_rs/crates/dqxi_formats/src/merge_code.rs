//! What a mod uses the game's space for. Mods often put code of their own where the game had a function they do not
//! need, and jump there from somewhere else. The game's name of that function says nothing about it then, so the code is
//! called after the place that uses it.

use std::collections::{BTreeMap, BTreeSet};

use crate::edits::Loaded;
use crate::game_version as gv;
use crate::merge_lines::Hunk;
use crate::mod_diff::Places;
use crate::program::{no_name, word};

/// The code that one mod brought along.
#[derive(Clone, Debug, Default)]
pub struct OwnCode {
    /// where it is entered -> the game's function that leads there, and what the code is called
    pub entries: BTreeMap<u32, (String, String)>,
    /// functions of the game that are not there any more: first address, size, name
    pub replaced: Vec<(u32, u32, String)>,
    /// every branch into that code: from, to, and the function it is in
    pub(crate) jumps: Vec<(u32, u32, String)>,
    who: &'static str,
}

/// Where a branch at `at` goes, and whether it comes back.
fn branch(at: u32, insn: u32) -> Option<(u32, bool)> {
    if insn >> 28 == 0xF || (insn >> 25) & 7 != 5 {
        return None;
    }
    let by = ((insn << 8) as i32 >> 6) as u32;
    Some((at.wrapping_add(8).wrapping_add(by), insn & (1 << 24) != 0))
}

/// Whether a changed function is another one now: it begins differently, and most of what was touched is one piece.
pub fn is_replaced(game: &[u8], now: &[u8], address: u32, size: u32) -> bool {
    let words = (size / 4).max(1);
    let other = |i: u32| word(game, address + 4 * i) != word(now, address + 4 * i);
    let changed = (0..words).filter(|i| other(*i)).count() as u32;
    let first = (0..words).take_while(|i| other(*i)).count() as u32;
    words >= 4 && changed >= 4 && (first >= 4 || changed * 10 >= words * 6)
}

impl OwnCode {
    pub(crate) fn find(who: &'static str, places: &Places, game: &[u8], now: &[u8], edits: Option<&Loaded>) -> OwnCode {
        let mut out = OwnCode { who, ..Default::default() };
        let changed: BTreeSet<u32> = edits.iter().flat_map(|l| &l.record.edits).filter_map(|e| e.range()).flat_map(|r| (r.start & !3..r.end).step_by(4)).map(|at| gv::BASE + at as u32).collect();
        let mut own: BTreeSet<usize> = BTreeSet::new();
        for f in changed.iter().filter_map(|a| places.at(*a)).collect::<BTreeSet<_>>() {
            let (at, size) = places.place(f);
            if is_replaced(game, now, at, size) {
                own.insert(f);
                out.replaced.push((at, size, places.name(f).to_string()));
            }
        }
        // the code of the mod itself, and the function it is in
        let mine = |a: u32| match places.at(a) {
            Some(f) => own.contains(&f).then_some(Some(f)),
            None => changed.contains(&a).then_some(None),
        };
        let jumps: Vec<(u32, u32, bool)> = changed.iter().filter_map(|a| branch(*a, word(now, *a)).map(|(to, back)| (*a, to, back))).filter(|(_, to, _)| to % 4 == 0 && mine(*to).is_some()).collect();
        out.jumps = jumps.iter().map(|(from, to, _)| (*from, *to, places.at(*from).map_or_else(|| no_name(*from), |f| places.name(f).to_string()))).collect();
        let mut used: BTreeMap<String, usize> = BTreeMap::new();
        let mut add = |out: &mut OwnCode, to: u32, user: &str| {
            if out.entries.contains_key(&to) {
                return;
            }
            let n = used.entry(user.to_string()).and_modify(|n| *n += 1).or_insert(1);
            let more = if *n > 1 { format!("_{n}") } else { String::new() };
            out.entries.insert(to, (user.to_string(), format!("{who}_{user}{more}")));
        };
        for (from, to, _) in jumps.iter().filter(|(from, ..)| mine(*from).is_none()) {
            let user = places.at(*from).map_or_else(|| no_name(*from), |f| places.name(f).to_string());
            add(&mut out, *to, &user);
        }
        // and what that code uses in turn
        loop {
            let before = out.entries.len();
            for (from, to, back) in jumps.iter().filter(|(from, ..)| mine(*from).is_some()) {
                let same = mine(*from) == mine(*to);
                if same && !back {
                    continue;
                }
                if let Some(user) = out.around(*from, places).map(|(u, _)| u.clone()) {
                    add(&mut out, *to, &user);
                }
            }
            if out.entries.len() == before {
                break;
            }
        }
        out
    }

    /// The same after the code in these regions has moved.
    pub(crate) fn moved(&self, places: &BTreeMap<u32, u32>, regions: &[(u32, u32)]) -> OwnCode {
        let gone = |a: u32| regions.iter().any(|(from, to)| (*from..*to).contains(&a));
        let entries = self.entries.iter().filter_map(|(a, e)| if gone(*a) { Some((*places.get(a)?, e.clone())) } else { Some((*a, e.clone())) }).collect();
        OwnCode { entries, replaced: self.replaced.iter().filter(|(a, ..)| !gone(*a)).cloned().collect(), jumps: Vec::new(), who: self.who }
    }

    /// The entry before this address, in the same function of the game.
    fn around(&self, at: u32, places: &Places) -> Option<&(String, String)> {
        let (a, e) = self.entries.range(..=at).next_back()?;
        (places.at(*a) == places.at(at)).then_some(e)
    }

    /// A function of the game in whose place the mod has something else.
    pub fn replaces(&self, at: u32) -> Option<&str> {
        self.replaced.iter().find(|(a, size, _)| (*a..*a + *size).contains(&at)).map(|r| r.2.as_str())
    }

    /// Entries between these addresses: what uses them.
    fn users(&self, from: u32, to: u32) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (_, (user, _)) in self.entries.range(from..to) {
            if !out.contains(user) {
                out.push(user.clone());
            }
        }
        out
    }

    /// What the code at this address is called: where it is entered, or where a function of the game was.
    pub fn label(&self, at: u32) -> Option<String> {
        if let Some((_, l)) = self.entries.get(&at) {
            return Some(l.clone());
        }
        self.replaced.iter().any(|(a, ..)| *a == at).then(|| format!("{}_{at:08X}", self.who))
    }

    /// An instruction with the right name behind a branch.
    pub(crate) fn named(&self, text: &str) -> String {
        let to = || {
            let (insn, _) = text.split_once("  ; ").unwrap_or((text, ""));
            let (op, to) = insn.split_once(' ')?;
            let to = u32::from_str_radix(to.trim().strip_prefix("#0x").filter(|_| op.starts_with('b'))?, 16).ok()?;
            Some((insn, to))
        };
        let Some((insn, to)) = to() else { return text.to_string() };
        match self.label(to) {
            Some(l) => format!("{insn}  ; {l}"),
            // "in X" would name a function that is not there
            None if self.replaces(to).is_some() => insn.to_string(),
            None => text.to_string(),
        }
    }

    /// C with the names of this mod's code instead of those of the functions that were there.
    pub fn in_text(&self, text: &str) -> String {
        let mut names: BTreeMap<String, String> = self.entries.iter().map(|(at, (_, l))| (no_name(*at), l.clone())).collect();
        for (at, _, name) in &self.replaced {
            if let Some(l) = self.label(*at) {
                names.insert(name.clone(), l.clone());
                names.insert(no_name(*at), l);
            }
        }
        if names.is_empty() {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while !rest.is_empty() {
            let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
            let n = rest.find(|c| !part(c)).unwrap_or(rest.len());
            if n > 0 {
                out += names.get(&rest[..n]).map_or(&rest[..n], String::as_str);
                rest = &rest[n..];
            }
            let n = rest.find(part).unwrap_or(rest.len());
            out += &rest[..n];
            rest = &rest[n..];
        }
        out
    }

    /// Says what this function is for each mod. `side`: 0 for mine.
    pub(crate) fn tell(&self, h: &mut Hunk, side: usize) {
        let Some(at) = h.lines.iter().find_map(|l| l.address) else { return };
        let end = h.lines.iter().rev().find_map(|l| l.address).map_or(at, |a| a + 4);
        let place = self.replaced.iter().find(|(a, size, _)| (*a..*a + *size).contains(&at));
        let (from, to) = place.map_or((at, end), |(a, size, _)| (*a, *a + *size));
        h.own[side] = place.is_some();
        h.used_by[side] = self.users(from, to);
        for l in &mut h.lines {
            let t = if side == 0 { &mut l.mine } else { &mut l.theirs };
            if let Some(t) = t {
                *t = self.named(t);
            }
            let to = t.as_ref().and_then(|t| t.split_once("  ; ")).map(|(_, n)| n);
            h.jumps[side] |= place.is_none() && to.is_some_and(|n| n.starts_with(self.who));
        }
    }
}

/// A function that a mod changes, or code of its own, for a list of what the mod does.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodePart {
    /// where to look at it
    pub at: u32,
    /// the game's name of the function that is or was here; empty outside of all functions
    pub name: String,
    /// what that function does, if somebody has written it down
    pub about: String,
    /// changed instructions, and how many the function has
    pub changed: usize,
    pub size: usize,
    /// the mod put code of its own here, and the game's function is gone
    pub own: bool,
    /// the functions of the game that lead to that code
    pub used_by: Vec<String>,
    /// this function leads to code of the mod's own
    pub leads: bool,
    /// edits of the record that are in it
    pub edits: Vec<usize>,
}

/// What the edits of the game's code are about, in the order of their places.
pub fn parts(root: &std::path::Path, code: &Loaded) -> Result<Vec<CodePart>, String> {
    let places = Places::load(root);
    let game = std::fs::read(crate::edits::game_path(root, crate::edits::CODE)).map_err(|e| e.to_string())?;
    let now = crate::edits::code_of(root, std::slice::from_ref(code))?;
    let own = OwnCode::find("myCode", &places, &game, &now, Some(code));
    let mut out: Vec<CodePart> = Vec::new();
    let mut last: Option<(Option<usize>, u32)> = None;
    for (k, e) in code.record.edits.iter().enumerate() {
        let Some(r) = e.range() else { continue };
        for a in (r.start & !3..r.end).step_by(4).map(|a| gv::BASE + a as u32).filter(|a| word(&game, *a) != word(&now, *a)) {
            let f = places.at(a);
            // one function, or data that lies close together
            if last.is_none_or(|(g, b)| g != f || f.is_none() && a - b > 32) {
                let (from, size) = f.map_or((a, 0), |f| places.place(f));
                let is_own = own.replaces(a).is_some();
                out.push(CodePart {
                    // the first thing that is reached: what is before it is only the way around it
                    at: own.entries.range(from..from + size).next().filter(|_| is_own).map_or(a, |e| *e.0),
                    name: f.map_or(String::new(), |f| places.name(f).to_string()),
                    size: size as usize / 4,
                    own: is_own,
                    used_by: own.users(from, from + size),
                    leads: !is_own && own.jumps.iter().any(|j| (from..from + size).contains(&j.0)),
                    ..Default::default()
                });
            }
            last = Some((f, a));
            let Some(p) = out.last_mut() else { continue };
            p.changed += 1;
            if p.edits.last() != Some(&k) {
                p.edits.push(k);
            }
            if p.name.is_empty() {
                // code behind the game's own
                p.own |= own.entries.contains_key(&a);
                let user = own.entries.get(&a).map(|e| e.0.clone());
                p.used_by.extend(user.filter(|u| !p.used_by.contains(u)).into_iter().collect::<Vec<_>>());
            }
        }
    }
    let names: BTreeSet<&str> = out.iter().map(|p| p.name.as_str()).collect();
    let mut about: BTreeMap<String, String> = BTreeMap::new();
    for l in std::fs::read_to_string(root.join("decomp/ghidra/functions_merged.jsonl")).unwrap_or_default().lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(l) else { continue };
        if let (Some(n), Some(s)) = (v["name"].as_str().filter(|n| names.contains(n)), v["summary"].as_str()) {
            about.insert(n.into(), s.into());
        }
    }
    for p in &mut out {
        p.about = about.remove(&p.name).unwrap_or_default();
    }
    Ok(out)
}
