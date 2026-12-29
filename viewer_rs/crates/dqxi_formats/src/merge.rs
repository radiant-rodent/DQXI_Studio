//! Three-way merge of game data: `was` (the old patch), `edit` (the user's file made on it) and `now` (the new
//! patch) become the user's changes on the new patch. Texts merge line by line, tables field by field and
//! conversations part by part. A change that is not understood is never guessed at: the caller keeps the user's file.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::bxon::{decode_cps, Bxon};
use crate::json::Py;
use crate::{table_extend as rows, text};

/// Something both sides changed. The user's version is the one in the file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Clash {
    pub file: String,
    /// the texts, when it is a text
    pub yours: String,
    pub theirs: String,
    /// what it is when it is not a text
    pub what: String,
}

impl Clash {
    pub fn new(what: impl Into<String>) -> Clash {
        Clash { what: what.into(), ..Default::default() }
    }

    fn text(yours: &[u8], theirs: &[u8]) -> Clash {
        Clash { yours: shown(yours), theirs: shown(theirs), ..Default::default() }
    }
}

fn shown(raw: &[u8]) -> String {
    text::game_string(&decode_cps(raw))
}

/// One text the game points at.
#[derive(Clone, Debug)]
pub(crate) struct Place {
    pub pointer: usize,
    pub offset: usize,
    pub raw: Vec<u8>,
}

/// Where each text is used ("talk[3]/variant[0]/line[1] text"): the same in every version of a file.
pub(crate) fn places(d: &[u8]) -> Result<BTreeMap<String, Place>, String> {
    let strings = Bxon::parse(d)?.strings;
    let mut out = BTreeMap::new();
    if text::is_text_kind(&kind(d)) {
        let found = text::walk_every_place(d, &kind(d))?;
        for s in strings {
            for p in found.get(&s.offset).into_iter().flatten() {
                out.insert(format!("{} {}", p.location, p.role), Place { pointer: p.pointer, offset: s.offset, raw: s.raw.clone() });
            }
        }
        return Ok(out);
    }
    // a table: the texts its rows point at; texts further down are not looked for (and then not merged)
    let by_offset: HashMap<usize, Vec<u8>> = strings.into_iter().map(|s| (s.offset, s.raw)).collect();
    let (count, size, root, _) = rows::geometry(d)?;
    for off in rows::pointer_fields(d)? {
        for r in 0..count {
            let pointer = root + r * size + off;
            let to = d.get(pointer..pointer + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
            let offset = (pointer as u32).wrapping_add(to) as usize;
            if to != 0 && let Some(raw) = by_offset.get(&offset) {
                out.insert(format!("row[{r}].{off}"), Place { pointer, offset, raw: raw.clone() });
            }
        }
    }
    Ok(out)
}

pub(crate) fn kind(d: &[u8]) -> String {
    let t = d.get(0x0C..0x20).unwrap_or(&[]);
    crate::pack::ascii_replace(&t[..t.iter().position(|&b| b == 0).unwrap_or(t.len())])
}

/// Texts nothing known points at. The editor only ever changes them in their own room, so they stay where they are.
pub(crate) fn loose(d: &[u8], known: &BTreeMap<String, Place>) -> Result<BTreeMap<usize, (usize, Vec<u8>)>, String> {
    let known: BTreeSet<usize> = known.values().map(|p| p.offset).collect();
    Ok(Bxon::parse(d)?.strings.into_iter().filter(|s| !known.contains(&s.offset)).map(|s| (s.offset, (s.capacity, s.raw))).collect())
}

/// The user's texts of `places` (chosen by `which`) and loose texts, put into `out`, which starts as `now`.
fn put_texts(was: &[u8], edit: &[u8], now: &[u8], out: &mut Vec<u8>, which: &dyn Fn(&str) -> bool, clash: &mut Vec<Clash>) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let (tw, te, tn) = (places(was)?, places(edit)?, places(now)?);
    let mut want: BTreeMap<String, Vec<u8>> = tn.iter().filter(|(k, _)| which(k)).map(|(k, p)| (k.clone(), p.raw.clone())).collect();
    for (k, e) in te.iter().filter(|(k, _)| which(k)) {
        let Some(w) = tw.get(k) else { return Err("texts were added".into()) };
        if w.raw == e.raw {
            continue;
        }
        let Some(n) = tn.get(k) else { return Err("the new patch removed a text you changed".into()) };
        if n.raw == e.raw {
            continue;
        }
        if n.raw != w.raw {
            clash.push(Clash::text(&e.raw, &n.raw));
        }
        put_text(out, n.pointer, &e.raw)?;
        want.insert(k.clone(), e.raw.clone());
    }
    if tw.keys().any(|k| which(k) && !te.contains_key(k)) {
        return Err("texts were removed".into());
    }
    let (lw, le, ln) = (loose(was, &tw)?, loose(edit, &te)?, loose(now, &tn)?);
    for (at, (_, w)) in &lw {
        let Some((_, e)) = le.get(at) else { return Err("a text that cannot be merged changed".into()) };
        if e == w {
            continue;
        }
        match ln.get(at) {
            Some((_, n)) if n == e => {}
            Some((room, n)) if n == w && e.len() + 2 <= *room => {
                put_loose(out, *at, *room, e);
            }
            _ => return Err("a text that cannot be merged changed".into()),
        }
    }
    Ok(want)
}

/// Writes a text into the room of the one that is there.
pub(crate) fn put_loose(d: &mut [u8], at: usize, room: usize, raw: &[u8]) {
    let end = at + raw.len();
    d[at..end].copy_from_slice(raw);
    d[end..end + 2].fill(0);
    d[end + 2..at + room].fill(b'@');
}

/// Gives one place a text of its own at the end of the file; whoever shared the old one keeps it.
pub(crate) fn put_text(d: &mut Vec<u8>, pointer: usize, raw: &[u8]) -> Result<(), String> {
    while d.len() % 4 != 0 {
        d.push(b'@');
    }
    d.extend_from_slice(crate::bxon::MARK);
    let at = d.len();
    d.extend_from_slice(raw);
    d.extend_from_slice(b"\0\0");
    while d.len() % 4 != 0 {
        d.push(b'@');
    }
    let field = d.get_mut(pointer..pointer + 4).ok_or("pointer past the end")?;
    field.copy_from_slice(&((at - pointer) as u32).to_le_bytes());
    Ok(())
}

/// The user's version of one member of an archive on top of the new one; Err when it cannot be merged.
pub fn member(name: &str, was: &[u8], edit: &[u8], now: &[u8], clash: &mut Vec<Clash>) -> Result<Vec<u8>, String> {
    if was.starts_with(b"BXON") && edit.starts_with(b"BXON") && now.starts_with(b"BXON") {
        if kind(was) != kind(edit) || kind(was) != kind(now) {
            return Err("another kind of file".into());
        }
        return match kind(was).as_str() {
            "CharacterIEData" => talks(was, edit, now, clash),
            "PlayerVisualParam" => crate::costume::merge(was, edit, now, clash),
            "ShopMsg" if crate::shop_talk::is_bank(was) => crate::shop_talk::merge(was, edit, now, |w, e, n| table(w, e, n, clash)),
            _ => table(was, edit, now, clash),
        };
    }
    let layout = name.ends_with(".bflyt") || name.ends_with(".bflan");
    if layout && was.len() == edit.len() && was.len() == now.len() {
        let mut out = now.to_vec();
        for at in (0..was.len()).step_by(4) {
            let r = at..(at + 4).min(was.len());
            let (w, e, n) = (&was[r.clone()], &edit[r.clone()], &now[r.clone()]);
            if w != e && w != n && e != n {
                return Err("both changed the same value".into());
            }
            if w != e {
                out[r].copy_from_slice(e);
            }
        }
        return Ok(out);
    }
    Err("cannot be merged".into())
}

// ------------------------------------------------------------------------------------------ texts and tables

/// The row whose values and lists a row the user added has: what it was copied from.
pub(crate) fn donor(edit: &[u8], row: usize, old: usize, ptrs: &[usize]) -> Result<usize, String> {
    let (_, size, root, _) = rows::geometry(edit)?;
    let word = |r: usize, off: usize| edit.get(root + r * size + off..root + r * size + off + 4);
    let score = |r: usize| {
        (0..size / 4)
            .map(|k| 4 * k)
            .filter(|off| {
                let (Some(a), Some(b)) = (word(r, *off), word(row, *off)) else { return true };
                if !ptrs.contains(off) {
                    return a != b;
                }
                // relative pointers to the same thing
                let to = |w: &[u8], r: usize| u32::from_le_bytes(w.try_into().unwrap()).wrapping_add((r * size) as u32);
                to(a, r) != to(b, row)
            })
            .count()
    };
    (0..old).min_by_key(|r| score(*r)).ok_or_else(|| "an empty table".into())
}

fn table(was: &[u8], edit: &[u8], now: &[u8], clash: &mut Vec<Clash>) -> Result<Vec<u8>, String> {
    let (count, size, _, _) = rows::geometry(was)?;
    let (count_e, size_e, _, _) = rows::geometry(edit)?;
    let (count_n, size_n, _, _) = rows::geometry(now)?;
    if size != size_e || size != size_n || count_e < count {
        return Err("the table has another shape".into());
    }
    let (mut was, mut out) = (was.to_vec(), now.to_vec());
    if count_e > count {
        // rows the user added: the same rows on both patches, then their values are ordinary changes
        if count_n != count {
            return Err("you and the new patch both changed the number of entries".into());
        }
        let ptrs = rows::pointer_fields(edit)?;
        for r in count..count_e {
            let from = donor(edit, r, count, &ptrs)?;
            was = rows::append_rows(&was, from, 1)?;
            out = rows::append_rows(&out, from, 1)?;
        }
    }
    let new = out.clone();
    let (_, _, root, _) = rows::geometry(&was)?;
    let (rows_n, _, root_n, _) = rows::geometry(&new)?;
    let tw = places(&was)?;
    let mut pointers: BTreeSet<usize> = rows::pointer_fields(&was)?.into_iter().collect();
    pointers.extend(rows::pointer_fields(&new)?);
    pointers.extend(rows::pointer_fields(edit)?);

    // everything the user changed must be a text or a plain value of a row
    if edit.len() < was.len() {
        return Err("a list inside it changed".into());
    }
    let mut free = vec![false; was.len()];
    for p in tw.values() {
        free[p.pointer..p.pointer + 4].fill(true);
        // its old room may hold another text now
        let end = text::block_end(&was, p.offset).min(was.len());
        free[p.offset..end.max(p.offset)].fill(true);
    }
    let mut values = Vec::new();
    for r in 0..count_e {
        for off in (0..size).step_by(4) {
            let n = 4.min(size - off);
            let at = root + r * size + off;
            if !pointers.contains(&off) && was[at..at + n] != edit[at..at + n] {
                free[at..at + n].fill(true);
                values.push((r, off, n));
            }
        }
    }
    for (at, (room, _)) in loose(&was, &tw)? {
        free[at..at + room].fill(true); // compared as texts below
    }
    if (0..was.len()).any(|i| was[i] != edit[i] && !free[i]) {
        return Err("a list inside it changed".into());
    }

    let mut found = Vec::new();
    let want = put_texts(&was, edit, &new, &mut out, &|_| true, &mut found)?;
    for &(r, off, n) in &values {
        if r >= rows_n {
            return Err("the new patch removed an entry you changed".into());
        }
        let (at, to) = (root + r * size + off, root_n + r * size + off);
        let (w, e, x) = (&was[at..at + n], &edit[at..at + n], &new[to..to + n]);
        if x != w && x != e {
            found.push(Clash::new(format!("a value of entry {r}")));
        }
        out[to..to + n].copy_from_slice(e);
    }
    let got = places(&out)?;
    if got.len() != want.len() || got.iter().any(|(k, p)| want.get(k) != Some(&p.raw)) {
        return Err("the merged file does not read back".into());
    }
    clash.extend(found);
    Ok(out)
}

// ------------------------------------------------------------------------------------------ conversations

/// Three-way merge of a conversation tree. Lists of another length count as one change.
fn tree(was: &Py, edit: &Py, now: &Py, key: &str, clash: &mut Vec<Clash>) -> Py {
    if edit == was || edit == now {
        return now.clone();
    }
    if now == was {
        return edit.clone();
    }
    match (was, edit, now) {
        (Py::Dict(_), Py::Dict(e), Py::Dict(_)) => {
            let mut out = Py::dict();
            for (k, v) in e {
                match (was.get(k), now.get(k)) {
                    (Some(w), Some(n)) => out.set(k, tree(w, v, n, k, clash)),
                    _ => out.set(k, v.clone()),
                };
            }
            out
        }
        (Py::List(w), Py::List(e), Py::List(n)) if w.len() == e.len() && e.len() == n.len() => {
            Py::List(w.iter().zip(e).zip(n).map(|((w, e), n)| tree(w, e, n, key, clash)).collect())
        }
        (_, Py::Str(e), Py::Str(n)) if key == "text" || key == "speaker" => {
            clash.push(Clash { yours: e.clone(), theirs: n.clone(), ..Default::default() });
            edit.clone()
        }
        (_, Py::List(_), _) => {
            clash.push(Clash::new("a conversation whose lines you added or removed"));
            // the lines the user did not touch still get the new texts
            renew(edit, &texts(was), &texts(now))
        }
        _ => {
            clash.push(Clash::new("when a conversation is used"));
            edit.clone()
        }
    }
}

/// The texts of a tree by their path.
pub(crate) fn texts(v: &Py) -> BTreeMap<String, String> {
    fn walk(v: &Py, path: &str, out: &mut BTreeMap<String, String>) {
        match v {
            Py::Dict(d) => d.iter().for_each(|(k, v)| match v {
                Py::Str(s) if k == "text" || k == "speaker" => {
                    out.insert(format!("{path}/{k}"), s.clone());
                }
                _ => walk(v, &format!("{path}/{k}"), out),
            }),
            Py::List(l) => l.iter().enumerate().for_each(|(i, v)| walk(v, &format!("{path}/{i}"), out)),
            _ => {}
        }
    }
    let mut out = BTreeMap::new();
    walk(v, "", &mut out);
    out
}

/// Replaces old patch texts by the new ones wherever they stand in the user's tree.
fn renew(v: &Py, was: &BTreeMap<String, String>, now: &BTreeMap<String, String>) -> Py {
    let mut to: HashMap<&str, Option<&str>> = HashMap::new();
    for (k, w) in was {
        let n = now.get(k).map(String::as_str);
        // the same old text with two new ones: not clear which
        to.entry(w).and_modify(|x| if *x != n { *x = None }).or_insert(n);
    }
    fn walk(v: &Py, key: &str, to: &HashMap<&str, Option<&str>>) -> Py {
        match v {
            Py::Dict(d) => Py::Dict(d.iter().map(|(k, v)| (k.clone(), walk(v, k, to))).collect()),
            Py::List(l) => Py::List(l.iter().map(|v| walk(v, key, to)).collect()),
            Py::Str(s) if key == "text" || key == "speaker" => Py::Str(to.get(s.as_str()).copied().flatten().unwrap_or(s).to_string()),
            _ => v.clone(),
        }
    }
    walk(v, "", &to)
}

fn talks(was: &[u8], edit: &[u8], now: &[u8], clash: &mut Vec<Clash>) -> Result<Vec<u8>, String> {
    let head = |d: &[u8]| -> Result<(usize, usize), String> {
        let u = |o: usize| d.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize).ok_or("cut off");
        Ok((u(0x20)?, 0x24 + u(0x24)?))
    };
    let ((cw, rw), (ce, re), (cn, _)) = (head(was)?, head(edit)?, head(now)?);
    if cw != ce || cw != cn {
        return Err("its list of characters changed".into());
    }
    let mut out = now.to_vec();
    let mut found = Vec::new();
    // what characters call out, then their conversations
    let calls = put_texts(was, edit, now, &mut out, &|k| k.contains("/call["), &mut found)?;
    let mut want = Vec::new();
    for c in 0..cw {
        // the row around the conversations: nothing in the editor changes it
        let row = |d: &[u8], root: usize| Some((d.get(root + 24 * c..root + 24 * c + 8)?.to_vec(), d.get(root + 24 * c + 16..root + 24 * c + 24)?.to_vec()));
        let (w, e) = (text::dump_char(was, c), text::dump_char(edit, c));
        if w == e && row(was, rw) == row(edit, re) {
            continue;
        }
        if row(was, rw) != row(edit, re) {
            return Err(format!("character {c} changed in a way that cannot be merged"));
        }
        let (w, e, n) = (w?, e?, text::dump_char(now, c)?);
        let merged = tree(&w, &e, &n, "", &mut found);
        if merged != n {
            out = text::rebuild_char(&out, c, &merged)?;
        }
        want.push((c, merged));
    }
    for (c, model) in &want {
        if text::dump_char(&out, *c)? != *model {
            return Err("the merged file does not read back".into());
        }
    }
    if places(&out)?.iter().any(|(k, p)| k.contains("/call[") && calls.get(k) != Some(&p.raw)) {
        return Err("the merged file does not read back".into());
    }
    for c in (0..cw).filter(|c| want.iter().all(|w| w.0 != *c)) {
        if text::dump_char(&out, c) != text::dump_char(now, c) {
            return Err("the merged file does not read back".into());
        }
    }
    clash.extend(found);
    Ok(out)
}

/// Texts of the user's copy of a bank, for the strings of the game's own copy: string offset -> text.
/// Conversations whose lines were added or removed are left out, their lines have no counterpart.
pub fn edited_texts(base: &[u8], edit: &[u8]) -> Result<HashMap<usize, String>, String> {
    let (b, e) = (places(base)?, places(edit)?);
    let mut skip = BTreeSet::new();
    if kind(base) == "CharacterIEData" {
        let shape = |m: &BTreeMap<String, Place>| {
            let mut s: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for k in m.keys() {
                if !k.contains("/call[") {
                    s.entry(k.split('/').next().unwrap_or(k).to_string()).or_default().push(k.clone());
                }
            }
            s
        };
        let (sb, se) = (shape(&b), shape(&e));
        skip.extend(sb.into_iter().filter(|(k, v)| se.get(k) != Some(v)).map(|(k, _)| k));
    }
    let mut out: HashMap<usize, Option<&[u8]>> = HashMap::new();
    for (k, p) in &b {
        let new = e.get(k).map(|x| x.raw.as_slice()).filter(|_| k.contains("/call[") || !skip.contains(k.split('/').next().unwrap_or(k)));
        // a text used in several places counts as changed only when all of them agree
        out.entry(p.offset).and_modify(|x| if *x != new { *x = None }).or_insert(new);
    }
    let old: HashMap<usize, &[u8]> = b.values().map(|p| (p.offset, p.raw.as_slice())).collect();
    let mut out: HashMap<usize, String> = out.into_iter().filter_map(|(o, t)| t.filter(|t| old[&o] != *t).map(|t| (o, shown(t)))).collect();
    let mine = loose(edit, &e)?;
    for (at, (_, was)) in loose(base, &b)? {
        if let Some((_, t)) = mine.get(&at).filter(|(_, t)| *t != was) {
            out.insert(at, shown(t));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack_file(rel: &str) -> Option<Vec<u8>> {
        // retail files, whichever version is active
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let retail = text::Retail::load(&root);
        let key = format!("game_data/packs/{rel}");
        let d = std::fs::read(root.join(&key)).ok()?;
        Some(retail.base(&key, &d).ok()?.unwrap_or(d))
    }

    fn set(d: &[u8], key: &str, t: &str) -> Vec<u8> {
        let mut out = d.to_vec();
        let p = places(d).unwrap()[key].pointer;
        put_text(&mut out, p, &text::game_bytes(t).unwrap()).unwrap();
        out
    }

    fn get(d: &[u8], key: &str) -> String {
        shown(&places(d).unwrap()[key].raw)
    }

    #[test]
    fn lines_of_one_file_merge() {
        let Some(was) = pack_file("param/region/r010/npc_ie.bxon") else { return };
        let keys: Vec<String> = places(&was).unwrap().into_keys().filter(|k| k.ends_with(" text")).step_by(9).take(3).collect();
        let edit = set(&set(&was, &keys[0], "mine"), &keys[2], "mine too");
        let now = set(&set(&was, &keys[1], "theirs"), &keys[2], "theirs too");
        let mut clash = vec![];
        let out = member("npc_ie.bxon", &was, &edit, &now, &mut clash).unwrap();
        assert_eq!([get(&out, &keys[0]), get(&out, &keys[1]), get(&out, &keys[2])], ["mine", "theirs", "mine too"]);
        assert_eq!(clash.len(), 1);
        assert_eq!((clash[0].yours.as_str(), clash[0].theirs.as_str()), ("mine too", "theirs too"));
        // what the user sees again after a restart
        let seen = edited_texts(&was, &edit).unwrap();
        assert!(seen.values().any(|t| t == "mine") && seen.values().any(|t| t == "mine too"));
    }

    /// Many lines share their exported location: a changed one has to come back as itself, not as its neighbour.
    #[test]
    fn a_changed_text_comes_back_on_its_own_line() {
        for rel in ["param/region/r010/npc_ie.bxon", "param/region/r001/npc_ie.bxon"] {
            let live = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game_data/packs").join(rel);
            let files = [pack_file(rel), std::fs::read(live).ok()]; // the game's own and the active version's
            for was in files.into_iter().flatten() {
                let found = text::walk_every_place(&was, &kind(&was)).unwrap();
                let mut names: Vec<String> = found.values().flatten().map(|p| format!("{} {}", p.location, p.role)).collect();
                let n = names.len();
                names.sort();
                names.dedup();
                assert_eq!(names.len(), n, "two places with one name");
                let listed: Vec<usize> = Bxon::parse(&was).unwrap().strings.iter().map(|s| s.offset).filter(|at| found.contains_key(at)).collect();
                let some: Vec<usize> = listed.into_iter().step_by(41).collect();
                crate::extract::par_in_order(&some, |&at| {
                    let mut edit = was.clone();
                    for p in &found[&at] {
                        put_text(&mut edit, p.pointer, &text::game_bytes("changed").unwrap()).unwrap();
                    }
                    assert_eq!(edited_texts(&was, &edit).unwrap(), HashMap::from([(at, "changed".to_string())]), "{rel} 0x{at:X}");
                });
            }
        }
    }

    #[test]
    fn conversations_merge() {
        let Some(was) = pack_file("param/region/r010/npc_ie.bxon") else { return };
        let c = (0..200).find(|c| text::dump_char(&was, *c).is_ok_and(|m| texts(&m).len() > 4)).unwrap();
        let model = text::dump_char(&was, c).unwrap();
        // the user adds a conversation in front, the patch changes a line of the old first one
        let mut talks = model.get("talks").unwrap().as_list().unwrap().to_vec();
        talks.insert(0, talks[0].clone());
        let mut mine = Py::dict();
        mine.set("talks", Py::List(talks));
        let edit = text::rebuild_char(&was, c, &mine).unwrap();
        let key = places(&was).unwrap().into_keys().find(|k| k.starts_with(&format!("talk[{c}]/")) && k.ends_with(" text")).unwrap();
        let now = set(&was, &key, "theirs");
        let mut clash = vec![];
        let out = member("npc_ie.bxon", &was, &edit, &now, &mut clash).unwrap();
        let got = text::dump_char(&out, c).unwrap();
        assert_eq!(got.get("talks").unwrap().as_list().unwrap().len(), model.get("talks").unwrap().as_list().unwrap().len() + 1);
        assert!(texts(&got).values().any(|t| t == "theirs"));
        assert_eq!(clash.len(), 1);
    }

    #[test]
    fn tables_merge_values_texts_and_new_rows() {
        let Some(was) = pack_file("syscmn/item.bxon") else { return };
        let (count, size, root, _) = rows::geometry(&was).unwrap();
        let ptrs = rows::pointer_fields(&was).unwrap();
        let off = (0..size).step_by(4).find(|o| !ptrs.contains(o)).unwrap();
        let keys: Vec<String> = places(&was).unwrap().into_keys().take(2).collect();
        let mut edit = set(&was, &keys[0], "mine");
        edit[root + 5 * size + off] ^= 1;
        let edit = rows::append_rows(&edit, 7, 2).unwrap();
        let now = set(&was, &keys[1], "a much longer text from the new patch");
        let mut clash = vec![];
        let out = member("item.bxon", &was, &edit, &now, &mut clash).unwrap();
        assert!(clash.is_empty());
        assert_eq!([get(&out, &keys[0]), get(&out, &keys[1])], ["mine", "a much longer text from the new patch"]);
        let (n, s, r, _) = rows::geometry(&out).unwrap();
        assert_eq!((n, s), (count + 2, size));
        assert_eq!(out[r + 5 * size + off], was[root + 5 * size + off] ^ 1);
    }
}
