//! New entries when two mods are put together. Both may have added items: then the other mod's get the next free numbers,
//! and what uses them (shops, drops, recipes...) is changed to these. An entry that both changed can be kept twice in the
//! same way. The game's code holds how many entries there are; that follows from the tables, nobody has to choose it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use crate::edits::{self, CODE, Edit, Loaded, Names, Record};
use crate::merge::places;
use crate::merge_levels;
use crate::pack::Pack;
use crate::table::{Schemas, Table, Val};
use crate::table_extend as rows;

/// Tables with one row for the same thing: they always have the same number of rows.
const SPACES: [(&str, &[(&str, &str)]); 4] = [("item", rows::ITEM_TABLES), ("monster", rows::MONSTER_TABLES), ("map", rows::MAP_TABLES), ("chest", rows::CHEST_TABLES)];
/// Those with names, which the editor lists.
const NAMED: [&str; 2] = ["item", "monster"];
const NONE: usize = 0xFFFF;

pub(crate) fn tables(space: &str) -> &'static [(&'static str, &'static str)] {
    SPACES.iter().find(|(s, _)| *s == space).map_or(&[], |(_, t)| t)
}

pub(crate) fn space_of(r: &Record) -> Option<&'static str> {
    let part = r.part.as_deref().filter(|_| r.inner.is_none())?;
    SPACES.iter().find(|(_, t)| t.contains(&(r.file.as_str(), part))).map(|(s, _)| *s)
}

/// The first table of its space, which has the names.
pub(crate) fn is_first(r: &Record) -> bool {
    space_of(r).is_some_and(|s| tables(s)[0] == (r.file.as_str(), r.part.as_deref().unwrap_or("")))
}

fn is_part(l: &Loaded, (file, part): (&str, &str)) -> bool {
    l.record.file == file && l.record.part.as_deref() == Some(part) && l.record.inner.is_none()
}

/// The game's own tables.
pub(crate) struct Game<'a> {
    root: &'a Path,
    names: Names,
    parts: HashMap<(String, String), Vec<u8>>,
}

impl Game<'_> {
    pub fn new(root: &Path) -> Game<'_> {
        Game { root, names: Names::load(root), parts: HashMap::new() }
    }

    pub fn part(&mut self, (file, part): (&str, &str)) -> Result<Vec<u8>, String> {
        let key = (file.to_string(), part.to_string());
        if !self.parts.contains_key(&key) {
            let data = std::fs::read(self.root.join("game_data/romfs").join(file)).map_err(|e| format!("{file}: {e}"))?;
            let pack = Pack::parse(&data)?;
            for e in pack.entries.iter().filter(|e| [".bxon", ".cnut"].iter().any(|x| e.name.ends_with(x))) {
                self.parts.insert((file.to_string(), e.name.clone()), pack.data(e).to_vec());
            }
        }
        self.parts.get(&key).cloned().ok_or_else(|| format!("{file} has no {part}"))
    }

    /// The table with the edits of `list`.
    pub fn made(&mut self, list: &[Loaded], at: (&str, &str)) -> Result<Vec<u8>, String> {
        let was = self.part(at)?;
        match list.iter().find(|l| is_part(l, at)) {
            Some(Loaded { stored: Some(d), .. }) => Ok(d.clone()),
            Some(l) => edits::apply(&self.names, &l.record, &was),
            None => Ok(was),
        }
    }

    /// Makes `now` the content of the table in `list`.
    pub fn put(&mut self, list: &mut Vec<Loaded>, at: (&str, &str), now: &[u8]) -> Result<(), String> {
        let was = self.part(at)?;
        let new = (was != now).then(|| edits::describe_part(&self.names, Record::new(at.0, Some(at.1), None), &was, now));
        match (list.iter().position(|l| is_part(l, at)), new) {
            (Some(i), Some(new)) => list[i] = new,
            (Some(i), None) => _ = list.remove(i),
            (None, new) => list.extend(new),
        }
        Ok(())
    }

    pub fn count(&mut self, space: &str) -> Result<usize, String> {
        Ok(rows::geometry(&self.part(tables(space)[0])?)?.0)
    }

    /// The number of a level of the game.
    pub fn level_row(&mut self, name: &str) -> Option<usize> {
        let d = self.part(tables("map")[0]).ok()?;
        (0..rows::geometry(&d).ok()?.0).find(|r| crate::level_write::level_map_row_name(&d, *r).as_deref() == Some(name))
    }

    /// Spaces that `list` makes bigger, and their number of entries.
    fn grown(&mut self, list: &[Loaded]) -> Result<Vec<(&'static str, u32)>, String> {
        let mut out = Vec::new();
        for (space, tables) in SPACES {
            let could = |l: &Loaded| l.stored.is_some() || l.record.size.is_some() || l.record.edits.iter().any(|e| e.add_row.is_some());
            if !list.iter().any(|l| space_of(&l.record) == Some(space) && could(l)) {
                continue;
            }
            let n = self.count(space)?;
            let mut counts = BTreeSet::new();
            for t in tables {
                counts.insert(rows::geometry(&self.made(list, *t)?)?.0);
            }
            if counts.len() > 1 {
                return Err(format!("the tables of the new {}s do not belong together", word(space)));
            }
            out.extend(counts.into_iter().filter(|c| *c > n).map(|c| (space, c as u32)));
        }
        Ok(out)
    }

    /// The text of a row's name, as it is in an edit.
    fn name(&mut self, list: &[Loaded], space: &str, row: usize) -> Option<String> {
        let at = tables(space)[0];
        let edit = list.iter().find(|l| is_part(l, at)).and_then(|l| l.record.edits.iter().find(|e| e.row == Some(row) && e.field.as_deref() == Some("name")));
        if let Some(t) = edit.and_then(|e| e.now.as_ref()?.as_str()) {
            return Some(t.to_string());
        }
        let data = self.part(at).ok()?;
        edits::shown_text(&places(&data).ok()?.get(&format!("row[{row}].0"))?.raw).as_str().map(str::to_string)
    }
}

/// "item", "monster", "level", "chest"
pub fn word(space: &str) -> &str {
    if space == "map" { "level" } else { space }
}

pub(crate) fn new_rows(list: &[Loaded], space: &str) -> usize {
    list.iter().filter(|l| space_of(&l.record) == Some(space)).map(|l| l.record.edits.iter().filter(|e| e.add_row.is_some()).count()).max().unwrap_or(0)
}

/// Entries of both mods can be kept: every change of these tables is known value by value. A level or chest of the game is
/// there once, so only new ones of them can be added.
pub(crate) fn can_keep_both(space: &str, new: bool, lists: [&[Loaded]; 2]) -> bool {
    let known = |l: &Loaded| l.stored.is_none() && l.record.size.is_none() && l.record.edits.iter().all(|e| e.at.is_none());
    (new || NAMED.contains(&space)) && lists.iter().all(|list| list.iter().filter(|l| space_of(&l.record) == Some(space)).all(known))
}

/// The name of an entry that has none in its own table.
pub(crate) fn names(game: &mut Game, hunks: &mut [edits::Hunk], theirs: &[Loaded]) {
    for h in hunks.iter_mut().filter(|h| h.name.starts_with("Entry ")) {
        if let (Some(space), Some(row)) = (h.space, h.row)
            && let Some(n) = game.name(theirs, space, row)
        {
            h.name = format!("{} (entry {row})", n.split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }
}

/// Leaves out all new entries of this kind.
pub(crate) fn drop_new(list: &mut Vec<Loaded>, space: &str) {
    let n = first_new(space);
    for l in list.iter_mut().filter(|l| space_of(&l.record) == Some(space) && l.stored.is_none()) {
        l.record.edits.retain(|e| e.add_row.is_none() && e.row.is_none_or(|r| r < n));
    }
    list.retain(|l| l.stored.is_some() || !l.record.edits.is_empty());
}

pub(crate) fn first_new(space: &str) -> usize {
    rows::space_count(space) as usize
}

/// Kinds of new entries that are the same things in both mods. Two chests can look the same and be two.
pub(crate) fn same(mine: &[Loaded], theirs: &[Loaded]) -> Vec<&'static str> {
    let of = |list: &[Loaded], space: &str| list.iter().filter(|l| space_of(&l.record) == Some(space)).cloned().collect::<Vec<_>>();
    let level = |l: &&Loaded| ["level3d/", "level2d/"].iter().any(|d| l.record.file.starts_with(d));
    let same_levels = || theirs.iter().filter(level).all(|l| mine.contains(l));
    let same = |s: &&str| new_rows(theirs, s) > 0 && of(mine, s) == of(theirs, s);
    NAMED.into_iter().chain(["chest"]).filter(same).filter(|s| *s != "chest" || same_levels()).collect()
}

/// What is in the new chests of a mod, and the titles of its new levels, for the lines about them.
pub(crate) fn tell(game: &mut Game, hunks: &mut [edits::Hunk], lists: [&[Loaded]; 2], titles: [Vec<String>; 2]) {
    let some = |all: Vec<String>| {
        let more = all.len().saturating_sub(5);
        let text = all.into_iter().take(5).collect::<Vec<_>>().join(", ");
        if more > 0 { format!("{text} and {more} more") } else { text }
    };
    for h in hunks.iter_mut().filter(|h| h.new) {
        let Some(line) = h.lines.first_mut() else { continue };
        for (i, side) in [&mut line.mine, &mut line.theirs].into_iter().enumerate().filter(|(_, s)| s.is_some()) {
            let text = match h.space {
                Some("map") => some(titles[i].clone()),
                Some("chest") => some(chests(game, lists[i]).unwrap_or_default()),
                _ => continue,
            };
            if !text.is_empty() {
                *side = Some(text);
            }
        }
    }
}

/// "3 Medicinal herb", "500 gold"
fn chests(game: &mut Game, list: &[Loaded]) -> Result<Vec<String>, String> {
    let (n, d) = (game.count("chest")?, game.made(list, tables("chest")[0])?);
    let (total, size, root, _) = rows::geometry(&d)?;
    let mut out = Vec::new();
    for row in n..total {
        let [item, count, gold, coins] = [0, 2, 4, 6].map(|o| u16::from_le_bytes([d[root + row * size + o], d[root + row * size + o + 1]]) as usize);
        let name = if item == NONE { None } else { game.name(list, "item", item) };
        // without the game's own signs, such as the one for "the"
        let name = name.map(|t| t.chars().filter(|c| !('\u{e000}'..='\u{f8ff}').contains(c)).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" "));
        out.push(match name {
            Some(t) if count > 1 => format!("{count} {t}"),
            Some(t) => t,
            None if item != NONE => format!("item {item}"),
            None if gold > 0 => format!("{gold} gold"),
            None if coins > 0 => format!("{coins} casino coins"),
            None => "empty".into(),
        });
    }
    Ok(out)
}

/// Leaves out what only says how many entries there are. [`grow`] puts it in again.
pub(crate) fn strip(game: &mut Game, list: &mut Vec<Loaded>) -> Result<(), String> {
    let grown = game.grown(list)?;
    if grown.is_empty() {
        return Ok(());
    }
    if grown.iter().any(|(s, _)| *s == "item") && list.iter().any(|l| is_part(l, rows::ITEM_ORDER)) {
        let (was, now) = (order(&game.part(rows::ITEM_ORDER)?)?, order(&game.made(list, rows::ITEM_ORDER)?)?);
        if now.starts_with(&was) && now[was.len()..].iter().enumerate().all(|(i, r)| *r as usize == was.len() + i) {
            list.retain(|l| !is_part(l, rows::ITEM_ORDER));
        }
    }
    let Some(i) = list.iter().position(|l| l.record.file == CODE && l.stored.is_none() && l.record.size.is_none()) else { return Ok(()) };
    let code = std::fs::read(edits::game_path(game.root, CODE)).map_err(|e| e.to_string())?;
    let (now, counted) = (edits::apply_bytes(&list[i].record, &code)?, rows::grown_code(&code, &grown)?);
    list[i].record.edits.retain(|e| {
        let Some(at) = e.range().map(|r| r.start & !3) else { return true };
        let of = |c: &[u8]| c.get(at..at + 4).map(<[u8]>::to_vec);
        of(&counted) == of(&code) || of(&now) != of(&counted)
    });
    if list[i].record.edits.is_empty() {
        list.remove(i);
    }
    Ok(())
}

/// Item rows in the order of the bag.
fn order(d: &[u8]) -> Result<Vec<u16>, String> {
    let at = |o: usize| d.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize).ok_or("the item order is damaged");
    let (n, start) = (at(0x20)?, 0x24 + at(0x24)?);
    Ok(d.get(start..start + n * 2).ok_or("the item order is damaged")?.chunks(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect())
}

/// The mods as they were compared.
pub(crate) struct Before<'a> {
    pub mine: &'a [Loaded],
    pub theirs: &'a [Loaded],
    /// kinds of entries whose new ones are the same in both
    pub same: &'a [&'static str],
    /// files of the levels that this mod added
    pub levels: &'a [String],
}

/// `mine` and `theirs` are what is left of both after the choices. Afterwards `theirs` has its new entries behind the ones
/// of this mod. `both`: entries (space, row) that stay as they are here and come in a second time as the other mod's.
pub(crate) fn renumber(game: &mut Game, before: &Before, mine: &mut Vec<Loaded>, theirs: &mut Vec<Loaded>, both: &BTreeSet<(&'static str, usize)>) -> Result<(), String> {
    let mut plans = Vec::new();
    for (space, _) in SPACES.into_iter().filter(|(s, _)| !before.same.contains(s)) {
        let copies: Vec<usize> = both.iter().filter(|(s, _)| *s == space).map(|(_, r)| *r).collect();
        let (all_mine, all_theirs) = (new_rows(before.mine, space), new_rows(before.theirs, space));
        if copies.is_empty() && all_mine + all_theirs == 0 {
            continue;
        }
        let n = game.count(space)?;
        let (a, b) = (new_rows(mine, space), new_rows(theirs, space));
        let mut to: BTreeMap<usize, usize> = (0..b).map(|k| (n + k, n + a + k)).collect();
        for (j, row) in copies.iter().enumerate() {
            copy(game, before, theirs, space, *row, n + b + j)?;
            let level = if space == "item" { forged(game, before.theirs, *row)? } else { 0 };
            if level > 0 && !(1..=level).all(|k| j >= k && copies[j - k] + k == *row) {
                // it would be the "+2" of another item
                let edits = theirs.iter_mut().filter(|l| is_part(l, tables(space)[0])).flat_map(|l| [&mut l.record.edits]);
                for list in edits {
                    list.retain(|e| e.row != Some(n + b + j) || e.field.as_deref() != Some("upgrade_level"));
                    list.push(Edit { row: Some(n + b + j), field: Some("upgrade_level".into()), now: Some(0.into()), ..Default::default() });
                }
            }
            to.insert(*row, n + a + b + j);
        }
        plans.push((space, n, a, to, all_mine > a));
    }
    // while the numbers in both lists still fit the tables they are in
    for (space, n, _, to, mine_gone) in &plans {
        point(game, theirs, space, *n, to)?;
        merge_levels::point(game, theirs, space, *n, to, &[])?;
        if *mine_gone {
            point(game, mine, space, *n, &BTreeMap::new())?;
            merge_levels::point(game, mine, space, *n, &BTreeMap::new(), before.levels)?;
        }
    }
    for (space, n, a, _, _) in plans {
        for e in theirs.iter_mut().filter(|l| space_of(&l.record) == Some(space)).flat_map(|l| &mut l.record.edits) {
            for r in [&mut e.add_row, &mut e.copy_of, &mut e.row].into_iter().flatten().filter(|r| **r >= n) {
                *r += a;
            }
        }
    }
    Ok(())
}

/// How often an item is forged: 2 for a "+2", which the game takes for the second one behind its plain item.
fn forged(game: &mut Game, list: &[Loaded], row: usize) -> Result<usize, String> {
    let d = game.made(list, tables("item")[0])?;
    let (_, size, root, _) = rows::geometry(&d)?;
    Ok(d.get(root + row * size + 0x10).map_or(0, |b| *b as usize))
}

/// Entry `new` of the other mod: `row` as its author changed it.
fn copy(game: &mut Game, before: &Before, theirs: &mut Vec<Loaded>, space: &str, row: usize, new: usize) -> Result<(), String> {
    for (k, at) in tables(space).iter().enumerate() {
        let mut add = vec![Edit { add_row: Some(new), copy_of: Some(row), ..Default::default() }];
        let own: Vec<&Edit> = before.theirs.iter().filter(|l| is_part(l, *at)).flat_map(|l| &l.record.edits).filter(|e| e.row == Some(row)).collect();
        add.extend(own.into_iter().map(|e| Edit { row: Some(new), ..e.clone() }));
        if k == 0 {
            let name = |g: &mut Game, l: &[Loaded]| g.name(l, space, row).unwrap_or_default();
            let (m, t) = (name(game, before.mine), name(game, before.theirs));
            if m == t {
                add.retain(|e| e.field.as_deref() != Some("name"));
                add.push(Edit { row: Some(new), field: Some("name".into()), now: Some(format!("{t} 2").into()), ..Default::default() });
                let label = format!("{t} 2").split_whitespace().collect::<Vec<_>>().join(" ");
                add.iter_mut().filter(|e| e.row.is_some()).for_each(|e| e.name = Some(label.clone()));
            }
        }
        let i = theirs.iter().position(|l| is_part(l, *at)).unwrap_or_else(|| {
            theirs.push(Loaded { record: Record::new(at.0, Some(at.1), None), stored: None });
            theirs.len() - 1
        });
        theirs[i].record.edits.extend(add);
    }
    Ok(())
}

fn u32_at(d: &[u8], o: usize) -> usize {
    d.get(o..o + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
}

/// Values of a row that are the number of an item, monster or level: their offsets, and lists (count, pointer).
type Uses = (&'static str, &'static str, &'static str, &'static [usize], Option<(usize, usize)>);

/// Checked against all rows of the game: every value is an entry or 65535.
const USES: &[Uses] = &[
    ("item", "fieldcmn.pack", "shop.bxon", &[2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24, 26, 28, 30, 32, 34, 36, 38, 40, 42, 44, 46, 48], None),
    ("item", "fieldcmn.pack", "fixed_drop_param.bxon", &[0], None),
    ("item", "fieldcmn.pack", "glitter_drop_param.bxon", &[0], None),
    ("item", "gamecmn.pack", "enemy_battle.bxon", &[202, 204], None),
    ("item", "gamecmn.pack", "quest_param.bxon", &[0, 18, 20, 22], None),
    ("item", "gamecmn.pack", "recipe.bxon", &[0, 4, 8, 12], Some((0x18, 0x1C))),
    ("item", "gamecmn.pack", "recipebook.bxon", &[8], None),
    ("monster", "gamecmn.pack", "quest_param.bxon", &[12, 14], None),
    ("monster", "gamecmn.pack", "encount_table.bxon", &[0, 10, 20, 30, 40, 50, 60, 66, 72, 78, 84], None),
    ("monster", "gamecmn.pack", "scenario_battle.bxon", &[], Some((0, 4))),
    // other versions of the level, and the ones whose rooms it shows
    ("map", "syscmn.pack", "level_map.bxon", &[8, 10, 12, 14, 16], None),
    ("map", "gamecmn.pack", "quest_ui_param.bxon", &[40, 42], None),
];

/// (row, number in the row) -> position
fn uses(u: &Uses, d: &[u8]) -> Result<BTreeMap<(usize, usize), usize>, String> {
    let (n, size, root, _) = rows::geometry(d)?;
    let mut out = BTreeMap::new();
    for r in 0..n {
        let at = root + r * size;
        let mut list: Vec<usize> = u.3.iter().map(|o| at + o).collect();
        if let Some((count, pointer)) = u.4 {
            let to = at + pointer + u32_at(d, at + pointer);
            list.extend((0..u32_at(d, at + count).min(64)).map(|i| to + i * 4));
        }
        out.extend(list.into_iter().enumerate().filter(|(_, p)| p + 2 <= d.len()).map(|(k, p)| ((r, k), p)));
    }
    Ok(out)
}

/// Changes the numbers of entries in all tables that `list` edits. One that is not there any more gets the game's value.
fn point(game: &mut Game, list: &mut Vec<Loaded>, space: &str, n: usize, to: &BTreeMap<usize, usize>) -> Result<(), String> {
    for u in USES.iter().filter(|u| u.0 == space) {
        let at = (u.1, u.2);
        if !list.iter().any(|l| is_part(l, at)) {
            continue;
        }
        let (was, mut now) = (game.part(at)?, game.made(list, at)?);
        let value = |d: &[u8], p: usize| u16::from_le_bytes([d[p], d[p + 1]]) as usize;
        let old: BTreeMap<_, usize> = uses(u, &was)?.into_iter().map(|(k, p)| (k, value(&was, p))).collect();
        let mut changed = false;
        for (k, p) in uses(u, &now)? {
            let v = value(&now, p);
            let game_value = old.get(&k).copied();
            if v == NONE || game_value == Some(v) {
                continue;
            }
            let new = match to.get(&v) {
                Some(new) => *new,
                None if v >= n => game_value.unwrap_or(NONE),
                None => v,
            };
            now[p..p + 2].copy_from_slice(&(new as u16).to_le_bytes());
            changed |= new != v;
        }
        if changed {
            game.put(list, at, &now)?;
        }
    }
    Ok(())
}

/// Parts of the other mod that may name one of its new entries in a way that is not known.
pub(crate) fn unclear(game: &mut Game, list: &[Loaded]) -> Vec<String> {
    let mut out = BTreeSet::new();
    for (space, _) in SPACES {
        let (Ok(n), b) = (game.count(space), new_rows(list, space)) else { continue };
        let level = |l: &Loaded| ["level3d/", "level2d/"].iter().any(|d| l.record.file.starts_with(d));
        for l in list.iter().filter(|l| l.record.file != CODE && space_of(&l.record).is_none() && !is_part(l, rows::ITEM_ORDER) && !level(l)) {
            if space == "map" && merge_levels::is_script(&l.record) {
                if b > 0 && merge_levels::script_is_unclear(game, list, &l.record, &(n..n + b)) {
                    out.insert(l.record.path().trim_end_matches(".json").to_string());
                }
                continue;
            }
            let known = USES.iter().any(|u| u.0 == space && is_part(l, (u.1, u.2)));
            let named = |e: &Edit| match (&e.now, &e.kind) {
                (Some(serde_json::Value::Number(v)), _) => v.as_u64().is_some_and(|v| [v & 0xFFFF, v >> 16].iter().any(|h| (n..n + b).contains(&(*h as usize)))),
                (Some(_), None) if e.at.is_some() => e.new_bytes().is_some_and(|d| d.chunks_exact(2).any(|c| (n..n + b).contains(&(u16::from_le_bytes([c[0], c[1]]) as usize)))),
                _ => false,
            };
            if !known && b > 0 && l.record.edits.iter().any(named) {
                out.insert(l.record.path().trim_end_matches(".json").to_string());
            }
        }
    }
    out.into_iter().collect()
}

/// After both lists are one: every item its own id, the bag's order with all items, and the numbers in the game's code.
pub(crate) fn grow(game: &mut Game, all: &mut Vec<Loaded>) -> Result<(), String> {
    let grown = game.grown(all)?;
    for (space, most) in [("item", crate::save_ext::CAPACITY), ("chest", crate::save_ext::TREASURE_CAPACITY)] {
        if grown.iter().any(|(s, n)| *s == space && *n > most) {
            return Err(format!("both mods together have more new {}s than a save can hold", word(space)));
        }
    }
    if let Some((_, count)) = grown.iter().find(|(s, _)| *s == "item") {
        let (at, n) = (rows::ITEM_TABLES[0], game.count("item")?);
        let mut t = Table::new(&Schemas::load(game.root)?, "syscmn/item.json", game.made(all, at)?)?;
        let id = t.field("id")?.clone();
        let mut ids = (0..n).map(|r| t.read(r, &id).map(|v| v.as_i64())).collect::<Result<BTreeSet<i64>, _>>()?;
        let mut changed = false;
        for r in n..t.len() {
            if !ids.insert(t.read(r, &id)?.as_i64()) {
                let fresh = ids.last().map_or(0, |v| v + 1);
                t.write(r, &id, &Val::Int(fresh))?;
                ids.insert(fresh);
                changed = true;
            }
        }
        if changed {
            let now = std::mem::take(&mut t.raw);
            game.put(all, at, &now)?;
        }
        let mut data = game.made(all, rows::ITEM_ORDER)?;
        let mut list = order(&data)?;
        let there: BTreeSet<u16> = list.iter().copied().collect();
        list.extend((0..*count as u16).filter(|r| !there.contains(r)));
        list.retain(|r| (*r as u32) < *count);
        let start = 0x24 + u32_at(&data, 0x24);
        data.truncate(start);
        data.extend(list.iter().flat_map(|r| r.to_le_bytes()));
        data[0x20..0x24].copy_from_slice(&(list.len() as u32).to_le_bytes());
        game.put(all, rows::ITEM_ORDER, &data)?;
    }
    if !grown.is_empty() {
        let code = edits::code_of(game.root, all)?;
        let new = rows::grown_code(&code, &grown).map_err(|e| format!("the new entries need room in the game's code, and another change is there: {e}"))?;
        edits::set_code(game.root, all, &new)?;
    }
    Ok(())
}

/// New rows of `all`, for the editor's list of them: (space, row, name, made from).
pub(crate) fn added(all: &[Loaded]) -> Vec<(&'static str, usize, String, usize)> {
    let mut out = Vec::new();
    for l in all.iter().filter(|l| is_first(&l.record)) {
        let space = space_of(&l.record).unwrap_or("");
        for e in l.record.edits.iter().filter(|_| NAMED.contains(&space)) {
            if let (Some(row), Some(from)) = (e.add_row, e.copy_of) {
                let name = l.record.edits.iter().find(|x| x.row == Some(row) && x.name.is_some()).and_then(|x| x.name.clone());
                out.push((space, row, name.unwrap_or_default(), from));
            }
        }
    }
    out
}
