//! Two mods next to each other, line by line, the way a Git merge shows them. A line is one value, one text or one
//! instruction. Lines that only one mod changes are decided already, lines that both change differently are not.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::path::Path;

use crate::edits::{CODE, Edit, Loaded, Record};
use crate::game_version as gv;
use crate::code_move::{self, Room};
use crate::merge_code::OwnCode;
use crate::merge_new;
use crate::mod_diff::Places;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Mine,
    Theirs,
    /// mine stays, and theirs comes in as another entry
    Both,
}

/// (record, edit), `None` for all of the record
type At = (usize, Option<usize>);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub what: String,
    /// address of the instruction, when it is code
    pub address: Option<u32>,
    /// name of the table field, when it is one
    pub field: Option<String>,
    pub game: String,
    /// `None`: this mod leaves it as in the game
    pub mine: Option<String>,
    pub theirs: Option<String>,
    /// both changed it, to something else
    pub clash: bool,
    /// `None`: not decided yet
    pub keep: Option<Side>,
    /// written by hand instead of `keep`: the instruction and its bytes
    pub own: Option<(String, Vec<u8>)>,
    at: Vec<At>,
    against: Vec<At>,
}

/// Lines that belong together: a function, an entry of a table, an object.
#[derive(Clone, Debug, Default)]
pub struct Hunk {
    pub file: String,
    /// path of its edit file without `.json`
    pub path: String,
    /// the function or entry; empty when the file is all there is to say
    pub name: String,
    pub code: bool,
    pub lines: Vec<Line>,
    /// what the entries of this table are ("item"), when more tables have a row for the same thing
    pub space: Option<&'static str>,
    pub row: Option<usize>,
    /// entries that are not in the game
    pub new: bool,
    /// [`Side::Both`] is possible
    pub both: bool,
    /// code of short instructions
    pub thumb: bool,
    /// for mine and theirs: the mod has code of its own here, and the game's function is gone
    pub own: [bool; 2],
    /// the functions of the game that lead to that code
    pub used_by: [Vec<String>; 2],
    /// it leads to code of the mod's own somewhere else
    pub jumps: [bool; 2],
    /// first address and end of the other mod's code that could move
    pub region: Option<(u32, u32)>,
    /// why it cannot
    pub stuck: Option<String>,
}

impl Line {
    /// Takes this side; an instruction that was written by hand goes.
    pub fn choose(&mut self, side: Side) {
        (self.keep, self.own) = (Some(side), None);
    }

    /// What the mod gets here. `None`: not decided yet.
    pub fn result(&self) -> Option<&str> {
        if let Some((t, _)) = &self.own {
            return Some(t);
        }
        let side = match self.keep? {
            Side::Mine => &self.mine,
            // their code goes somewhere else
            Side::Both if self.address.is_some() => &self.mine,
            Side::Theirs | Side::Both => &self.theirs,
        };
        Some(side.as_ref().unwrap_or(&self.game))
    }
}

impl Hunk {
    pub fn clashes(&self) -> usize {
        self.lines.iter().filter(|l| l.clash).count()
    }

    pub fn open(&self) -> usize {
        self.lines.iter().filter(|l| l.keep.is_none()).count()
    }

    /// Lines that were written by hand.
    pub fn edited(&self) -> usize {
        self.lines.iter().filter(|l| l.own.is_some()).count()
    }

    /// Lines that are chosen together, like the blocks of a Git merge: changed instructions next to each other, with at
    /// most two unchanged ones between them. Values of a table stand alone.
    pub fn blocks(&self) -> Vec<Range<usize>> {
        const APART: u32 = 12;
        let mut out: Vec<Range<usize>> = Vec::new();
        for (i, l) in self.lines.iter().enumerate() {
            let near = |b: &Range<usize>| matches!((self.lines[b.end - 1].address, l.address), (Some(a), Some(c)) if c - a <= APART);
            match out.last_mut().filter(|b| near(b)) {
                Some(b) => b.end = i + 1,
                None => out.push(i..i + 1),
            }
        }
        // without a conflict, what only one mod changes is not mixed with what only the other one does
        let whose = |i: usize| self.lines[i].theirs.is_some();
        out.into_iter()
            .flat_map(|b| {
                if self.lines[b.clone()].iter().any(|l| l.clash) {
                    return vec![b];
                }
                let mut parts = vec![b.start..b.start + 1];
                for i in b.start + 1..b.end {
                    match parts.last_mut() {
                        Some(p) if whose(p.start) == whose(i) => p.end = i + 1,
                        _ => parts.push(i..i + 1),
                    }
                }
                parts
            })
            .collect()
    }

    /// Blocks with a conflict, and those of them that are not decided.
    pub fn conflicts(&self) -> (usize, usize) {
        let blocks = self.blocks();
        let of = |f: &dyn Fn(&Line) -> bool| blocks.iter().filter(|b| self.lines[(*b).clone()].iter().any(f)).count();
        (of(&|l| l.clash), of(&|l| l.keep.is_none()))
    }

    /// Lines of the other mod, and how many of them are taken.
    pub fn taken(&self) -> (usize, usize) {
        let of = || self.lines.iter().filter(|l| l.theirs.is_some());
        (of().count(), of().filter(|l| matches!(l.keep, Some(Side::Theirs | Side::Both))).count())
    }

    /// Both mods change it, at the same place or not.
    pub fn shared(&self) -> bool {
        self.lines.iter().any(|l| l.mine.is_some())
    }

    /// One function made of lines that both mods wrote for different purposes.
    pub fn mixed(&self) -> bool {
        self.code && self.clashes() > 0 && [Side::Mine, Side::Theirs].iter().all(|s| self.lines.iter().any(|l| l.keep == Some(*s)))
    }

    /// The other mod's code goes to a free place.
    pub fn moves(&self) -> bool {
        self.code && self.lines.iter().any(|l| l.keep == Some(Side::Both))
    }

    pub fn take(&mut self, side: Side) {
        self.lines.iter_mut().for_each(|l| (l.keep, l.own) = (Some(side), None));
    }
}

/// Edits of code cut into its instructions. All other edits stay as they are.
pub(crate) fn split(list: &[Loaded]) -> Vec<Loaded> {
    list.iter().map(|l| if l.record.file == CODE && l.stored.is_none() && l.record.size.is_none() { split_one(l) } else { l.clone() }).collect()
}

fn split_one(l: &Loaded) -> Loaded {
    let mut edits = Vec::new();
    for e in &l.record.edits {
        let text = |v: &Option<serde_json::Value>| v.as_ref().and_then(|v| v.as_str()).filter(|t| t.is_ascii()).map(str::to_string);
        let (Some(r), None, Some(now)) = (e.range(), &e.kind, text(&e.now)) else {
            edits.push(e.clone());
            continue;
        };
        let was = text(&e.was).filter(|w| w.len() == now.len());
        if e.was.is_some() && was.is_none() {
            edits.push(e.clone());
            continue;
        }
        let mut at = r.start;
        while at < r.end {
            let end = ((at & !3) + 4).min(r.end);
            let part = |t: &String| serde_json::Value::from(&t[(at - r.start) * 2..(end - r.start) * 2]);
            edits.push(Edit { at: Some(format!("0x{at:X}")), was: was.as_ref().map(part), now: Some(part(&now)), ..e.clone() });
            at = end;
        }
    }
    Loaded { record: Record { edits, ..l.record.clone() }, stored: None }
}

/// What the lines of code look like.
pub(crate) struct Code {
    places: Places,
    game: Vec<u8>,
}

impl Code {
    pub fn load(root: &Path, game: Vec<u8>) -> Code {
        Code { places: Places::load(root), game }
    }
}

#[derive(Default)]
pub(crate) struct Compared {
    pub hunks: Vec<Hunk>,
    pub added: usize,
    pub same: usize,
    pub own: [OwnCode; 2],
    pub room: Option<Room>,
}

/// `code`: needed when both lists have edits of it.
pub(crate) fn compare(mine: &[Loaded], theirs: &[Loaded], code: Option<&Code>) -> Compared {
    let mut out = Compared::default();
    for (t, l) in theirs.iter().enumerate() {
        one(&mut out, mine, t, l, code);
    }
    out.added = out.hunks.iter().flat_map(|h| &h.lines).filter(|l| !l.clash && l.theirs.is_some()).count();
    out
}

fn one(out: &mut Compared, mine: &[Loaded], t: usize, l: &Loaded, code: Option<&Code>) {
    let r = &l.record;
    let new_hunk = |name: String, lines: Vec<Line>| Hunk { file: r.file.clone(), path: r.path().trim_end_matches(".json").to_string(), name, code: r.file == CODE, lines, space: merge_new::space_of(r), ..Default::default() };
    // one of the two replaces a file that the other one has edits in
    let part_of = |a: &Record, b: &Record| a.file == b.file && (a.part.is_none() || a.part == b.part && (a.inner.is_none() || a.inner == b.inner));
    let near: Vec<(usize, &Loaded)> = mine.iter().enumerate().filter(|(_, m)| part_of(&m.record, r) || part_of(r, &m.record)).collect();
    let bytes = |r: &Record| r.size.is_some() || r.edits.iter().any(|e| e.at.is_some());
    let split = |m: &Loaded| m.record.same_part(r) && m.stored.is_none() && l.stored.is_none() && bytes(&m.record) == bytes(r) && m.record.size == r.size;
    if near.iter().any(|(_, m)| m.record.same_part(r) && *m == l) {
        out.same += r.edits.len().max(1);
        return;
    }
    let whole = |r: &Record| match (&r.stored, r.edits.len()) {
        (Some(_), _) => "a file of its own".to_string(),
        (None, 1) => "1 change".into(),
        (None, n) => format!("{n} changes"),
    };
    if near.iter().any(|(_, m)| !split(m)) {
        let line = Line {
            what: "The whole file".into(),
            mine: Some(near.iter().map(|(_, m)| whole(&m.record)).collect::<Vec<_>>().join(", ")),
            theirs: Some(whole(r)),
            clash: true,
            at: vec![(t, None)],
            against: near.iter().map(|(i, _)| (*i, None)).collect(),
            ..Default::default()
        };
        out.hunks.push(new_hunk(String::new(), vec![line]));
        return;
    }
    // its parts mean nothing alone
    if near.is_empty() && (r.stored.is_some() || r.size.is_some()) {
        let line = Line { what: "The whole file".into(), theirs: Some(whole(r)), keep: Some(Side::Theirs), at: vec![(t, None)], ..Default::default() };
        out.hunks.push(new_hunk(String::new(), vec![line]));
        return;
    }
    let own = near.first().map(|(i, m)| (*i, *m));
    let news = |r: &Record| r.edits.iter().filter(|e| e.add_row.is_some()).count();
    let first_new = r.edits.iter().filter_map(|e| e.add_row).min();
    if r.file == CODE && r.size.is_none() {
        if let Some(code) = code {
            code_lines(out, own, t, l, code, &new_hunk);
            return;
        }
    }

    let mut hunks: Vec<Hunk> = Vec::new();
    let mut by_name: BTreeMap<String, usize> = BTreeMap::new();
    // a value that is there twice, and one edit that meets several, is one line
    let mut by_pair: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut by_mine: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
    let empty = Vec::new();
    let list = own.map_or(&empty, |(_, m)| &m.record.edits);
    let is_new = |e: &Edit| first_new.is_some_and(|n| e.add_row.is_some() || e.row.is_some_and(|r| r >= n));
    if first_new.is_some() {
        let n = news(r);
        let at = |i: usize, r: &Record| r.edits.iter().enumerate().filter(|(_, e)| is_new(e)).map(|(k, _)| (i, Some(k))).collect::<Vec<At>>();
        let shown = |r: &Record| {
            let named: BTreeMap<usize, &str> = r.edits.iter().filter(|e| is_new(e)).filter_map(|e| Some((e.row?, e.name.as_deref()?))).collect();
            let more = news(r).saturating_sub(5);
            if named.is_empty() {
                return format!("{} added", news(r));
            }
            let list = named.into_values().take(5).collect::<Vec<_>>().join(", ");
            if more > 0 { format!("{list} and {more} more") } else { list }
        };
        let what = if n == 1 { "New entry".to_string() } else { format!("{n} new entries") };
        // both have new entries: the same numbers for other things
        let rival = own.filter(|(_, m)| news(&m.record) > 0);
        let line = Line {
            what: what.clone(),
            mine: rival.map(|(_, m)| shown(&m.record)),
            theirs: Some(shown(r)),
            clash: rival.is_some(),
            keep: rival.is_none().then_some(Side::Theirs),
            at: at(t, r),
            against: rival.map_or_else(Vec::new, |(i, m)| at(i, &m.record)),
            ..Default::default()
        };
        hunks.push(Hunk { new: true, ..new_hunk(if rival.is_some() { "New entries".into() } else { what }, vec![line]) });
    }
    for (k, e) in r.edits.iter().enumerate().filter(|(_, e)| !is_new(e)) {
        let hit: Vec<usize> = list.iter().enumerate().filter(|(_, x)| x.meets(e)).map(|(j, _)| j).collect();
        if hit.iter().any(|j| list[*j].same(e)) {
            out.same += 1;
            continue;
        }
        let i = own.map_or(0, |(i, _)| i);
        let known = e.pair().and_then(|p| by_pair.get(&p)).or_else(|| hit.iter().find_map(|j| by_mine.get(j))).copied();
        let place = match known {
            Some((h, n)) => {
                let line = &mut hunks[h].lines[n];
                line.at.push((t, Some(k)));
                line.against.extend(hit.iter().map(|j| (i, Some(*j))));
                if !hit.is_empty() && !line.clash {
                    (line.clash, line.keep) = (true, None);
                    line.mine = Some(shown_all(list, &hit));
                }
                (h, n)
            }
            None => {
                let title = e.pair().unwrap_or_else(|| e.title());
                let (group, _) = title.rsplit_once(": ").unwrap_or_default();
                let h = *by_name.entry(group.to_string()).or_insert_with(|| {
                    hunks.push(Hunk { row: e.row, ..new_hunk(group.to_string(), Vec::new()) });
                    hunks.len() - 1
                });
                let clash = !hit.is_empty();
                hunks[h].lines.push(Line {
                    what: if e.pair().is_none() && e.field.is_none() && e.at.is_none() { title.clone() } else { title.rsplit(": ").next().unwrap_or(&title).to_string() },
                    address: None,
                    field: e.field.clone(),
                    game: Edit::shown(&e.was),
                    mine: clash.then(|| shown_all(list, &hit)),
                    theirs: Some(Edit::shown(&e.now)),
                    clash,
                    keep: (!clash).then_some(Side::Theirs),
                    own: None,
                    at: vec![(t, Some(k))],
                    against: hit.iter().map(|j| (i, Some(*j))).collect(),
                });
                (h, hunks[h].lines.len() - 1)
            }
        };
        if let Some(p) = e.pair() {
            by_pair.insert(p, place);
        }
        by_mine.extend(hit.into_iter().map(|j| (j, place)));
    }
    out.hunks.extend(hunks);
}

fn shown_all(list: &[Edit], hit: &[usize]) -> String {
    hit.iter().map(|j| Edit::shown(&list[*j].now)).collect::<Vec<_>>().join(", ")
}

/// Every changed word, in the functions they are in. Of functions that both change, also the lines only this mod has:
/// taking all of the other side has to give the other mod's function.
fn code_lines(out: &mut Compared, own: Option<(usize, &Loaded)>, t: usize, l: &Loaded, code: &Code, new_hunk: &dyn Fn(String, Vec<Line>) -> Hunk) {
    let image = |l: Option<&Loaded>| {
        let mut c = code.game.clone();
        for e in l.iter().flat_map(|l| &l.record.edits) {
            if let (Some(r), Some(new)) = (e.range(), e.new_bytes()) && let Some(to) = c.get_mut(r).filter(|to| to.len() == new.len()) {
                to.copy_from_slice(&new);
            }
        }
        c
    };
    let (mine, theirs) = (image(own.map(|(_, m)| m)), image(Some(l)));
    // word -> edits of the other mod, of this mod
    let mut words: BTreeMap<usize, (Vec<At>, Vec<At>)> = BTreeMap::new();
    let start = |e: &Edit| e.range().map_or(0, |r| r.start & !3);
    for (k, e) in l.record.edits.iter().enumerate() {
        words.entry(start(e)).or_default().0.push((t, Some(k)));
    }
    if let Some((i, m)) = own {
        for (j, e) in m.record.edits.iter().enumerate() {
            words.entry(start(e)).or_default().1.push((i, Some(j)));
        }
    }
    let word = |c: &[u8], at: usize| c.get(at..(at + 4).min(c.len())).unwrap_or(&[]).to_vec();
    // the same function, or data that lies close together
    let mut groups: Vec<(Option<usize>, Vec<usize>)> = Vec::new();
    for at in words.keys() {
        let f = code.places.at(gv::BASE + *at as u32);
        match groups.last_mut() {
            Some((g, list)) if *g == f && (f.is_some() || at - list[list.len() - 1] <= 32) => list.push(*at),
            _ => groups.push((f, vec![*at])),
        }
    }
    for (f, list) in groups {
        if list.iter().all(|at| words[at].0.is_empty()) {
            continue;
        }
        let (from, to) = (list[0], list[list.len() - 1] + 4);
        let [g, m, h] = [&code.game, &mine, &theirs].map(|c| code.places.text(c, f, from, to));
        let text = |of: &BTreeMap<u32, String>, c: &[u8], at: usize| {
            of.get(&(gv::BASE + at as u32)).cloned().unwrap_or_else(|| format!(".word 0x{:08X}", word(c, at).iter().rev().fold(0u32, |v, b| v << 8 | *b as u32)))
        };
        let mut lines = Vec::new();
        for at in list {
            let (theirs_at, mine_at) = words[&at].clone();
            let both = !theirs_at.is_empty() && !mine_at.is_empty();
            if both && word(&mine, at) == word(&theirs, at) {
                out.same += 1;
                continue;
            }
            lines.push(Line {
                what: format!("{:08X}", gv::BASE + at as u32),
                address: Some(gv::BASE + at as u32),
                field: None,
                game: text(&g, &code.game, at),
                mine: (!mine_at.is_empty()).then(|| text(&m, &mine, at)),
                theirs: (!theirs_at.is_empty()).then(|| text(&h, &theirs, at)),
                clash: both,
                keep: match (both, theirs_at.is_empty()) {
                    (true, _) => None,
                    (_, true) => Some(Side::Mine),
                    _ => Some(Side::Theirs),
                },
                own: None,
                at: theirs_at,
                against: mine_at,
            });
        }
        if lines.iter().any(|l| l.theirs.is_some()) {
            let name = f.map_or_else(|| "Outside of all functions".to_string(), |f| code.places.name(f).to_string());
            let thumb = f.is_some_and(|f| code.places.is_thumb(f));
            out.hunks.push(Hunk { thumb, ..new_hunk(name, lines) });
        }
    }
    out.own = [OwnCode::find("myCode", &code.places, &code.game, &mine, own.map(|(_, m)| m)), OwnCode::find("theirCode", &code.places, &code.game, &theirs, Some(l))];
    for h in out.hunks.iter_mut().filter(|h| h.code) {
        (0..2).for_each(|side| out.own[side].tell(h, side));
    }
    // code of their own that stands where mine is, or where Luma writes, can go somewhere else
    let first = |h: &Hunk| h.lines.iter().find(|l| l.theirs.is_some()).and_then(|l| l.address);
    let luma = |h: &Hunk| first(h).is_some_and(|a| (code_move::LUMA.0..code_move::LUMA.1).contains(&a));
    let wanted: Vec<usize> = (0..out.hunks.len()).filter(|i| Some(&out.hunks[*i]).is_some_and(|h| h.code && !h.thumb && (h.own[1] && h.clashes() > 0 || luma(h)))).collect();
    if wanted.is_empty() {
        return;
    }
    let room = Room::new(&code.places, &code.game, &mine, &theirs);
    for i in wanted {
        let h = &mut out.hunks[i];
        let Some(region) = first(h).map(|a| room.region(a)) else { continue };
        h.region = Some(region);
        match room.take_out(&[region]) {
            Ok(_) => h.both = true,
            Err(e) => h.stuck = Some(e),
        }
    }
    out.room = Some(room);
}

/// What is left of both mods after the user's choices. An error when something is not decided.
pub(crate) fn left(mine: &[Loaded], theirs: &[Loaded], hunks: &[Hunk]) -> Result<(Vec<Loaded>, Vec<Loaded>), String> {
    let (mut drop_mine, mut drop_theirs): (HashSet<At>, HashSet<At>) = Default::default();
    for (h, l) in hunks.iter().flat_map(|h| h.lines.iter().map(move |l| (h, l))) {
        if l.own.is_some() {
            drop_theirs.extend(&l.at);
            drop_mine.extend(&l.against);
            continue;
        }
        match l.keep {
            // they get other numbers
            Some(Side::Both) if h.new => {}
            Some(Side::Both) => drop_theirs.extend(&l.at),
            Some(Side::Mine) => drop_theirs.extend(&l.at),
            Some(Side::Theirs) => drop_mine.extend(&l.against),
            None => return Err("some conflicts are not decided yet".into()),
        }
    }
    let left = |list: &[Loaded], gone: &HashSet<At>| -> Vec<Loaded> {
        let keep = list.iter().enumerate().filter(|(i, _)| !gone.contains(&(*i, None)));
        keep.map(|(i, l)| {
            let mut l = l.clone();
            let mut k = 0;
            l.record.edits.retain(|_| {
                k += 1;
                !gone.contains(&(i, Some(k - 1)))
            });
            l
        })
        .filter(|l| l.stored.is_some() || !l.record.edits.is_empty())
        .collect()
    };
    Ok((left(mine, &drop_mine), left(theirs, &drop_theirs)))
}

/// The edits of both in one list.
pub(crate) fn union(mine: Vec<Loaded>, theirs: Vec<Loaded>) -> Vec<Loaded> {
    let mut out = mine;
    for t in theirs {
        match out.iter_mut().find(|m| m.record.same_part(&t.record)) {
            Some(m) if m.record.file == CODE => {
                let there: HashSet<(Option<String>, Option<String>)> = m.record.edits.iter().map(|e| (e.at.clone(), e.now.as_ref().map(ToString::to_string))).collect();
                m.record.edits.extend(t.record.edits.into_iter().filter(|e| !there.contains(&(e.at.clone(), e.now.as_ref().map(ToString::to_string)))));
                m.record.edits.sort_by_key(|e| e.range().map(|r| r.start));
            }
            Some(m) => {
                for e in t.record.edits {
                    if !m.record.edits.iter().any(|x| x.same(&e)) {
                        m.record.edits.push(e);
                    }
                }
                // new entries first, bytes in their order
                m.record.edits.sort_by_key(|e| (e.add_row.is_none(), e.range().map(|r| r.start)));
            }
            None => out.push(t),
        }
    }
    out
}
