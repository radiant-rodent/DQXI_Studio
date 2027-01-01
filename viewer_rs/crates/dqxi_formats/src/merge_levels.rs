//! Levels and chests when two mods are put together: where a level's file and a script name a chest, an item or another
//! level by its number, and the files of levels that the other mod added.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::cnut::{self, Func, OT_INTEGER, Obj, Val, op};
use crate::edits::{Loaded, Record};
use crate::level_records::Level;
use crate::merge_new::{Game, new_rows};
use crate::pack::{self, Pack};
use crate::table_extend as rows;

const NONE: usize = 0xFFFF;
const LEVEL_MAP: (&str, &str) = rows::MAP_TABLES[0];

/// A record of a level: (space it names, place of the array in its container, size of the record, place of the number).
/// The same as what the Level Editor lists, in all levels of the game.
type Place = (&'static str, usize, usize, usize);
const DEEP: (usize, &[Place]) = (
    1092,
    &[("chest", 0x240, 108, 0x64), ("chest", 0x230, 100, 0x2E), ("chest", 0x268, 72, 0x40), ("chest", 0x270, 72, 0x40), ("map", 0x68, 24, 0x0C), ("item", 0x2A0, 72, 0x3C)],
);
const FLAT: (usize, &[Place]) = (
    804,
    &[
        ("chest", 0x110, 28, 0x0C),
        ("chest", 0x120, 28, 0x12),
        ("chest", 0x140, 28, 0x0C),
        ("chest", 0x148, 28, 0x0C),
        ("chest", 0x150, 28, 0x0C),
        ("map", 0x50, 28, 0x10),
        ("item", 0x170, 36, 0x1A),
    ],
);

/// The part of a level's file with its objects.
fn objects_of(file: &str) -> Option<&'static str> {
    [("level3d/", "level3d.bxon"), ("level2d/", "level2d.bxon")].into_iter().find(|(d, _)| file.starts_with(d)).map(|(_, m)| m)
}

fn u16_at(d: &[u8], at: usize) -> usize {
    u16::from_le_bytes([d[at], d[at + 1]]) as usize
}

/// Where the objects of a level have the number of a `space` entry, in their order.
fn places(space: &str, member: &str, data: &[u8]) -> Result<Vec<usize>, String> {
    let (container, list) = if member == "level3d.bxon" { DEEP } else { FLAT };
    let level = Level::new(data)?;
    let mut out = BTreeSet::new();
    for a in &level.arrays {
        let Some(parent) = a.parent.map(|p| &level.arrays[p]).filter(|p| p.esize == container) else { continue };
        let field = a.desc.wrapping_sub(parent.block + a.parent_index * parent.esize);
        for (_, _, size, at) in list.iter().filter(|p| (p.0, p.1, p.2) == (space, field, a.esize)) {
            out.extend((0..a.count).map(|i| a.block + i * size + at).filter(|p| p + 2 <= data.len()));
        }
    }
    Ok(out.into_iter().collect())
}

/// `data` with the numbers of `to`. A number from `n` on that is not in it is an entry that is gone: then `gone` says what
/// comes there, by the place in the list of all.
fn change(space: &str, member: &str, data: &[u8], n: usize, to: &BTreeMap<usize, usize>, gone: impl Fn(usize, usize) -> usize) -> Result<Option<Vec<u8>>, String> {
    let wanted = |v: usize| v != NONE && (v >= n || to.contains_key(&v));
    if !(0..data.len().saturating_sub(1)).step_by(2).any(|i| wanted(u16_at(data, i))) {
        return Ok(None);
    }
    let at = places(space, member, data)?;
    let mut out = data.to_vec();
    for (i, p) in at.iter().enumerate() {
        let v = u16_at(data, *p);
        if wanted(v) {
            let new = to.get(&v).copied().unwrap_or_else(|| gone(i, at.len()));
            out[*p..p + 2].copy_from_slice(&(new as u16).to_le_bytes());
        }
    }
    Ok((out != data).then_some(out))
}

/// The objects of a level as `list` has them; with the record when it is the whole file.
fn objects(game: &mut Game, list: &[Loaded], file: &str) -> Result<Option<(Option<usize>, Vec<u8>)>, String> {
    let Some(member) = objects_of(file) else { return Ok(None) };
    if let Some(i) = list.iter().position(|l| l.record.file == file && l.record.part.is_none()) {
        let Some(p) = list[i].stored.as_ref().and_then(|d| Pack::parse(d).ok()) else { return Ok(None) };
        return Ok(p.entries.iter().find(|e| e.name == member).map(|e| (Some(i), p.data(e).to_vec())));
    }
    Ok(Some((None, game.made(list, (file, member))?)))
}

/// Changes the numbers of `space` entries in the levels of `list`, and in those of `also`.
pub(crate) fn point(game: &mut Game, list: &mut Vec<Loaded>, space: &str, n: usize, to: &BTreeMap<usize, usize>, also: &[String]) -> Result<(), String> {
    let files: BTreeSet<String> = list.iter().map(|l| &l.record.file).chain(also).filter(|f| objects_of(f).is_some()).cloned().collect();
    for file in files {
        let Some((whole, data)) = objects(game, list, &file)? else { continue };
        let member = objects_of(&file).unwrap_or("");
        let was = game.part((&file, member)).ok();
        let old: Vec<usize> = was.as_ref().and_then(|w| Some(places(space, member, w).ok()?.iter().map(|p| u16_at(w, *p)).collect())).unwrap_or_default();
        // an exit to a level that is gone leads back into the same level
        let here = if space == "map" { game.level_row(level_name(&file)).unwrap_or(NONE) } else { NONE };
        let gone = |i: usize, of: usize| old.get(i).copied().filter(|v| old.len() == of && (*v == NONE || *v < n)).unwrap_or(here);
        let Some(now) = change(space, member, &data, n, to, gone).map_err(|e| format!("{file}: {e}"))? else { continue };
        match whole {
            Some(i) => list[i].stored = Some(with_member(list[i].stored.as_deref().unwrap_or(&[]), member, now)?),
            None => game.put(list, (&file, member), &now)?,
        }
    }
    if space == "map" {
        let scripts: Vec<(String, String)> = list.iter().filter(|l| is_script(&l.record)).filter_map(|l| Some((l.record.file.clone(), l.record.part.clone()?))).collect();
        for (file, part) in scripts {
            let data = game.made(list, (&file, &part))?;
            if let Some(now) = change_script(&data, n, to) {
                game.put(list, (&file, &part), &now)?;
            }
        }
    }
    Ok(())
}

fn with_member(data: &[u8], member: &str, now: Vec<u8>) -> Result<Vec<u8>, String> {
    let p = Pack::parse(data)?;
    let mut datas = p.datas();
    if let Some(i) = p.entries.iter().position(|e| e.name == member) {
        datas[i] = now;
    }
    let plain = p.relayout(&datas);
    if p.compressed { pack::compress_paca(&plain) } else { Ok(plain) }
}

fn level_name(file: &str) -> &str {
    file.rsplit('/').next().unwrap_or(file).trim_end_matches(".pack")
}

// ------------------------------------------------------------------------------------------ scripts

pub(crate) fn is_script(r: &Record) -> bool {
    r.inner.is_none() && r.part.as_deref().is_some_and(|p| p.ends_with(".cnut"))
}

/// What a script calls the number of a level, and the functions whose first argument it is.
const LOCALS: [&str; 2] = ["map_id", "here"];
const CALLS: [&str; 4] = ["LoadField", "SendTrgMapJump", "TrgMapJumpEvent", "LE_TrgMapJumpEvent"];

/// Instructions that load the number of a level: (instruction, the value is its third argument).
fn script_places(f: &Func) -> Vec<(usize, bool)> {
    let text = |o: Option<&Obj>| match o.map(|o| &o.val) {
        Some(Val::Str(s)) => s.clone(),
        _ => String::new(),
    };
    let literal = |i: i32| usize::try_from(i).ok().and_then(|i| f.literals.get(i));
    let local = |slot: i64, at: usize| f.localvarinfos.iter().any(|(name, s, a, b)| *s as i64 == slot && (*a as usize..=*b as usize + 1).contains(&at) && LOCALS.contains(&text(Some(name)).as_str()));
    // register -> what put the value there
    let mut loads: BTreeMap<i64, (usize, bool)> = BTreeMap::new();
    let mut called: BTreeSet<i64> = BTreeSet::new();
    let mut out = BTreeSet::new();
    for (k, i) in f.instructions.iter().enumerate() {
        let is = |name: &str| i.op == op(name);
        if is("LOADINT") || is("LOAD") {
            loads.insert(i.arg0 as i64, (k, false));
        } else if is("DLOAD") {
            loads.insert(i.arg0 as i64, (k, false));
            loads.insert(i.arg2 as i64, (k, true));
        } else if is("PREPCALLK") && CALLS.contains(&text(literal(i.arg1)).as_str()) {
            called.insert(i.arg3 as i64);
        } else if is("CALL") || is("TAILCALL") {
            if called.remove(&(i.arg2 as i64)) && i.arg3 > 1 {
                out.extend(loads.get(&(i.arg2 as i64 + 1)));
            }
        } else if (is("EQ") || is("NE")) && i.arg3 == 0 {
            for (a, b) in [(i.arg1 as i64, i.arg2 as i64), (i.arg2 as i64, i.arg1 as i64)] {
                if local(a, k) {
                    out.extend(loads.get(&b));
                }
            }
        }
        if !is("LOADINT") && !is("LOAD") && !is("DLOAD") && !is("EQ") && !is("NE") {
            loads.retain(|r, _| *r != i.arg0 as i64);
        }
    }
    out.into_iter().filter(|(k, second)| value(f, *k, *second).is_some()).collect()
}

fn value(f: &Func, at: usize, second: bool) -> Option<usize> {
    let i = f.instructions.get(at)?;
    if i.op == op("LOADINT") {
        return usize::try_from(i.arg1).ok();
    }
    match f.literals.get(if second { i.arg3 as usize } else { usize::try_from(i.arg1).ok()? })?.val {
        Val::Int(v) => usize::try_from(v).ok(),
        _ => None,
    }
}

fn change_function(f: &mut Func, n: usize, to: &BTreeMap<usize, usize>) -> bool {
    let mut changed = false;
    for (k, second) in script_places(f) {
        let Some(new) = value(f, k, second).filter(|v| *v >= n).and_then(|v| to.get(&v)) else { continue };
        if f.instructions[k].op == op("LOADINT") {
            f.instructions[k].arg1 = *new as i32;
        } else {
            let lit = Obj { ty: OT_INTEGER, val: Val::Int(*new as i32) };
            let i = f.literals.iter().position(|o| *o == lit).unwrap_or(f.literals.len());
            if second && i > 255 {
                continue;
            }
            if i == f.literals.len() {
                f.literals.push(lit);
            }
            if second { f.instructions[k].arg3 = i as u8 } else { f.instructions[k].arg1 = i as i32 }
        }
        changed = true;
    }
    f.functions.iter_mut().fold(changed, |c, g| change_function(g, n, to) | c)
}

fn script(data: &[u8]) -> Option<Func> {
    cnut::parse(data).ok().filter(|f| cnut::build(f) == data)
}

fn change_script(data: &[u8], n: usize, to: &BTreeMap<usize, usize>) -> Option<Vec<u8>> {
    let mut f = script(data)?;
    change_function(&mut f, n, to).then(|| cnut::build(&f))
}

/// Numbers of levels in a script: those that are known to be one, and how many numbers in `of` there are at all.
fn script_numbers(f: &Func, of: &std::ops::Range<usize>, out: &mut (Vec<usize>, usize)) {
    out.0.extend(script_places(f).into_iter().filter_map(|(k, second)| value(f, k, second)));
    let ints = f.instructions.iter().filter(|i| i.op == op("LOADINT")).map(|i| i.arg1);
    let literals = f.literals.iter().filter_map(|o| if let Val::Int(v) = o.val { Some(v) } else { None });
    out.1 += ints.chain(literals).filter(|v| usize::try_from(*v).is_ok_and(|v| of.contains(&v))).count();
    f.functions.iter().for_each(|g| script_numbers(g, of, out));
}

/// The script has more numbers of these new levels than are known to be one.
pub(crate) fn script_is_unclear(game: &mut Game, list: &[Loaded], r: &Record, new: &std::ops::Range<usize>) -> bool {
    let at = (r.file.as_str(), r.part.as_deref().unwrap_or(""));
    let count = |d: Option<Vec<u8>>| {
        let mut out = (Vec::new(), 0);
        script_numbers(&script(&d?)?, new, &mut out);
        Some((out.0.iter().filter(|v| new.contains(v)).count(), out.1))
    };
    match (count(game.made(list, at).ok()), count(game.part(at).ok())) {
        (Some((known, all)), Some((_, before))) => all > known + before,
        _ => true,
    }
}

// ------------------------------------------------------------------------------------------ chests in rows nobody uses

/// Both mods can have put a chest into the same unused row of the game. Then the other mod's gets a row of its own. `free`:
/// these rows.
pub(crate) fn part_chests(game: &mut Game, mine: &[Loaded], theirs: &mut Vec<Loaded>, free: impl Fn(usize) -> bool) -> Result<(), String> {
    let (file, part) = rows::CHEST_TABLES[0];
    let find = |list: &[Loaded]| list.iter().position(|l| l.record.same_part(&Record::new(file, Some(part), None)) && l.stored.is_none() && l.record.size.is_none());
    let (Some(m), Some(t)) = (find(mine), find(theirs)) else { return Ok(()) };
    let n = game.count("chest")?;
    let used = |l: &Loaded| l.record.edits.iter().filter_map(|e| e.row).filter(|r| *r < n && free(*r)).collect::<BTreeSet<_>>();
    let both: Vec<usize> = used(&mine[m]).intersection(&used(&theirs[t])).copied().collect();
    if both.is_empty() {
        return Ok(());
    }
    // the same chest in the same level: one of them is a newer version of the other
    let users = |game: &mut Game, list: &[Loaded], row: usize| -> BTreeSet<String> {
        let files: BTreeSet<&String> = list.iter().map(|l| &l.record.file).filter(|f| objects_of(f).is_some()).collect();
        let has = |game: &mut Game, f: &str| {
            let (_, d) = objects(game, list, f).ok()??;
            Some(places("chest", objects_of(f)?, &d).ok()?.iter().any(|p| u16_at(&d, *p) == row))
        };
        files.into_iter().filter(|f| has(game, f) == Some(true)).map(|f| level_name(f).to_string()).collect()
    };
    let mut to = BTreeMap::new();
    for row in both {
        if users(game, mine, row).is_disjoint(&users(game, theirs, row)) {
            to.insert(row, n + new_rows(theirs, "chest") + to.len());
        }
    }
    point(game, theirs, "chest", usize::MAX, &to, &[])?;
    let Some(t) = find(theirs) else { return Ok(()) };
    let edits = &mut theirs[t].record.edits;
    let added: Vec<_> = to.iter().map(|(from, new)| crate::edits::Edit { add_row: Some(*new), copy_of: Some(*from), ..Default::default() }).collect();
    edits.iter_mut().filter_map(|e| e.row.as_mut()).for_each(|r| *r = to.get(r).copied().unwrap_or(*r));
    edits.extend(added);
    edits.sort_by_key(|e| (e.add_row.is_none(), e.add_row, e.row));
    Ok(())
}

// ------------------------------------------------------------------------------------------ new levels

/// A level that the game does not have, with its files.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NewLevel {
    pub name: String,
    pub title: String,
    pub files: Vec<Loaded>,
}

/// The files of a level. (path, its parts have the level's name)
pub(crate) fn files_of(name: &str) -> [(String, bool); 5] {
    [
        (format!("level3d/{name}.pack"), false),
        (format!("level2d/{name}.pack"), false),
        (format!("3d/bg/{name}.pack"), true),
        (format!("ui/map/{name}_3d.pack"), true),
        (format!("ui/map/{name}_2d.pack"), true),
    ]
}

/// Names of the new rows of the level table.
pub(crate) fn names(game: &mut Game, list: &[Loaded]) -> Result<Vec<String>, String> {
    let n = game.count("map")?;
    let d = game.made(list, LEVEL_MAP)?;
    let total = rows::geometry(&d)?.0;
    Ok((n..total).map(|r| crate::level_write::level_map_row_name(&d, r).unwrap_or_default()).collect())
}

/// Takes the files of the other mod's new levels out of its list. One that has the name of a level here gets a new name.
/// `true`: both mods have the same new levels.
pub(crate) fn take_out(root: &Path, game: &mut Game, mine: &[Loaded], theirs: &mut Vec<Loaded>, titles: &serde_json::Value) -> Result<(Vec<NewLevel>, bool), String> {
    if new_rows(theirs, "map") == 0 {
        return Ok((Vec::new(), false));
    }
    let (here, all) = (names(game, mine)?, names(game, theirs)?);
    let mut out = Vec::new();
    for name in all.iter().filter(|n| !n.is_empty()) {
        let files: BTreeSet<String> = files_of(name).into_iter().map(|f| f.0).collect();
        let (own, rest) = std::mem::take(theirs).into_iter().partition::<Vec<_>, _>(|l| files.contains(&l.record.file));
        *theirs = rest;
        if !own.iter().any(|l| l.stored.is_some() && l.record.part.is_none() && objects_of(&l.record.file).is_some()) {
            return Err(format!("its new level {name} is not in the file. Whoever made it has to share the mod again with a newer DQXI Studio"));
        }
        let title = titles[name].as_str().filter(|t| !t.is_empty()).unwrap_or(name).to_string();
        out.push(NewLevel { name: name.clone(), title, files: own.into_iter().filter(|l| l.stored.is_some() && l.record.part.is_none()).collect() });
    }
    let same_files = |l: &NewLevel| l.files.iter().all(|f| std::fs::read(root.join("mod/romfs").join(&f.record.file)).ok().as_ref() == f.stored.as_ref());
    if all == here && out.iter().all(same_files) {
        return Ok((Vec::new(), true));
    }
    let mut taken: BTreeSet<String> = here.into_iter().chain(all.iter().cloned()).collect();
    for l in &mut out {
        let in_use = |n: &str| files_of(n).iter().any(|(f, _)| ["game_data/romfs", "mod/romfs"].iter().any(|d| root.join(d).join(f).exists()));
        if !in_use(&l.name) {
            continue;
        }
        let new = rows::free_name(&l.name, |n| taken.contains(n) || in_use(n))?;
        taken.insert(new.clone());
        rename(l, &new)?;
        let at = theirs.iter_mut().find(|r| r.record.same_part(&Record::new(LEVEL_MAP.0, Some(LEVEL_MAP.1), None)));
        let edit = at.and_then(|r| r.record.edits.iter_mut().find(|e| e.row.is_some() && e.now.as_ref().and_then(|v| v.as_str()) == Some(l.name.as_str())));
        let edit = edit.ok_or_else(|| format!("its new level {} has the name of a level in your mod", l.name))?;
        edit.now = Some(new.clone().into());
        if l.title == l.name {
            l.title = new.clone();
        }
        l.name = new;
    }
    Ok((out, false))
}

fn rename(l: &mut NewLevel, new: &str) -> Result<(), String> {
    for (file, parts) in files_of(&l.name) {
        for f in l.files.iter_mut().filter(|f| f.record.file == file) {
            f.record.file = file.replace(&l.name, new);
            f.record.stored = f.record.stored.as_ref().map(|s| s.replace(&l.name, new));
            if let Some(d) = f.stored.as_mut().filter(|_| parts) {
                *d = pack::rename_members(d, &l.name, new)?;
            }
        }
    }
    Ok(())
}

/// The game's level this one was made from, as far as its objects say: in the same area, the closest one.
pub(crate) fn donor_of(root: &Path, l: &NewLevel) -> Option<String> {
    let dir = |kind: &str| root.join("game_data/packs").join(kind);
    let new: Vec<(&str, Vec<u8>)> = l
        .files
        .iter()
        .filter_map(|f| {
            let p = Pack::parse(f.stored.as_ref()?).ok()?;
            let m = objects_of(&f.record.file)?;
            Some((m, p.data(p.entries.iter().find(|e| e.name == m)?).to_vec()))
        })
        .collect();
    let own: BTreeSet<String> = rows::new_levels(root).into_iter().collect();
    let all: Vec<String> = std::fs::read_dir(dir("level3d")).ok()?.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| !own.contains(n) && *n != l.name).collect();
    let near = |k: usize| all.iter().filter(|n| n.get(..k).is_some_and(|h| l.name.starts_with(h))).collect::<Vec<_>>();
    let list = [5, 4, 1].into_iter().map(near).find(|v| !v.is_empty())?;
    let far = |name: &&String| -> usize {
        let one = |(m, now): &(&str, Vec<u8>)| {
            let was = std::fs::read(dir(m.trim_end_matches(".bxon")).join(name).join(m)).unwrap_or_default();
            was.iter().zip(now).filter(|(a, b)| a != b).count() + 4 * was.len().abs_diff(now.len())
        };
        new.iter().map(one).sum::<usize>() * 2 + usize::from(name.chars().last() != l.name.chars().last())
    };
    list.into_iter().min_by_key(far).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything that counts as the number of a level in the game's scripts is one, and it can be changed.
    #[test]
    fn levels_in_the_games_scripts() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game_data/packs/script");
        let (mut files, mut known) = (Vec::new(), Vec::new());
        crate::game_version::walk_files(&dir, &mut files);
        for p in files.iter().filter(|p| p.extension().is_some_and(|e| e == "cnut")) {
            let f = script(&std::fs::read(p).unwrap()).unwrap();
            let mut out = (Vec::new(), 0);
            script_numbers(&f, &(0..1), &mut out);
            known.extend(out.0);
        }
        if files.is_empty() {
            return;
        }
        assert!(known.len() > 500, "{}", known.len());
        assert!(known.iter().all(|v| *v < 1454 || *v == 0xFFFF), "{:?}", known.iter().filter(|v| **v >= 1454).collect::<Vec<_>>());
    }
}
