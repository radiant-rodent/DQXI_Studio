//! What the mod changes in the rows of a table, by comparing the values of the game's table with the mod's. The edit files
//! ([`crate::edits`]) only know bytes in some tables; people want to read "level 59 -> 6".

use std::collections::BTreeMap;
use std::path::Path;

use crate::edits::Loaded;
use crate::json::Py;
use crate::pack::Pack;
use crate::table::{Schemas, Table, Val, width};
use crate::table_extend as rows;

#[derive(Clone, Debug, PartialEq)]
pub struct Value {
    pub field: String,
    /// `None` when the value cannot be shown (a list of numbers)
    pub was: Option<String>,
    pub now: Option<String>,
}

/// A row that differs from the game's, or a new one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub row: usize,
    /// not in the game's table; `copy_of` when it is known which row it was made from
    pub new: bool,
    pub copy_of: Option<usize>,
    pub values: Vec<Value>,
    /// changed places without a known name
    pub unknown: usize,
    /// the edits of the record that make this row
    pub edits: Vec<usize>,
    /// one of the edits also reaches into another row
    pub shared: bool,
}

fn table_name(file: &str, part: &str) -> String {
    format!("{}/{}.json", file.trim_end_matches(".pack"), part.trim_end_matches(".bxon"))
}

fn part_of(root: &Path, file: &str, part: &str) -> Option<Vec<u8>> {
    let data = std::fs::read(root.join(file)).ok()?;
    let p = Pack::parse(&data).ok()?;
    p.entries.iter().find(|e| e.name == part).map(|e| p.data(e).to_vec())
}

/// The changed rows of a table; `None` when the record is no table or was not understood.
pub fn changed(root: &Path, schemas: &Schemas, l: &Loaded) -> Option<Vec<Row>> {
    let r = &l.record;
    let part = r.part.as_deref().filter(|p| p.ends_with(".bxon") && r.inner.is_none())?;
    let was = part_of(&root.join("game_data/romfs"), &r.file, part)?;
    let now = part_of(&root.join("mod/romfs"), &r.file, part)?;
    compare(schemas, &table_name(&r.file, part), was, now, l)
}

fn compare(schemas: &Schemas, name: &str, was: Vec<u8>, now: Vec<u8>, l: &Loaded) -> Option<Vec<Row>> {
    let (old_n, size, old_root, _) = rows::geometry(&was).ok()?;
    let (n, new_size, new_root, _) = rows::geometry(&now).ok()?;
    if size != new_size {
        return None;
    }
    let mut pointers = rows::pointer_fields(&was).ok()?;
    pointers.extend(rows::pointer_fields(&now).ok()?);
    let a = Table::new(schemas, name, was).ok()?;
    let b = Table::new(schemas, name, now).ok()?;
    if (a.len(), b.len()) != (old_n, n) || a.rows.first() != Some(&old_root) || b.rows.first() != Some(&new_root) {
        return None;
    }
    let edits = &l.record.edits;
    let mut out = Vec::new();
    for row in 0..n {
        let new = row >= old_n;
        let copy_of = edits.iter().find(|e| e.add_row == Some(row)).and_then(|e| e.copy_of).filter(|r| *r < old_n);
        let mut one = Row { row, new, copy_of, ..Default::default() };
        let span = old_root + row * size..old_root + (row + 1) * size;
        for (i, e) in edits.iter().enumerate() {
            let at = e.range();
            if e.add_row == Some(row) || e.row == Some(row) || at.as_ref().is_some_and(|r| r.start < span.end && span.start < r.end) {
                one.edits.push(i);
                one.shared |= at.is_some_and(|r| r.start < span.start || r.end > span.end);
            }
        }
        let base = if new { copy_of } else { Some(row) };
        let mut known = vec![false; size];
        for f in b.fields() {
            let count = f.spec.get("count").and_then(Py::as_int).unwrap_or(1).max(1) as usize;
            let w = width(&f.kind).unwrap_or(4) * count;
            if f.offset + w > size {
                continue;
            }
            known[f.offset..f.offset + w].fill(true);
            let cell = |t: &Table, r: usize| t.raw.get(t.rows[r] + f.offset..t.rows[r] + f.offset + w).map(<[u8]>::to_vec);
            if count > 1 {
                if base.is_some_and(|r| cell(&a, r) != cell(&b, row)) {
                    one.values.push(Value { field: f.name.clone(), was: None, now: None });
                }
                continue;
            }
            let text = |t: &Table, r: usize| {
                t.read(r, f).ok().map(|v| match v {
                    Val::Float(x) => format!("{}", x as f32),
                    v => v.text().chars().filter(|c| !('\u{e000}'..='\u{f8ff}').contains(c)).collect::<String>(),
                })
            };
            let (x, y) = (base.and_then(|r| text(&a, r)), text(&b, row));
            if x != y {
                one.values.push(Value { field: f.name.clone(), was: x, now: y });
            }
        }
        if let Some(from) = base {
            for word in (0..size).step_by(4).filter(|w| !pointers.contains(w)) {
                let differs = |i: usize| !known[i] && a.raw.get(a.rows[from] + i) != b.raw.get(b.rows[row] + i);
                one.unknown += (word..(word + 4).min(size)).any(differs) as usize;
            }
        }
        if new || !one.values.is_empty() || one.unknown > 0 || !one.edits.is_empty() {
            out.push(one);
        }
    }
    Some(out)
}

/// The names in the mod's own tables, and which 3D model code belongs to what.
#[derive(Clone, Debug, Default)]
pub struct Names {
    pub items: Vec<String>,
    pub monsters: Vec<String>,
    /// the kind of model a monster has -> its first monster
    pub families: BTreeMap<usize, usize>,
    /// "m069c" -> rows of the monsters
    pub monster_models: BTreeMap<String, Vec<usize>>,
    /// "w0131a" and icon names -> row of the item
    pub item_models: BTreeMap<String, usize>,
}

pub fn names(root: &Path, schemas: &Schemas) -> Names {
    let table = |file: &str, part: &str| {
        let data = part_of(&root.join("mod/romfs"), file, part).or_else(|| part_of(&root.join("game_data/romfs"), file, part))?;
        Table::new(schemas, &table_name(file, part), data).ok()
    };
    let mut out = Names::default();
    let words = |t: &Table, r: usize, f: &str| {
        let s = t.value(r, f).map(|v| v.text()).unwrap_or_default();
        let s: String = s.chars().filter(|c| !('\u{e000}'..='\u{f8ff}').contains(c)).collect();
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let int = |t: &Table, r: usize, f: &str| t.value(r, f).map_or(-1, |v| v.as_i64());
    let models = table("gamecmn.pack", "res_model3d.bxon");
    let code = |id: i64, variant: i64| {
        let m = models.as_ref()?;
        let c = words(m, usize::try_from(id).ok().filter(|i| *i < m.len())?, "code");
        (!c.is_empty() && (0..26).contains(&variant)).then(|| format!("{c}{}", (b'a' + variant as u8) as char))
    };
    if let Some(t) = table("syscmn.pack", "item.bxon") {
        for r in 0..t.len() {
            out.items.push(words(&t, r, "name"));
            let icon = words(&t, r, "icon");
            if !icon.is_empty() {
                out.item_models.entry(icon).or_insert(r);
            }
            for f in ["battle_model", "field_model"] {
                if let Some(c) = code(int(&t, r, f), int(&t, r, "model_variant")).filter(|c| !c.starts_with("cha")) {
                    out.item_models.entry(c).or_insert(r);
                }
            }
        }
    }
    let kinds = table("gamecmn.pack", "enemy_category.bxon");
    if let Some(t) = table("gamecmn.pack", "enemy_base.bxon") {
        for r in 0..t.len() {
            out.monsters.push(words(&t, r, "name"));
            let Ok(family) = usize::try_from(int(&t, r, "family_id")) else { continue };
            out.families.entry(family).or_insert(r);
            let at = kinds.as_ref().and_then(|k| Some(*k.rows.get(family)? + 0x96)).unwrap_or(usize::MAX);
            let id = kinds.as_ref().and_then(|k| Some(u16::from_le_bytes([*k.raw.get(at)?, *k.raw.get(at.checked_add(1)?)?])));
            if let Some(c) = id.and_then(|id| code(id as i64, int(&t, r, "variant"))) {
                out.monster_models.entry(c).or_default().push(r);
            }
        }
    }
    out
}
