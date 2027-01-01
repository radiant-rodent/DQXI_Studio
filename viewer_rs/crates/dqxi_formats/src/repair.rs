//! Repairs of what older versions of the editor made: new levels that are black in 2D, and new items that are still
//! forged like the item they were made from.

use crate::json::Py;
use crate::pack::Pack;
use crate::table::{Schemas, Table, Val};
use crate::table_extend::{self as rows, geometry};
use crate::{edits, modfs};
use std::path::Path;

const SYSCMN: &str = "syscmn.pack";
const LEVELS: &str = "level_map.bxon";
const ITEMS: &str = "item.bxon";
/// The row of the level whose 2D map is shown, in a row of `level_map`.
const MAP_2D: usize = 0x0E;

fn member(root: &Path, top: &str, name: &str) -> Option<Vec<u8>> {
    let p = Pack::parse(&std::fs::read(root.join(top).join("romfs").join(SYSCMN)).ok()?).ok()?;
    p.entries.iter().find(|e| e.name == name).map(|e| p.data(e).to_vec())
}

fn stage(root: &Path, name: &str, data: &[u8]) -> Result<(), String> {
    let from = root.join("mod/romfs").join(SYSCMN);
    let to = edits::new_backup(root).join("mod/romfs").join(SYSCMN);
    std::fs::create_dir_all(to.parent().unwrap_or(root)).map_err(|e| e.to_string())?;
    std::fs::copy(from, to).map_err(|e| e.to_string())?;
    modfs::stage_member(root, SYSCMN, name, data, &root.join("mod"), None).map(|_| ())
}

/// Lets the new levels of this project that have no 2D map show the one of the level they were made from. Returns
/// their names.
pub fn levels_2d(root: &Path) -> Result<Vec<String>, String> {
    let doc = rows::registry(root);
    let maps = doc.get("maps").and_then(Py::as_list).unwrap_or(&[]);
    if maps.is_empty() {
        return Ok(Vec::new());
    }
    let Some(mut d) = member(root, "mod", LEVELS) else { return Ok(Vec::new()) };
    let (_, size, at, _) = geometry(&d)?;
    let has_2d = |top: &str, level: &str| root.join(top).join("romfs/2d/bg").join(format!("{level}.pack")).is_file();
    let mut done = Vec::new();
    // in the order they were made: one may be a copy of another new one
    for m in maps {
        let text = |k: &str| m.get(k).and_then(Py::as_str).unwrap_or("");
        let (name, donor) = (text("name"), text("donor"));
        let (Ok(row), Ok(from)) = (rows::row_of_name(&d, name), rows::row_of_name(&d, donor)) else { continue };
        let shown = |row: usize| at + row * size + MAP_2D;
        let value = |d: &[u8], row: usize| u16::from_le_bytes([d[shown(row)], d[shown(row) + 1]]);
        if value(&d, row) != 0xFFFF || has_2d("mod", name) {
            continue;
        }
        let map = match value(&d, from) {
            0xFFFF if has_2d("game_data", donor) => from as u16,
            0xFFFF => continue,
            other => other,
        };
        d[shown(row)..shown(row) + 2].copy_from_slice(&map.to_le_bytes());
        done.push(name.to_string());
    }
    if !done.is_empty() {
        stage(root, LEVELS, &d)?;
    }
    Ok(done)
}

/// A new item that the game shows with the name of another one.
#[derive(Clone, Debug, PartialEq)]
pub struct Forged {
    pub row: usize,
    pub name: String,
    /// 1 to 3
    pub level: usize,
    /// the item whose name it has in the game
    pub shown_as: usize,
    /// its name in the item table
    pub shown_name: String,
}

const KEPT: &str = "forge_kept";

fn kept(doc: &Py) -> Vec<Py> {
    doc.get(KEPT).and_then(Py::as_list).map(<[Py]>::to_vec).unwrap_or_default()
}

fn entry(row: usize, level: usize) -> Py {
    Py::List(vec![Py::Int(row as i64), Py::Int(level as i64)])
}

/// New items with a forge level that do not stand behind their own plain item, without those the user wants like that.
pub fn forged_items(root: &Path) -> Result<Vec<Forged>, String> {
    let (Some(now), Some(game)) = (member(root, "mod", ITEMS), member(root, "game_data", ITEMS)) else { return Ok(Vec::new()) };
    if now == game {
        return Ok(Vec::new());
    }
    let schemas = Schemas::load(root)?;
    let (now, game) = (Table::new(&schemas, "syscmn/item.json", now)?, Table::new(&schemas, "syscmn/item.json", game)?);
    let int = |t: &Table, row: usize, f: &str| t.value(row, f).map(|v| v.as_i64());
    let name = |row: usize| now.value(row, "name").map(|v| v.text());
    let kept = kept(&rows::registry(root));
    let mut out = Vec::new();
    for row in 0..now.len() {
        // one of the game's empty entries can be a new item, too
        if row < game.len() && (int(&game, row, "id")? != 0 || int(&now, row, "id")? == 0) {
            continue;
        }
        let level = int(&now, row, "upgrade_level")?.max(0) as usize;
        if level == 0 || level > row || kept.contains(&entry(row, level)) {
            continue;
        }
        let own = name(row)?;
        let mut family = true;
        for k in 1..=level {
            family &= int(&now, row - k, "upgrade_level")? == (level - k) as i64 && name(row - k)? == own;
        }
        if !family {
            out.push(Forged { row, name: own, level, shown_as: row - level, shown_name: name(row - level)? });
        }
    }
    Ok(out)
}

/// Makes the items in `plain` plain ones, and remembers that those in `keep` are meant to be forged.
pub fn answer_forged(root: &Path, plain: &[Forged], keep: &[Forged]) -> Result<(), String> {
    if !plain.is_empty() {
        let now = member(root, "mod", ITEMS).ok_or("the mod has no item table")?;
        let mut t = Table::new(&Schemas::load(root)?, "syscmn/item.json", now)?;
        let f = t.field("upgrade_level")?.clone();
        for i in plain {
            t.write(i.row, &f, &Val::Int(0))?;
        }
        stage(root, ITEMS, &t.raw)?;
    }
    if !keep.is_empty() {
        let mut doc = rows::registry(root);
        let mut list = kept(&doc);
        list.extend(keep.iter().map(|i| entry(i.row, i.level)));
        doc.set(KEPT, Py::List(list));
        rows::save_registry(root, &doc)?;
    }
    Ok(())
}
