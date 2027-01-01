//! The mod as small edit files. `mod/edits/<pack>/<part>.json` lists what the mod changes in one part of a pack, one
//! edit per line with the game's value and the mod's: table values by row and field, texts by their place, levels by
//! object. What is not understood is kept as changed bytes, or as the whole file next to the JSON.
//!
//! [`refresh`] writes these files from the packs in `mod/romfs`, [`build`] makes the packs from them. A list of edits is
//! only written when it gives the mod's content again. Two mods are put together edit by edit ([`plan`], [`install`]).

use crate::paths::Shown;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::code_move::{Moved, Room};
use crate::game_version as gv;
use crate::json::Py;
use crate::merge::{self, kind, places};
use crate::merge_levels::{self, NewLevel};
use crate::merge_code::OwnCode;
use crate::merge_lines;
use crate::merge_new;
pub use crate::merge_lines::{Hunk, Line, Side};
use crate::pack::{self, Pack};
use crate::sarc::Sarc;
use crate::table::{decode_string, width, Schema, Schemas};
use crate::{table_extend as rows, text};

pub(crate) const CODE: &str = "code.bin";

/// One change. Which fields are there says what kind it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Edit {
    /// a new table row, made as a copy of `copy_of`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub add_row: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy_of: Option<usize>,
    /// a value of a table: `field` is its name, or `+0x10.u16` without one
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// a conversation: one text of it by `place`, or all of it
    #[serde(skip_serializing_if = "Option::is_none")]
    pub character: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// bytes from this position; `kind` when they are a number
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// what is at that position
    #[serde(skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub was: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub now: Option<Value>,
}

/// The edits of one part of a file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    /// path in the RomFS, or `code.bin`
    pub file: String,
    /// the part of the pack; none for the whole file
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    /// the file in that part, when it is an archive itself
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inner: Option<String>,
    /// the new size of the part when bytes were added or cut off
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<usize>,
    /// name of the file next to this one with the whole new content
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stored: Option<String>,
    pub edits: Vec<Edit>,
}

/// A record with the content of its `stored` file.
#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    pub record: Record,
    pub stored: Option<Vec<u8>>,
}

impl Record {
    pub(crate) fn new(file: &str, part: Option<&str>, inner: Option<&str>) -> Record {
        Record { file: file.into(), part: part.map(Into::into), inner: inner.map(Into::into), ..Default::default() }
    }

    /// Below `mod/edits`.
    pub fn path(&self) -> String {
        let parts = [Some(self.file.as_str()), self.part.as_deref(), self.inner.as_deref()];
        format!("{}.json", crate::paths::safe_parts(&parts.into_iter().flatten().collect::<Vec<_>>().join("/")).join("/"))
    }

    pub(crate) fn same_part(&self, o: &Record) -> bool {
        (&self.file, &self.part, &self.inner) == (&o.file, &o.part, &o.inner)
    }

    /// JSON with one edit per line, so version control shows and merges single edits.
    pub fn text(&self) -> String {
        let head = serde_json::to_string_pretty(&Record { edits: Vec::new(), ..self.clone() }).unwrap_or_default();
        let lines: Vec<String> = self.edits.iter().map(|e| format!("    {}", spaced(&serde_json::to_string(e).unwrap_or_default()))).collect();
        let list = if lines.is_empty() { "[]".into() } else { format!("[\n{}\n  ]", lines.join(",\n")) };
        format!("{}\n", head.replacen("\"edits\": []", &format!("\"edits\": {list}"), 1))
    }
}

/// Compact JSON with a space after `:` and `,`.
fn spaced(s: &str) -> String {
    let (mut out, mut quoted, mut skip) = (String::with_capacity(s.len() + 16), false, false);
    for c in s.chars() {
        out.push(c);
        if skip {
            skip = false;
            continue;
        }
        match c {
            '\\' if quoted => skip = true,
            '"' => quoted = !quoted,
            ':' | ',' if !quoted => out.push(' '),
            _ => {}
        }
    }
    out
}

impl Edit {
    /// Where it is, in words.
    pub fn title(&self) -> String {
        let entry = |r: usize| match &self.name {
            Some(n) => format!("{n} (entry {r})"),
            None => format!("Entry {r}"),
        };
        if let Some(r) = self.add_row {
            return format!("New entry {r}, made from entry {}", self.copy_of.unwrap_or(0));
        }
        if let Some(r) = self.row {
            return format!("{}: {}", entry(r), self.field.as_deref().unwrap_or("").replace('_', " "));
        }
        if let Some(c) = self.character {
            return match &self.place {
                Some(p) => format!("Character {c}: {}", p.trim_start_matches('/').replace('/', " ")),
                None => format!("Character {c}: conversations"),
            };
        }
        self.what.clone().or_else(|| self.place.clone()).or_else(|| self.at.as_ref().map(|a| format!("Bytes at {a}"))).unwrap_or_default()
    }

    /// Levels hold some values twice (a position and its "shadow"). Both change together: what both are, in words.
    pub(crate) fn pair(&self) -> Option<String> {
        self.what.as_ref().filter(|_| self.kind.is_some()).map(|w| w.replace(" shadow ", " "))
    }

    /// The second copy of a value that is in this list too.
    pub fn is_second(&self, list: &[Edit]) -> bool {
        self.what.as_ref().is_some_and(|w| self.kind.is_some() && w.contains(" shadow ")) && list.iter().any(|e| e.what == self.pair())
    }

    pub fn shown(v: &Option<Value>) -> String {
        let t = match v {
            None => return String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(Value::Object(_) | Value::Array(_)) => "changed as a whole".into(),
            Some(v) => v.to_string(),
        };
        if t.chars().count() > 200 { format!("{}\u{2026}", t.chars().take(200).collect::<String>()) } else { t }
    }

    pub fn range(&self) -> Option<std::ops::Range<usize>> {
        let at = position(self.at.as_deref()?)?;
        let n = match &self.kind {
            Some(k) => width(k)?,
            None => self.now.as_ref()?.as_str()?.len() / 2,
        };
        Some(at..at.checked_add(n)?)
    }

    /// Both change the same thing.
    pub(crate) fn meets(&self, o: &Edit) -> bool {
        if let (Some(a), Some(b)) = (self.range(), o.range()) {
            return a.start < b.end && b.start < a.end;
        }
        if self.add_row.is_some() && o.add_row.is_some() {
            return true;
        }
        if self.row.is_some() && self.row == o.row {
            return self.field == o.field;
        }
        if self.character.is_some() && self.character == o.character {
            return self.place.is_none() || o.place.is_none() || self.place == o.place;
        }
        self.row.is_none() && self.character.is_none() && self.place.is_some() && self.place == o.place
    }

    /// The bytes it writes.
    pub(crate) fn new_bytes(&self) -> Option<Vec<u8>> {
        let now = self.now.as_ref()?;
        self.kind.as_deref().map_or_else(|| unhex(now), |k| bytes_of(now, k)).ok()
    }

    pub(crate) fn same(&self, o: &Edit) -> bool {
        self.meets(o) && self.now == o.now && self.range() == o.range() && (self.add_row, self.copy_of) == (o.add_row, o.copy_of)
    }
}

pub(crate) fn position(at: &str) -> Option<usize> {
    usize::from_str_radix(at.strip_prefix("0x")?, 16).ok()
}

fn hex(b: &[u8]) -> Value {
    b.iter().map(|b| format!("{b:02x}")).collect::<String>().into()
}

fn unhex(v: &Value) -> Result<Vec<u8>, String> {
    let s = v.as_str().ok_or("bytes are not text")?.as_bytes();
    let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    s.chunks(2).map(|p| Some(digit(p[0])? << 4 | digit(*p.get(1)?)?)).collect::<Option<_>>().ok_or_else(|| "not hexadecimal".into())
}

fn number(d: &[u8], kind: &str) -> Option<Value> {
    Some(match (kind, d) {
        ("u8", [a, ..]) => json!(a),
        ("u16", [a, b, ..]) => json!(u16::from_le_bytes([*a, *b])),
        ("u32", _) => json!(u32::from_le_bytes(d.get(..4)?.try_into().ok()?)),
        ("s32", _) => json!(i32::from_le_bytes(d.get(..4)?.try_into().ok()?)),
        ("f32", _) => {
            let f = f32::from_le_bytes(d.get(..4)?.try_into().ok()?);
            // the shortest decimal that is this f32
            json!(f.is_finite().then(|| f.to_string().parse::<f64>().ok())??)
        }
        _ => return None,
    })
}

fn bytes_of(v: &Value, kind: &str) -> Result<Vec<u8>, String> {
    let bad = || format!("{v} does not fit {kind}");
    let int = |lo: i64, hi: i64| v.as_i64().filter(|n| (lo..=hi).contains(n)).ok_or_else(bad);
    Ok(match kind {
        "u8" => vec![int(0, 0xFF)? as u8],
        "u16" => (int(0, 0xFFFF)? as u16).to_le_bytes().to_vec(),
        "u32" => (int(0, 0xFFFF_FFFF)? as u32).to_le_bytes().to_vec(),
        "s32" => (int(i32::MIN as i64, i32::MAX as i64)? as i32).to_le_bytes().to_vec(),
        "f32" => (v.as_f64().ok_or_else(bad)? as f32).to_le_bytes().to_vec(),
        _ => return Err(format!("unknown number type {kind}")),
    })
}

// ------------------------------------------------------------------------------------------ writing the edits down

/// What helps to name things.
pub(crate) struct Names {
    root: PathBuf,
    schemas: Option<Schemas>,
    functions: Vec<gv::FuncEntry>,
}

impl Names {
    pub fn load(root: &Path) -> Names {
        Names { root: root.into(), schemas: Schemas::load(root).ok(), functions: Vec::new() }
    }

    fn schema(&self, file: &str, part: &str) -> Option<Schema> {
        self.schemas.as_ref()?.get(&format!("{}/{}.json", file.trim_end_matches(".pack"), part.trim_end_matches(".bxon")))
    }

    /// Position -> (type, name) of the values of a level's objects.
    fn level(&self, file: &str, part: &str) -> BTreeMap<usize, (String, String)> {
        let mut out = BTreeMap::new();
        let Some(level) = file.strip_prefix("level3d/").and_then(|f| f.strip_suffix(".pack")).filter(|_| part == "level3d.bxon") else { return out };
        let scene = self.root.join("game_assets/maps").join(level).join("scene.json");
        let Some(v) = std::fs::read(scene).ok().and_then(|t| serde_json::from_slice::<Value>(&t).ok()) else { return out };
        for (i, o) in v["objects"].as_array().into_iter().flatten().enumerate() {
            let name = format!("{} {}", o["kind"].as_str().unwrap_or("object"), i + 1);
            for (key, list) in o["field_offsets"].as_object().into_iter().flatten() {
                for (axis, at) in ["x", "y", "z"].iter().zip(list.as_array().into_iter().flatten()) {
                    if let Some(at) = at.as_str().and_then(position) {
                        out.insert(at, ("f32".into(), format!("{name}: {} {axis}", key.replace('_', " "))));
                    }
                }
            }
            for p in o["props"].as_array().into_iter().flatten() {
                if let (Some(at), Some(ty), Some(prop)) = (p["offset"].as_str().and_then(position), p["type"].as_str(), p["name"].as_str())
                    && width(ty).is_some()
                {
                    out.insert(at, (ty.into(), format!("{name}: {prop}")));
                }
            }
        }
        out
    }
}

pub(crate) fn shown_text(raw: &[u8]) -> Value {
    text::game_string(&crate::bxon::decode_cps(raw)).into()
}

/// The parts of a conversation that are texts, by their path in it.
fn leaves(v: &Py) -> BTreeMap<String, String> {
    merge::texts(v)
}

fn set_leaf(v: &mut Py, path: &str, to: &str) -> bool {
    let mut at = v;
    for key in path.trim_start_matches('/').split('/') {
        let next = match at {
            Py::List(l) => key.parse::<usize>().ok().and_then(|i| l.get_mut(i)),
            Py::Dict(d) => d.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        };
        let Some(next) = next else { return false };
        at = next;
    }
    let is_text = matches!(at, Py::Str(_));
    if is_text {
        *at = Py::Str(to.into());
    }
    is_text
}

fn to_value(v: &Py) -> Result<Value, String> {
    serde_json::from_str(&crate::json::dumps_compact(v, false)).map_err(|e| e.to_string())
}

fn to_py(v: &Value) -> Result<Py, String> {
    crate::json::loads(&v.to_string())
}

fn describe_talks(was: &[u8], now: &[u8]) -> Result<Vec<Edit>, String> {
    let mut out = Vec::new();
    let (a, b) = (places(was)?, places(now)?);
    for (k, p) in b.iter().filter(|(k, _)| k.contains("/call[")) {
        let old = a.get(k).ok_or("a text was added")?;
        if old.raw != p.raw {
            out.push(Edit { place: Some(k.clone()), was: Some(shown_text(&old.raw)), now: Some(shown_text(&p.raw)), ..Default::default() });
        }
    }
    let count = was.get(0x20..0x24).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    for c in 0..count {
        let (Ok(w), Ok(n)) = (text::dump_char(was, c), text::dump_char(now, c)) else { continue };
        if w == n {
            continue;
        }
        let (lw, ln) = (leaves(&w), leaves(&n));
        let mut only_texts = w.clone();
        for (k, t) in &ln {
            set_leaf(&mut only_texts, k, t);
        }
        if only_texts == n {
            out.extend(ln.iter().filter(|(k, t)| lw.get(*k) != Some(t)).map(|(k, t)| Edit {
                character: Some(c),
                place: Some(k.clone()),
                was: lw.get(k).map(|t| t.as_str().into()),
                now: Some(t.as_str().into()),
                ..Default::default()
            }));
        } else {
            out.push(Edit { character: Some(c), now: Some(to_value(&n)?), ..Default::default() });
        }
    }
    Ok(out)
}

fn describe_table(schema: Option<&Schema>, was: &[u8], edit: &[u8], now: &[u8]) -> Result<Vec<Edit>, String> {
    let mut out = Vec::new();
    let (count, size, _, _) = rows::geometry(was)?;
    let (total, _, root, _) = rows::geometry(now)?;
    let mut base = was.to_vec();
    if total > count {
        let ptrs = rows::pointer_fields(edit)?;
        for r in count..total {
            let from = merge::donor(edit, r, count, &ptrs)?;
            base = rows::append_rows(&base, from, 1)?;
            out.push(Edit { add_row: Some(r), copy_of: Some(from), ..Default::default() });
        }
    }
    let mut pointers: BTreeSet<usize> = rows::pointer_fields(&base)?.into_iter().collect();
    pointers.extend(rows::pointer_fields(edit)?);
    let fields = schema.map_or(&[][..], |s| &s.fields);
    let label = fields.iter().find(|f| f.kind == "string" && (f.name == "name" || f.name.ends_with("_name")));
    let name = |r: usize| {
        let at = root + r * size + label?.offset;
        let to = u32::from_le_bytes(now.get(at..at + 4)?.try_into().ok()?);
        let start = (at as u32).wrapping_add(to) as usize;
        let t = decode_string(now.get(start..text::block_end(now, start)).filter(|_| to != 0)?);
        Some(t.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty())
    };
    for r in 0..total {
        let at = root + r * size;
        let mut done = vec![false; size];
        let mut push = |off: usize, kind: &str, field: String| {
            let v = |d: &[u8]| number(&d[at + off..], kind);
            out.push(Edit { row: Some(r), name: name(r), field: Some(field), was: v(&base), now: v(now), ..Default::default() });
        };
        for f in fields.iter().filter(|f| !pointers.contains(&(f.offset & !3))) {
            let Some(w) = width(&f.kind).filter(|w| f.offset + w <= size) else { continue };
            let range = at + f.offset..at + f.offset + w;
            if base[range.clone()] != now[range.clone()] && !done[f.offset..f.offset + w].contains(&true) && number(&now[range.start..], &f.kind).is_some() {
                push(f.offset, &f.kind, f.name.clone());
                done[f.offset..f.offset + w].fill(true);
            }
        }
        for word in (0..size).step_by(4).filter(|w| !pointers.contains(w)) {
            let n = 4.min(size - word);
            let open = |i: usize| base[at + i] != now[at + i] && !done[i];
            if n == 4 && !done[word..word + 4].contains(&true) && (word..word + 4).any(open) {
                push(word, "u32", format!("+0x{word:X}.u32"));
                continue;
            }
            for i in (word..word + n).filter(|i| open(*i)) {
                push(i, "u8", format!("+0x{i:X}.u8"));
            }
        }
    }
    let (a, b) = (places(&base)?, places(now)?);
    let is_text = text::is_text_kind(&kind(was));
    for (k, p) in &b {
        let old = a.get(k).ok_or("a text was added")?;
        if old.raw == p.raw {
            continue;
        }
        let mut e = Edit { was: Some(shown_text(&old.raw)), now: Some(shown_text(&p.raw)), ..Default::default() };
        match table_place(k).filter(|_| !is_text) {
            Some((r, off)) => {
                e.row = Some(r);
                e.name = name(r);
                e.field = Some(fields.iter().find(|f| f.offset == off).map_or_else(|| format!("+0x{off:X}.text"), |f| f.name.clone()));
            }
            None => e.place = Some(k.clone()),
        }
        out.push(e);
    }
    let (a, b) = (merge::loose(&base, &a)?, merge::loose(now, &b)?);
    for (at, (_, raw)) in &a {
        if let Some((_, new)) = b.get(at).filter(|(_, new)| new != raw) {
            out.push(Edit { place: Some(format!("text at 0x{at:X}")), was: Some(shown_text(raw)), now: Some(shown_text(new)), ..Default::default() });
        }
    }
    Ok(out)
}

/// The table of all levels. Its names are 8-bit texts, which no other table has.
const LEVEL_MAP: &str = "level_map.bxon";

fn describe_level_map(was: &[u8], now: &[u8]) -> Result<Vec<Edit>, String> {
    use crate::level_write::level_map_row_name as name;
    let (count, size, _, _) = rows::geometry(was)?;
    let (total, _, root, _) = rows::geometry(now)?;
    let (mut out, mut base) = (Vec::new(), was.to_vec());
    for r in count..total {
        // without the name, which is always another one
        let from = (0..count).min_by_key(|from| (4..size).filter(|o| now[root + from * size + o] != now[root + r * size + o]).count()).unwrap_or(0);
        base = rows::append_rows(&base, from, 1)?;
        out.push(Edit { add_row: Some(r), copy_of: Some(from), ..Default::default() });
    }
    for r in 0..total {
        let label = name(now, r);
        let one = |field: String, was: Option<Value>, now: Option<Value>| Edit { row: Some(r), name: label.clone(), field: Some(field), was, now, ..Default::default() };
        if name(&base, r) != label {
            out.push(one("name".into(), name(&base, r).map(Value::from), Some(label.clone().unwrap_or_default().into())));
        }
        let at = root + r * size;
        for o in (4..size).step_by(2).filter(|o| base[at + o..at + o + 2] != now[at + o..at + o + 2]) {
            out.push(one(format!("+0x{o:X}.u16"), number(&base[at + o..], "u16"), number(&now[at + o..], "u16")));
        }
    }
    Ok(out)
}

fn same_levels(a: &[u8], b: &[u8]) -> bool {
    let (Ok((n, size, root, _)), Ok((m, _, other, _))) = (rows::geometry(a), rows::geometry(b)) else { return false };
    let row = |d: &[u8], root: usize, r: usize| (d[root + r * size + 4..root + (r + 1) * size].to_vec(), crate::level_write::level_map_row_name(d, r));
    n == m && (0..n).all(|r| row(a, root, r) == row(b, other, r))
}

/// "row[12].16" -> (12, 16)
fn table_place(k: &str) -> Option<(usize, usize)> {
    let (r, off) = k.strip_prefix("row[")?.split_once("].")?;
    Some((r.parse().ok()?, off.parse().ok()?))
}

fn describe_bytes(names: &BTreeMap<usize, (String, String)>, functions: &[gv::FuncEntry], was: &[u8], now: &[u8]) -> Vec<Edit> {
    let mut out: Vec<Edit> = Vec::new();
    let same = was.len().min(now.len());
    let function = |at: usize| {
        let a = gv::BASE.wrapping_add(at as u32);
        let i = functions.partition_point(|f| f.address <= a).checked_sub(1)?;
        Some(format!("function {}", functions[i].name)).filter(|_| a < functions[i].address + functions[i].size)
    };
    let mut run: Option<(usize, usize)> = None;
    let close = |run: &mut Option<(usize, usize)>, out: &mut Vec<Edit>| {
        if let Some((a, b)) = run.take() {
            out.push(Edit { at: Some(format!("0x{a:X}")), what: function(a), was: Some(hex(&was[a..b])), now: Some(hex(&now[a..b])), ..Default::default() });
        }
    };
    for (s, e) in gv::runs(&was[..same], &now[..same], 0) {
        for word in (s & !3..e).step_by(4) {
            let end = (word + 4).min(same);
            let mut left: Vec<usize> = (word..end).filter(|i| was[*i] != now[*i]).collect();
            for (at, (ty, what)) in names.range(word..end) {
                let w = width(ty).unwrap_or(1);
                if at + w > same || was[*at..at + w] == now[*at..at + w] {
                    continue;
                }
                if let (Some(a), Some(b)) = (number(&was[*at..], ty), number(&now[*at..], ty)) {
                    close(&mut run, &mut out);
                    left.retain(|i| !(*at..at + w).contains(i));
                    let e = Edit { at: Some(format!("0x{at:X}")), kind: Some(ty.clone()), what: Some(what.clone()), was: Some(a), now: Some(b), ..Default::default() };
                    if out.last() != Some(&e) {
                        out.push(e);
                    }
                }
            }
            if left.is_empty() {
                continue;
            }
            // two runs can end and start in the same word
            if out.last().and_then(Edit::range).is_some_and(|r| r.contains(&word)) {
                continue;
            }
            match &mut run {
                Some((_, b)) if *b >= word && function(word) == function(*b - 1) => *b = end.max(*b),
                _ => {
                    close(&mut run, &mut out);
                    run = Some((word, end));
                }
            }
        }
    }
    close(&mut run, &mut out);
    if now.len() > same {
        out.push(Edit { at: Some(format!("0x{same:X}")), what: Some("added at the end".into()), now: Some(hex(&now[same..])), ..Default::default() });
    }
    out
}

/// The changes of one part; its whole new content when they cannot be listed.
pub(crate) fn describe_part(names: &Names, mut record: Record, was: &[u8], now: &[u8]) -> Loaded {
    let part = record.inner.clone().or_else(|| record.part.clone()).unwrap_or_default();
    if part == LEVEL_MAP
        && let Ok(edits) = describe_level_map(was, now)
    {
        record.edits = edits;
        if apply(names, &record, was).is_ok_and(|made| same_levels(&made, now)) {
            return Loaded { record, stored: None };
        }
    }
    // the mod's content, written in the one way `apply` writes it
    if was.starts_with(b"BXON") && now.starts_with(b"BXON") && kind(was) == kind(now) && kind(was) != "PlayerVisualParam"
        && let Ok(clean) = merge::member(&part, was, now, was, &mut Vec::new())
    {
        let edits = match kind(was).as_str() {
            "CharacterIEData" => describe_talks(was, &clean),
            _ => describe_table(names.schema(&record.file, &part).as_ref(), was, now, &clean),
        };
        if let Ok(edits) = edits {
            record.edits = edits;
            if apply(names, &record, was).as_ref() == Ok(&clean) {
                return Loaded { record, stored: None };
            }
        }
    }
    // records that were added move everything behind them
    let level = if was.len() == now.len() { names.level(&record.file, &part) } else { BTreeMap::new() };
    let changed: usize = gv::runs(was, now, 0).iter().map(|(a, b)| b - a).sum::<usize>() + now.len().saturating_sub(was.len());
    if changed <= (now.len() / 4).clamp(4096, 256 << 10) {
        // the functions are those of the code: a position in another file is none of them
        let functions = if record.file == CODE { &names.functions[..] } else { &[] };
        record.edits = describe_bytes(&level, functions, was, now);
        record.size = (was.len() != now.len()).then_some(now.len());
        if apply(names, &record, was).as_deref() == Ok(now) {
            return Loaded { record, stored: None };
        }
    }
    whole(record, now)
}

fn whole(mut record: Record, now: &[u8]) -> Loaded {
    let path = record.path();
    let name = path.trim_end_matches(".json").rsplit('/').next().unwrap_or("file");
    record.edits.clear();
    record.size = None;
    record.stored = Some(format!("{name}.new"));
    Loaded { record, stored: Some(now.to_vec()) }
}

fn part_names(p: &Pack) -> Vec<&str> {
    p.entries.iter().map(|e| e.name.as_str()).collect()
}

/// Everything `now` changes in `was` (`None`: the game has no such file).
fn describe(names: &Names, file: &str, was: Option<&[u8]>, now: &[u8]) -> Vec<Loaded> {
    let record = Record::new(file, None, None);
    let Some(was) = was else { return vec![whole(record, now)] };
    if was == now {
        return Vec::new();
    }
    if file == CODE {
        return vec![describe_part(names, record, was, now)];
    }
    let packs = [was, now].map(|d| Some(d).filter(|d| Pack::is_pack(d)).and_then(|d| Pack::parse(d).ok()));
    let [Some(w), Some(n)] = packs else { return vec![whole(record, now)] };
    if part_names(&w) != part_names(&n) {
        return vec![whole(record, now)];
    }
    let mut out = Vec::new();
    for (i, (a, b)) in w.entries.iter().zip(&n.entries).enumerate() {
        let (x, y) = (w.data(a), n.data(b));
        if x == y {
            continue;
        }
        // a name that is there twice cannot be named
        if w.entries.iter().enumerate().any(|(k, e)| k != i && e.name == a.name) {
            return vec![whole(record, now)];
        }
        out.extend(describe_arc(names, file, &a.name, x, y).unwrap_or_else(|| vec![describe_part(names, Record::new(file, Some(&a.name), None), x, y)]));
    }
    out
}

fn describe_arc(names: &Names, file: &str, part: &str, was: &[u8], now: &[u8]) -> Option<Vec<Loaded>> {
    let (w, n) = (Sarc::parse(was).ok()?, Sarc::parse(now).ok()?);
    let list = |s: &Sarc<'_>| s.nodes.iter().map(|n| (n.hash, n.name.clone())).collect::<Vec<_>>();
    if list(&w) != list(&n) || w.nodes.iter().any(|x| x.name.is_empty()) {
        return None;
    }
    let changed = w.nodes.iter().zip(&n.nodes).filter(|(a, b)| w.data(a) != n.data(b));
    let out: Vec<Loaded> = changed.map(|(a, b)| describe_part(names, Record::new(file, Some(part), Some(&a.name)), w.data(a), n.data(b))).collect();
    (!out.is_empty()).then_some(out)
}

// ------------------------------------------------------------------------------------------ making the files

/// `was` with the edits of a part.
pub(crate) fn apply(names: &Names, r: &Record, was: &[u8]) -> Result<Vec<u8>, String> {
    if r.size.is_some() || r.edits.iter().any(|e| e.at.is_some()) {
        return apply_bytes(r, was);
    }
    let mut out = was.to_vec();
    for e in &r.edits {
        if let Some(row) = e.add_row {
            if row != rows::geometry(&out)?.0 {
                return Err(format!("new entry {row} is not the next one"));
            }
            out = rows::append_rows(&out, e.copy_of.ok_or("a new entry without its original")?, 1)?;
        }
    }
    let part = r.inner.as_deref().or(r.part.as_deref()).unwrap_or_default();
    let schema = names.schema(&r.file, part);
    let at = places(&out)?;
    let mut texts: BTreeMap<String, &str> = BTreeMap::new();
    let mut conversations: BTreeMap<usize, Vec<&Edit>> = BTreeMap::new();
    for e in r.edits.iter().filter(|e| e.add_row.is_none()) {
        let now = e.now.as_ref().ok_or_else(|| format!("{}: no new value", e.title()))?;
        if let Some(row) = e.row {
            let (count, size, root, _) = rows::geometry(&out)?;
            let field = e.field.as_deref().unwrap_or("");
            if part == LEVEL_MAP && field == "name" && row < count {
                let (mut new, at) = rows::add_string(&out, now.as_str().ok_or("a text is missing")?, false);
                rows::set_pointer(&mut new, root + row * size, at);
                out = new;
                continue;
            }
            let known = schema.as_ref().and_then(|s| s.fields.iter().find(|f| f.name == field)).map(|f| (f.offset, f.kind.clone()));
            let (off, kind) = known
                .or_else(|| field.strip_prefix('+')?.split_once('.').and_then(|(o, k)| Some((position(o)?, k.to_string()))))
                .ok_or_else(|| format!("{part} has no field {field}"))?;
            if row >= count {
                return Err(format!("{part} has no entry {row}"));
            }
            if let Some(t) = now.as_str() {
                texts.insert(format!("row[{row}].{off}"), t);
                continue;
            }
            let new = bytes_of(now, &kind)?;
            if off + new.len() > size {
                return Err(format!("{field} is outside the entry"));
            }
            let to = root + row * size + off;
            out[to..to + new.len()].copy_from_slice(&new);
        } else if let Some(c) = e.character {
            conversations.entry(c).or_default().push(e);
        } else if let Some(p) = &e.place {
            texts.insert(p.clone(), now.as_str().ok_or("a text is missing")?);
        } else {
            return Err("an edit without a place".into());
        }
    }
    for (place, t) in texts {
        let raw = text::game_bytes(t)?;
        if let Some(offset) = place.strip_prefix("text at ").and_then(position) {
            let room = merge::loose(&out, &at)?.get(&offset).map(|(room, _)| *room).filter(|room| raw.len() + 2 <= *room).ok_or("a text does not fit")?;
            merge::put_loose(&mut out, offset, room, &raw);
        } else {
            merge::put_text(&mut out, at.get(&place).ok_or_else(|| format!("{part} has no text {place}"))?.pointer, &raw)?;
        }
    }
    for (c, list) in conversations {
        let mut model = text::dump_char(&out, c)?;
        for e in list {
            let now = e.now.as_ref().unwrap_or(&Value::Null);
            match &e.place {
                None => model = to_py(now)?,
                Some(p) => {
                    if !set_leaf(&mut model, p, now.as_str().ok_or("a text is missing")?) {
                        return Err(format!("character {c} has no line {p}"));
                    }
                }
            }
        }
        out = text::rebuild_char(&out, c, &model)?;
    }
    Ok(out)
}

pub(crate) fn apply_bytes(r: &Record, was: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = was.to_vec();
    if let Some(n) = r.size {
        let added: usize = r.edits.iter().filter_map(|e| e.range()).map(|r| r.len()).sum();
        if n > was.len() + added {
            return Err("the size does not fit the edits".into());
        }
        out.resize(n, 0);
    }
    for e in &r.edits {
        let range = e.range().ok_or("an edit without a position")?;
        let kind = e.kind.as_deref();
        let bytes = |v: &Value| kind.map_or_else(|| unhex(v), |k| bytes_of(v, k));
        let new = bytes(e.now.as_ref().ok_or("an edit without its bytes")?)?;
        if let Some(old) = &e.was
            && was.get(range.clone()) != Some(&bytes(old)?[..])
        {
            return Err("it was made for another version of the game".into());
        }
        out.get_mut(range).filter(|r| r.len() == new.len()).ok_or("an edit is outside the file")?.copy_from_slice(&new);
    }
    Ok(out)
}

/// The file with all its edits. `None`: nothing is changed. `pack` puts the parts together, which can take a while.
fn make(names: &Names, base: Option<&[u8]>, list: &[&Loaded], pack_it: bool) -> Result<Option<Vec<u8>>, String> {
    let new = |l: &Loaded, was: &[u8]| match (&l.record.stored, &l.stored) {
        (Some(_), Some(d)) => Ok(d.clone()),
        (Some(name), None) => Err(format!("{name} is missing")),
        _ => apply(names, &l.record, was).map_err(|e| format!("{}: {e}", l.record.path().trim_end_matches(".json"))),
    };
    if let Some(l) = list.iter().find(|l| l.record.part.is_none()) {
        return new(l, base.unwrap_or(&[])).map(Some);
    }
    if list.is_empty() {
        return Ok(None);
    }
    let base = base.ok_or("the game has no such file")?;
    let pack = Pack::parse(base)?;
    let mut datas = pack.datas();
    let mut by_part: BTreeMap<&str, Vec<&Loaded>> = BTreeMap::new();
    for l in list {
        by_part.entry(l.record.part.as_deref().unwrap_or("")).or_default().push(l);
    }
    for (part, list) in by_part {
        let i = pack.entries.iter().position(|e| e.name == part).ok_or_else(|| format!("the pack has no {part}"))?;
        if let Some(l) = list.iter().find(|l| l.record.inner.is_none()) {
            datas[i] = new(l, &datas[i])?;
            continue;
        }
        let mut inner = Vec::new();
        {
            let arc = Sarc::parse(&datas[i])?;
            for l in &list {
                let name = l.record.inner.as_deref().unwrap_or("");
                let node = arc.nodes.iter().find(|n| n.name == name).ok_or_else(|| format!("{part} has no {name}"))?;
                inner.push((name, new(l, arc.data(node))?));
            }
        }
        let list: Vec<(&str, &[u8])> = inner.iter().map(|(n, d)| (*n, d.as_slice())).collect();
        datas[i] = crate::sarc::build_sarc(&datas[i], &list)?;
    }
    if !pack_it || datas == pack.datas() {
        return Ok(None);
    }
    let plain = pack.relayout(&datas);
    Ok(Some(if pack.compressed { pack::compress_paca(&plain)? } else { plain }))
}

// ------------------------------------------------------------------------------------------ the mod folder

/// What [`refresh`] wrote, to see what changed since.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    /// file -> size and time of the mod's and the game's copy
    files: BTreeMap<String, String>,
    /// file -> its edit files with their hash
    records: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Default, Debug)]
pub struct Refreshed {
    /// files whose edit files were changed outside the editor; they are left alone until [`build`]
    pub outside: Vec<String>,
}

fn edits_dir(root: &Path) -> PathBuf {
    root.join("mod").join("edits")
}

fn state_path(root: &Path) -> PathBuf {
    root.join("build").join("edit_state").join("state.json")
}

fn mod_path(root: &Path, file: &str) -> PathBuf {
    if file == CODE { root.join("mod/code/code.bin") } else { root.join("mod/romfs").join(file) }
}

pub(crate) fn game_path(root: &Path, file: &str) -> PathBuf {
    if file == CODE { gv::code_path(root, None) } else { root.join("game_data/romfs").join(file) }
}

fn stamp(root: &Path, file: &str) -> String {
    let one = |p: PathBuf| {
        let m = std::fs::metadata(p).ok()?;
        Some((m.len(), m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos()))
    };
    format!("{:?} {:?}", one(mod_path(root, file)), one(game_path(root, file)))
}

/// The files the mod has, `code.bin` included.
fn mod_files(root: &Path) -> Vec<String> {
    let romfs = root.join("mod").join("romfs");
    let mut all = Vec::new();
    gv::walk_files(&romfs, &mut all);
    let mut out: Vec<String> = all.iter().filter_map(|p| Some(p.strip_prefix(&romfs).ok()?.to_string_lossy().replace('\\', "/"))).collect();
    if mod_path(root, CODE).is_file() {
        out.push(CODE.into());
    }
    out.sort();
    out
}

/// Every edit file of the mod.
pub fn list(root: &Path) -> Result<Vec<Loaded>, String> {
    let mut all = Vec::new();
    gv::walk_files(&edits_dir(root), &mut all);
    let files = all.into_iter().map(|p| {
        let rel = p.strip_prefix(edits_dir(root)).unwrap_or(&p).to_string_lossy().replace('\\', "/");
        std::fs::read(&p).map(|d| (rel, d)).map_err(|e| format!("{}: {e}", p.shown()))
    });
    load(files.collect::<Result<_, _>>()?)
}

/// Edit files given as (path below `edits/`, content).
fn load(files: Vec<(String, Vec<u8>)>) -> Result<Vec<Loaded>, String> {
    let all: HashMap<&str, &Vec<u8>> = files.iter().map(|(p, d)| (p.as_str(), d)).collect();
    let mut out = Vec::new();
    for (path, d) in files.iter().filter(|(p, _)| p.ends_with(".json")) {
        let record: Record = serde_json::from_slice(d).map_err(|e| format!("{path}: {e}"))?;
        // the content says where it goes; a path that differs would hide it
        if record.path() != *path || !safe(&record.file) {
            return Err(format!("{path} does not belong to {:?}", record.file));
        }
        let stored = match &record.stored {
            Some(name) if name.contains(['/', '\\']) => return Err(format!("{path}: a bad file name")),
            Some(name) => {
                let at = path.rsplit_once('/').map_or(name.clone(), |(dir, _)| format!("{dir}/{name}"));
                Some(all.get(at.as_str()).ok_or_else(|| format!("{at} is missing"))?.to_vec())
            }
            None => None,
        };
        out.push(Loaded { record, stored });
    }
    out.sort_by_key(|l| l.record.path());
    Ok(out)
}

/// A path that stays inside its folder.
fn safe(path: &str) -> bool {
    !path.is_empty() && !path.contains(['\\', ':', '\0']) && path.split('/').all(|p| !p.is_empty() && p.trim_end_matches(['.', ' ']).len() == p.len())
}

fn files_of(l: &Loaded) -> Vec<(String, Vec<u8>)> {
    let path = l.record.path();
    let mut out = vec![(path.clone(), l.record.text().into_bytes())];
    if let (Some(name), Some(d)) = (&l.record.stored, &l.stored) {
        out.push((path.rsplit_once('/').map_or(name.clone(), |(dir, _)| format!("{dir}/{name}")), d.clone()));
    }
    out
}

fn hashes(list: &[&Loaded]) -> BTreeMap<String, String> {
    list.iter().flat_map(|l| files_of(l)).map(|(p, d)| (p, gv::sha(&d))).collect()
}

fn write_file(path: &Path, data: &[u8]) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.shown());
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).map_err(fail)?;
    // the old file stays whole if this is cut off
    let tmp = path.with_file_name(format!("{}.tmp", path.file_name().unwrap_or_default().to_string_lossy()));
    std::fs::write(&tmp, data).and_then(|()| std::fs::rename(&tmp, path)).map_err(fail)
}

/// One at a time: the edit files and their state belong together.
pub(crate) static EDIT_FILES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Brings the edit files up to date with the packs of the mod. Only files that changed are read.
pub fn refresh(root: &Path) -> Result<Refreshed, String> {
    let _one = EDIT_FILES.lock().unwrap_or_else(|e| e.into_inner());
    let mut state: State = gv::read_json(&state_path(root)).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    let mut there: BTreeMap<String, Vec<Loaded>> = BTreeMap::new();
    for l in list(root)? {
        there.entry(l.record.file.clone()).or_default().push(l);
    }
    let mut names = None;
    let mut out = Refreshed::default();
    let mods = mod_files(root);
    let all: BTreeSet<String> = mods.iter().chain(there.keys()).chain(state.files.keys()).cloned().collect();
    for file in all {
        let old: Vec<&Loaded> = there.get(&file).map_or(Vec::new(), |l| l.iter().collect());
        let (now, on_disk) = (stamp(root, &file), hashes(&old));
        let known = state.records.get(&file).cloned().unwrap_or_default();
        let is_there = mods.contains(&file);
        if state.files.get(&file) == Some(&now) && on_disk == known {
            continue;
        }
        let new = if is_there {
            let names = names.get_or_insert_with(|| Names::load(root));
            if file == CODE && names.functions.is_empty() {
                names.functions = gv::functions(root);
                names.functions.sort_by_key(|f| f.address);
            }
            let data = std::fs::read(mod_path(root, &file)).map_err(|e| format!("{file}: {e}"))?;
            describe(names, &file, std::fs::read(game_path(root, &file)).ok().as_deref(), &data)
        } else {
            Vec::new()
        };
        let new_hashes = hashes(&new.iter().collect::<Vec<_>>());
        // a pack that is gone may have been lost: its edits are asked about, not dropped
        if on_disk != new_hashes && (on_disk != known || !is_there) {
            out.outside.push(file);
            continue;
        }
        if on_disk != new_hashes {
            for path in on_disk.keys().filter(|p| !new_hashes.contains_key(*p)) {
                std::fs::remove_file(edits_dir(root).join(path)).map_err(|e| format!("{path}: {e}"))?;
            }
            for (path, data) in new.iter().flat_map(files_of).filter(|(p, _)| on_disk.get(p) != new_hashes.get(p)) {
                write_file(&edits_dir(root).join(path), &data)?;
            }
        }
        if is_there {
            state.files.insert(file.clone(), now);
            state.records.insert(file, new_hashes);
        } else {
            state.files.remove(&file);
            state.records.remove(&file);
        }
    }
    gv::write_json_indent1(&state_path(root), &serde_json::to_value(&state).map_err(|e| e.to_string())?)?;
    Ok(out)
}

/// After the mod's files were made from `list`: these are the edit files that belong to them.
fn settle(root: &Path, list: &[&Loaded], files: &BTreeSet<String>) -> Result<(), String> {
    let _one = EDIT_FILES.lock().unwrap_or_else(|e| e.into_inner());
    let mut state: State = gv::read_json(&state_path(root)).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    for old in self::list(root)?.iter().filter(|l| files.contains(&l.record.file)) {
        for (path, _) in files_of(old) {
            let _ = std::fs::remove_file(edits_dir(root).join(path));
        }
    }
    for (path, data) in list.iter().flat_map(|l| files_of(l)) {
        write_file(&edits_dir(root).join(path), &data)?;
    }
    for f in files {
        // looked at again by the next refresh, which finds these files as its own
        state.files.remove(f);
        state.records.insert(f.clone(), hashes(&list.iter().copied().filter(|l| l.record.file == *f).collect::<Vec<_>>()));
    }
    gv::write_json_indent1(&state_path(root), &serde_json::to_value(&state).map_err(|e| e.to_string())?)
}

#[derive(Default, Debug)]
pub struct Installed {
    /// files of the mod that were written or taken out
    pub files: Vec<String>,
    /// folder with the files as they were, from the project root
    pub backup: String,
}

/// Makes `files` of the mod from `list` and keeps the ones that were there. Nothing is written if one cannot be made.
fn write_mod(root: &Path, list: &[&Loaded], files: &BTreeSet<String>) -> Result<Installed, String> {
    let names = Names::load(root);
    let (mut made, mut before) = (Vec::new(), Vec::new());
    for f in files {
        if f != CODE && !safe(f) {
            return Err(format!("{f:?} is not a file of the game"));
        }
        let part: Vec<&Loaded> = list.iter().copied().filter(|l| l.record.file == *f).collect();
        let base = std::fs::read(game_path(root, f)).ok();
        let new = make(&names, base.as_deref(), &part, true).map_err(|e| format!("{f}: {e}"))?;
        let old = std::fs::read(mod_path(root, f)).ok();
        // from the mod itself: its edit files may be the ones that were changed
        before.extend(old.as_ref().map_or(Vec::new(), |old| describe(&names, f, base.as_deref(), old)));
        made.push((f, new.filter(|n| Some(n) != base.as_ref()), old));
    }
    let backup = new_backup(root);
    let mut out = Installed::default();
    for (f, _, old) in &made {
        if let Some(old) = old {
            let to = if *f == CODE { "code/code.bin".to_string() } else { format!("romfs/{f}") };
            write_file(&backup.join(to), old)?;
        }
    }
    let mut packs = Vec::new();
    for (f, new, old) in made {
        if new == old {
            continue;
        }
        match new {
            Some(d) if f == CODE => write_file(&mod_path(root, f), &d)?,
            Some(d) => {
                crate::modfs::put_pack(root, f, &d)?;
                packs.push((f.clone(), d));
            }
            None => {
                std::fs::remove_file(mod_path(root, f)).map_err(|e| format!("{f}: {e}"))?;
                let list = root.join("mod/code/edits.json");
                if f == CODE && list.is_file() {
                    set_aside(&list, &backup.join("code/edits.json"))?;
                }
                if let Ok(d) = std::fs::read(game_path(root, f)) {
                    packs.push((f.clone(), d));
                }
            }
        }
        out.files.push(f.clone());
    }
    gv::renew_working_copies(&root.join("build"), &backup.join("build"), &packs);
    settle(root, list, files)?;
    for f in files {
        let of = |l: &&Loaded| l.record.file == *f;
        sync_drafts(root, f, &before.iter().filter(of).collect::<Vec<_>>(), &list.iter().copied().filter(of).collect::<Vec<_>>(), &backup)?;
    }
    if backup.is_dir() {
        out.backup = backup.strip_prefix(root).unwrap_or(&backup).to_string_lossy().replace('\\', "/");
    }
    Ok(out)
}

/// A folder for the files that are about to be replaced.
pub(crate) fn new_backup(root: &Path) -> PathBuf {
    let dir = root.join("build/mod_backup");
    let name = gv::now_iso().replace(':', "-");
    (1..).map(|n| dir.join(if n == 1 { name.clone() } else { format!("{name}-{n}") })).find(|p| !p.exists()).unwrap_or(dir)
}

fn set_aside(from: &Path, to: &Path) -> Result<(), String> {
    write_file(to, &std::fs::read(from).map_err(|e| format!("{}: {e}", from.shown()))?)?;
    std::fs::remove_file(from).map_err(|e| format!("{}: {e}", from.shown()))
}

/// The level whose draft makes this file.
pub fn level_of(file: &str) -> Option<&str> {
    ["level3d/", "level2d/", "2d/bg/"].iter().find_map(|d| file.strip_prefix(d))?.strip_suffix(".pack")
}

/// What the other mod changed in a level cannot be opened in the editor, only its values can.
pub(crate) fn by_value(l: &Loaded) -> bool {
    l.record.part.as_deref() == Some("level3d.bxon") && l.stored.is_none() && l.record.size.is_none() && l.record.edits.iter().all(|e| e.kind.is_some())
}

/// The drafts in `editor_projects` are written over the mod with the next save of a level or layout. They follow what was
/// changed here, so that they neither bring an undone edit back nor undo one that was added.
fn sync_drafts(root: &Path, file: &str, before: &[&Loaded], after: &[&Loaded], backup: &Path) -> Result<(), String> {
    let drafts = root.join("editor_projects");
    let aside = |path: &Path| if path.is_file() { set_aside(path, &backup.join("editor_projects").join(path.strip_prefix(&drafts).unwrap_or(path))) } else { Ok(()) };
    let save = |path: &Path, v: &Value| {
        if let Ok(old) = std::fs::read(path) {
            write_file(&backup.join("editor_projects").join(path.strip_prefix(&drafts).unwrap_or(path)), &old)?;
        }
        gv::write_json_indent1(path, v)
    };
    let changed = |l: &Loaded| match after.iter().find(|a| a.record.same_part(&l.record)) {
        Some(a) => *a != l,
        None => true,
    };
    if let Some(level) = level_of(file) {
        let path = drafts.join(format!("{level}.json"));
        // more than values is gone: the draft would write it again
        if before.iter().any(|l| changed(l) && !by_value(l)) {
            aside(&path)?;
        }
        let values = |list: &[&Loaded]| -> BTreeMap<usize, Edit> {
            let all = list.iter().filter(|l| l.record.part.as_deref() == Some("level3d.bxon")).flat_map(|l| &l.record.edits);
            all.filter(|e| e.kind.is_some()).filter_map(|e| Some((position(e.at.as_deref()?)?, e.clone()))).collect()
        };
        let (was, now) = (values(before), values(after));
        let gone: Vec<usize> = was.keys().filter(|k| !now.contains_key(k)).copied().collect();
        let new: Vec<(&usize, &Edit)> = now.iter().filter(|(k, e)| was.get(k).map(|w| &w.now) != Some(&e.now)).collect();
        if new.is_empty() && (gone.is_empty() || !path.is_file()) {
            return Ok(());
        }
        let mut draft = gv::read_json(&path).filter(Value::is_object).unwrap_or_else(|| json!({"format": "DQXI_LEVEL_EDIT", "map": level}));
        let mut edits = draft["edits"].as_array().cloned().unwrap_or_default();
        edits.retain(|e| e["offset"].as_str().and_then(position).is_none_or(|at| !gone.contains(&at) && !new.iter().any(|(k, _)| **k == at)));
        edits.extend(new.iter().map(|(_, e)| json!({"offset": e.at, "type": e.kind, "value": e.now})));
        draft["edits"] = edits.into();
        return save(&path, &draft);
    }
    if file.starts_with("layout") {
        // named after the path of the layout, which ends in its file
        for l in before.iter().filter(|l| changed(l)).map(|l| l.record.inner.as_deref().unwrap_or("")).chain(after.iter().filter(|a| !before.contains(a)).map(|l| l.record.inner.as_deref().unwrap_or(""))) {
            let stem = l.rsplit('/').next().unwrap_or("").split('.').next().unwrap_or("");
            for e in std::fs::read_dir(drafts.join("layouts")).into_iter().flatten().flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if !stem.is_empty() && name.rsplit("__").next().and_then(|n| n.split('.').next()) == Some(stem) {
                    aside(&e.path())?;
                }
            }
        }
        return Ok(());
    }
    const TABLES: [(&str, &str, &str, &str); 5] = [
        ("gamecmn.pack", "encount_table.bxon", "encounter_tables.json", "rows"),
        ("fieldcmn.pack", "fixed_drop_param.bxon", "loot_tables.json", "fixed_drop_param"),
        ("fieldcmn.pack", "glitter_drop_param.bxon", "loot_tables.json", "glitter_drop_param"),
        ("gamecmn.pack", "level_3dBGTime.bxon", "day_cycle.json", ""),
        ("gamecmn.pack", "level_3dCharaTime.bxon", "day_cycle.json", ""),
    ];
    for (_, part, draft, key) in TABLES.iter().filter(|t| t.0 == file) {
        let edits = |list: &[&Loaded]| -> Vec<Edit> { list.iter().filter(|l| l.record.part.as_deref() == Some(part)).flat_map(|l| l.record.edits.clone()).collect() };
        let (was, now) = (edits(before), edits(after));
        let rows: BTreeSet<usize> = was.iter().filter(|e| !now.contains(e)).chain(now.iter().filter(|e| !was.contains(e))).filter_map(|e| e.row).collect();
        if rows.is_empty() {
            continue;
        }
        let game = std::fs::read(game_path(root, file)).map_err(|e| e.to_string()).and_then(|d| Pack::parse(&d))?;
        let Some(table) = game.entries.iter().find(|e| e.name == *part).map(|e| game.data(e)) else { continue };
        let (_, size, at, _) = rows::geometry(table)?;
        // what the last level save wrote here is no longer its own
        let stem = part.trim_end_matches(".bxon");
        let pack = file.trim_end_matches(".pack");
        for p in [root.join("build/level_save").join(pack).join(part), root.join("game_assets/tables").join(pack).join(format!("{stem}.patched.bxon"))] {
            if let Ok(mut d) = std::fs::read(&p) {
                for r in &rows {
                    let range = at + r * size..at + (r + 1) * size;
                    if let (Some(to), Some(from)) = (d.get_mut(range.clone()), table.get(range)) {
                        to.copy_from_slice(from);
                    }
                }
                write_file(&p, &d)?;
            }
        }
        let path = drafts.join(draft);
        if key.is_empty() {
            aside(&path)?;
            continue;
        }
        let Some(mut doc) = gv::read_json(&path) else { continue };
        if let Some(list) = doc[*key].as_object_mut() {
            let n = list.len();
            for r in &rows {
                // monster groups go by their number, chests by their row
                let id = if *key == "rows" { table.get(at + r * size + 0x5C..at + r * size + 0x60).map(|b| u32::from_le_bytes(b.try_into().unwrap())) } else { u32::try_from(*r).ok() };
                list.remove(&id.unwrap_or(u32::MAX).to_string());
            }
            if list.len() != n {
                save(&path, &doc)?;
            }
        }
    }
    Ok(())
}

/// Makes the mod from its edit files, for all files where they differ.
pub fn build(root: &Path) -> Result<Installed, String> {
    let files: BTreeSet<String> = refresh(root)?.outside.into_iter().collect();
    let list = list(root)?;
    let done = write_mod(root, &list.iter().collect::<Vec<_>>(), &files)?;
    refresh(root)?;
    Ok(done)
}

/// Keeps the packs as they are and writes their edit files again.
pub fn keep_mod(root: &Path) -> Result<(), String> {
    let files: BTreeSet<String> = refresh(root)?.outside.into_iter().collect();
    let backup = new_backup(root).join("edits");
    for l in list(root)?.iter().filter(|l| files.contains(&l.record.file)) {
        for (path, data) in files_of(l) {
            write_file(&backup.join(&path), &data)?;
            let _ = std::fs::remove_file(edits_dir(root).join(path));
        }
    }
    let mut state: State = gv::read_json(&state_path(root)).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    for f in &files {
        state.files.remove(f);
        state.records.remove(f);
    }
    gv::write_json_indent1(&state_path(root), &serde_json::to_value(&state).map_err(|e| e.to_string())?)?;
    refresh(root).map(|_| ())
}

/// Why this edit (without one: all edits of its part) cannot be taken back here.
pub fn fixed(record: &Record, edit: Option<&Edit>) -> Option<&'static str> {
    if record.edits.iter().any(|e| e.add_row.is_some()) && edit.is_none_or(|e| e.add_row.is_some()) {
        return Some("The game counts new entries, so they can only be removed on the page that made them");
    }
    edit?;
    if record.file == CODE {
        return Some("Undo single code changes on the Code page");
    }
    (level_of(&record.file).is_some() && edit.is_some_and(|e| e.kind.is_none())).then_some("Undo this in the Level Editor, or undo the whole level")
}

/// Takes one edit (or, without one, all edits of its part) out of the mod. A level goes back as a whole, since one draft
/// makes all its files.
pub fn revert(root: &Path, record: &Record, edit: Option<&Edit>) -> Result<Installed, String> {
    revert_all(root, &[(record.clone(), edit.cloned())])
}

/// The same for several edits and records in one go.
pub fn revert_all(root: &Path, what: &[(Record, Option<Edit>)]) -> Result<Installed, String> {
    let outside = refresh(root)?.outside;
    let mut all = list(root)?;
    let (mut files, mut drafts) = (BTreeSet::new(), BTreeSet::new());
    for (record, edit) in what {
        if outside.contains(&record.file) {
            return Err("its edit file was changed outside the editor: decide about that first".into());
        }
        if let Some(why) = fixed(record, edit.as_ref()) {
            return Err(why.into());
        }
        if record.file == CODE && all.iter().any(|l| l.record.edits.iter().any(|e| e.add_row.is_some())) {
            return Err("The mod has new entries, and the code holds how many there are".into());
        }
        files.insert(record.file.clone());
        if let (Some(level), None) = (level_of(&record.file), edit) {
            // a level goes as a whole: another of its records took this one along
            if !drafts.insert(level.to_string()) {
                continue;
            }
            let of: BTreeSet<String> = all.iter().map(|l| l.record.file.clone()).filter(|f| level_of(f) == Some(level)).collect();
            if !of.contains(&record.file) {
                return Err("the edit is no longer there".into());
            }
            all.retain(|l| !of.contains(&l.record.file));
            files.extend(of);
            continue;
        }
        let l = all.iter_mut().find(|l| l.record.same_part(record)).ok_or("the edit is no longer there")?;
        match edit {
            Some(e) => {
                if !l.record.edits.contains(e) {
                    return Err("the edit is no longer there".into());
                }
                l.record.edits.retain(|x| x != e && (e.pair().is_none() || x.pair() != e.pair()));
            }
            None => l.record.edits.clear(),
        }
        if l.record.edits.is_empty() {
            all.retain(|l| !l.record.same_part(record));
        }
    }
    let done = write_mod(root, &all.iter().collect::<Vec<_>>(), &files)?;
    for level in drafts {
        let draft = root.join("editor_projects").join(format!("{level}.json"));
        if draft.is_file() {
            set_aside(&draft, &root.join(&done.backup).join("editor_projects").join(format!("{level}.json")))?;
        }
    }
    refresh(root)?;
    Ok(done)
}

// ------------------------------------------------------------------------------------------ other people's mods

#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    /// the game version it was made for
    pub made_for: String,
    /// edits that only the other mod has, and that both have
    pub added: usize,
    pub same: usize,
    /// files of the mod it changes
    pub files: Vec<String>,
    /// everything the other mod changes, and what this mod has at the same places
    pub hunks: Vec<Hunk>,
    /// what cannot be added
    pub problems: Vec<String>,
    /// what to know about the rest
    pub notes: Vec<String>,
    /// code of their own that the mods have, mine first
    pub own_code: [OwnCode; 2],
    /// all code of this mod goes, and all of the other mod's comes in
    only_their_code: bool,
    /// to move the other mod's code
    room: Option<Arc<Room>>,
    mine: Vec<Loaded>,
    /// `mine` with its code cut into instructions, and without the numbers of new entries in it; `theirs` is too
    lines: Vec<Loaded>,
    /// names of the other mod's new entries
    names: BTreeMap<(&'static str, usize), String>,
    theirs: Vec<Loaded>,
    /// levels that the other mod adds
    levels: Vec<NewLevel>,
    /// levels that this mod added
    my_levels: Vec<String>,
    /// kinds of new entries that are the same in both mods
    same_new: Vec<&'static str>,
}

/// Everything that was chosen in a [`Plan`], to go back to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Choices {
    lines: Vec<(Option<Side>, Option<(String, Vec<u8>)>)>,
    only_their_code: bool,
}

impl Plan {
    pub fn choices(&self) -> Choices {
        Choices { lines: self.hunks.iter().flat_map(|h| &h.lines).map(|l| (l.keep, l.own.clone())).collect(), only_their_code: self.only_their_code }
    }

    pub fn restore(&mut self, c: &Choices) {
        for (l, (keep, own)) in self.hunks.iter_mut().flat_map(|h| &mut h.lines).zip(&c.lines) {
            (l.keep, l.own) = (*keep, own.clone());
        }
        self.only_their_code = c.only_their_code;
    }

    /// Puts an instruction that was written by hand into this line of code. Nothing: back to what was chosen.
    pub fn write_line(&mut self, hunk: usize, line: usize, text: &str) -> Result<(), String> {
        let h = self.hunks.get_mut(hunk).filter(|h| h.code).ok_or("only code can be edited here")?;
        if h.thumb {
            return Err("this function uses short (Thumb) instructions. Edit it in Engine Code after the import".into());
        }
        let l = h.lines.get_mut(line).ok_or("the line is not there")?;
        let text = text.split(';').next().unwrap_or("").trim();
        if text.is_empty() {
            l.own = None;
            return Ok(());
        }
        let at = l.address.ok_or("the line has no address")?;
        let bytes = crate::code_edit::assemble(text, at, "arm").map_err(|e| e.trim_start_matches("line 1: ").to_string())?;
        if bytes.len() != 4 {
            return Err("a line holds exactly one instruction".into());
        }
        l.own = Some((text.to_string(), bytes));
        l.keep.get_or_insert(Side::Mine);
        Ok(())
    }

    /// Functions that would jump into code which is left out: the game crashes there. What is not decided does not count.
    pub fn broken_jumps(&self) -> Vec<String> {
        let lines: HashMap<u32, &Line> = self.hunks.iter().filter(|h| h.code).flat_map(|h| &h.lines).filter_map(|l| Some((l.address?, l))).collect();
        let mut out = BTreeSet::new();
        for (side, own) in [Side::Mine, Side::Theirs].into_iter().zip(&self.own_code) {
            // a line that is in no list is the same in both mods, or only mine has it
            let here = |at: &u32| match lines.get(at) {
                Some(l) => l.own.is_none() && (l.keep == Some(side) || l.keep == Some(Side::Both)),
                None => side == Side::Theirs || !self.only_their_code,
            };
            let gone = |at: &u32| lines.get(at).is_some_and(|l| l.own.is_none() && l.keep.is_some_and(|k| k != side && k != Side::Both) && if side == Side::Mine { l.theirs.is_some() } else { true });
            out.extend(own.jumps.iter().filter(|(from, to, _)| here(from) && gone(to)).map(|j| j.2.clone()));
        }
        out.into_iter().collect()
    }

    /// Lines that were written by hand.
    pub fn edited(&self) -> usize {
        self.hunks.iter().map(Hunk::edited).sum()
    }

    /// Lines that both mods change and that nobody decided about yet.
    pub fn open(&self) -> usize {
        self.hunks.iter().map(Hunk::open).sum()
    }

    pub fn clashes(&self) -> usize {
        self.hunks.iter().map(Hunk::clashes).sum()
    }

    /// Places that both mods change, and those of them that are not decided.
    pub fn conflicts(&self) -> (usize, usize) {
        self.hunks.iter().map(Hunk::conflicts).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    }

    /// Lines of the other mod, and how many of them are taken.
    pub fn taken(&self) -> (usize, usize) {
        self.hunks.iter().map(Hunk::taken).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    }

    fn code_hunks(&self) -> impl Iterator<Item = &Hunk> {
        self.hunks.iter().filter(|h| h.code)
    }

    /// The code of one mod as a whole. Parts of two programs that use the same place do not work together.
    pub fn take_code(&mut self, side: Side) {
        for h in self.hunks.iter_mut().filter(|h| h.code) {
            if side == Side::Both && h.region.is_none() {
                h.lines.iter_mut().for_each(|l| l.choose(if l.theirs.is_some() { Side::Theirs } else { Side::Mine }));
            } else {
                h.take(side);
            }
        }
        self.only_their_code = side == Side::Theirs;
    }

    /// Whose code was taken as a whole.
    pub fn whose_code(&self) -> Option<Side> {
        if self.only_their_code {
            return Some(Side::Theirs);
        }
        let both = |h: &Hunk| if h.region.is_some() { h.lines.iter().all(|l| l.keep == Some(Side::Both)) } else { h.lines.iter().all(|l| l.theirs.is_none() || l.keep == Some(Side::Theirs)) };
        if self.code_hunks().any(Hunk::moves) && self.code_hunks().all(both) {
            return Some(Side::Both);
        }
        let mine = self.code_hunks().flat_map(|h| &h.lines).all(|l| l.keep == Some(Side::Mine));
        (mine && self.code_hunks().next().is_some()).then_some(Side::Mine)
    }

    /// The code of both mods can stay: where they collide, the other mod's moves to a free place.
    pub fn can_move(&self) -> bool {
        let regions: Vec<(u32, u32)> = self.code_hunks().filter(|h| h.both).filter_map(|h| h.region).collect();
        !regions.is_empty() && self.code_hunks().all(|h| h.both || h.clashes() == 0 && h.region.is_none()) && self.room.as_ref().is_some_and(|r| r.take_out(&regions).is_ok())
    }

    /// The other mod's code at its new places.
    fn moved(&self, hunks: &[Hunk]) -> Result<Option<Moved>, String> {
        let regions: Vec<(u32, u32)> = hunks.iter().filter(|h| h.moves()).filter_map(|h| h.region).collect();
        match &self.room {
            Some(room) if !regions.is_empty() && !self.only_their_code => room.take_out(&regions).map(Some).map_err(|e| format!("The other mod's code cannot move: {e}")),
            _ => Ok(None),
        }
    }

    /// What the other mod's code is called in the result, where some of it has moved.
    pub fn their_code_now(&self) -> OwnCode {
        match self.moved(&self.hunks) {
            Ok(Some(m)) => self.own_code[1].moved(&m.places, &self.hunks.iter().filter(|h| h.moves()).filter_map(|h| h.region).collect::<Vec<_>>()),
            _ => self.own_code[1].clone(),
        }
    }

    /// Single pieces are chosen from now on.
    pub fn by_piece(&mut self) {
        self.only_their_code = false;
    }

    /// Decides about a function or entry. What belongs to it in other tables goes along.
    pub fn choose(&mut self, at: usize, side: Side) {
        let Some(h) = self.hunks.get_mut(at) else { return };
        let was_both = h.lines.iter().any(|l| l.keep == Some(Side::Both));
        h.take(side);
        let (space, row, new) = (h.space, h.row, h.new);
        if space.is_some() && (new || was_both || side == Side::Both) {
            self.hunks.iter_mut().filter(|h| (h.space, h.row, h.new) == (space, row, new)).for_each(|h| h.take(side));
        }
    }

    /// The name of a new entry of the other mod, by the number it has there.
    pub fn their_name(&self, space: &str, row: usize) -> Option<&str> {
        self.names.iter().find(|((s, r), _)| *s == space && *r == row).map(|(_, n)| n.as_str())
    }

    /// Whose new levels the result has. Theirs replace mine only when that was asked.
    fn levels_from(&self, hunks: &[Hunk]) -> Side {
        let asked = hunks.iter().filter(|h| h.new && h.space == Some("map")).flat_map(|h| &h.lines).next();
        match asked {
            _ if self.levels.is_empty() => Side::Mine,
            Some(l) if l.keep == Some(Side::Theirs) && !l.clash => Side::Both,
            Some(l) => l.keep.unwrap_or(Side::Mine),
            None => Side::Both,
        }
    }

    fn joined(&self, root: &Path, hunks: &[Hunk]) -> Result<Vec<Loaded>, String> {
        let (mut mine, mut theirs) = merge_lines::left(&self.lines, &self.theirs, hunks)?;
        // also in tables where both added the same row, which are in no hunk
        for h in hunks.iter().filter(|h| h.new) {
            match (h.space, h.lines.first().map(|l| (l.keep, l.clash))) {
                (Some(s), Some((Some(Side::Mine), _))) => merge_new::drop_new(&mut theirs, s),
                (Some(s), Some((Some(Side::Theirs), true))) => merge_new::drop_new(&mut mine, s),
                _ => {}
            }
        }
        let level_files: Vec<String> = self.my_levels.iter().flat_map(|l| merge_levels::files_of(l)).map(|f| f.0).collect();
        match self.levels_from(hunks) {
            Side::Mine => {}
            side => {
                theirs.extend(self.levels.iter().flat_map(|l| &l.files).cloned());
                if side == Side::Theirs {
                    mine.retain(|l| !level_files.contains(&l.record.file));
                }
            }
        }
        // what leaves the mod is not changed any more
        let stay = if self.levels_from(hunks) == Side::Theirs { &[][..] } else { &level_files[..] };
        let grows = [&self.lines, &self.theirs].iter().any(|l| l.iter().any(|l| merge_new::space_of(&l.record).is_some() && (l.stored.is_some() || l.record.edits.iter().any(|e| e.add_row.is_some()))));
        let both: BTreeSet<(&'static str, usize)> = hunks.iter().filter(|h| h.lines.iter().any(|l| l.keep == Some(Side::Both))).filter_map(|h| Some((h.space?, h.row?))).collect();
        let mut game = (grows || !both.is_empty()).then(|| merge_new::Game::new(root));
        if let Some(game) = &mut game {
            merge_new::renumber(game, &merge_new::Before { mine: &self.lines, theirs: &self.theirs, same: &self.same_new, levels: stay }, &mut mine, &mut theirs, &both)?;
        }
        let mut all = merge_lines::union(mine, theirs);
        if self.only_their_code {
            all.retain(|l| l.record.file != CODE);
            all.extend(self.theirs.iter().filter(|l| l.record.file == CODE).cloned());
        }
        let own: Vec<Edit> = hunks.iter().flat_map(|h| &h.lines).filter_map(|l| Some((l.address?, l.own.as_ref()?))).map(|(at, (_, bytes))| Edit { at: Some(format!("0x{:X}", at - gv::BASE)), now: Some(bytes.iter().map(|b| format!("{b:02x}")).collect::<String>().into()), ..Default::default() }).collect();
        if !own.is_empty() && !self.only_their_code {
            if !all.iter().any(|l| l.record.file == CODE) {
                all.push(Loaded { record: Record::new(CODE, None, None), stored: None });
            }
            let code = all.iter_mut().find(|l| l.record.file == CODE).ok_or("no code")?;
            code.record.edits.extend(own);
            code.record.edits.sort_by_key(|e| e.range().map(|r| r.start));
        }
        if let Some(m) = self.moved(hunks)? {
            let now = code_of(root, &all)?;
            if !all.iter().any(|l| l.record.file == CODE) {
                all.push(Loaded { record: Record::new(CODE, None, None), stored: None });
            }
            let code = all.iter_mut().find(|l| l.record.file == CODE).ok_or("no code")?;
            // a place where this mod's code was chosen does not lead there
            let leads = m.patches.iter().filter(|(a, (was, _))| crate::program::word(&now, **a) == *was).map(|(a, (_, w))| (*a, *w));
            let words: BTreeMap<u32, u32> = m.words.iter().map(|(a, w)| (*a, *w)).chain(leads).collect();
            let at = |a: u32| (a - gv::BASE) as usize;
            code.record.edits.retain(|e| e.range().is_none_or(|r| words.range(gv::BASE + (r.start as u32 & !3)..gv::BASE + r.end as u32).next().is_none()));
            code.record.edits.extend(words.iter().map(|(a, w)| Edit { at: Some(format!("0x{:X}", at(*a))), now: Some(w.to_le_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>().into()), ..Default::default() }));
            code.record.edits.sort_by_key(|e| e.range().map(|r| r.start));
        }
        if let Some(game) = &mut game {
            merge_new::grow(game, &mut all)?;
        }
        Ok(all)
    }

    /// The game's code with the other mod alone.
    pub fn their_code(&self, root: &Path) -> Result<Vec<u8>, String> {
        code_of(root, &self.theirs)
    }

    /// The game's code as it would be now. What is not decided counts as mine.
    pub fn merged_code(&self, root: &Path) -> Result<Vec<u8>, String> {
        let mut hunks = self.hunks.clone();
        hunks.iter_mut().flat_map(|h| &mut h.lines).for_each(|l| _ = l.keep.get_or_insert(Side::Mine));
        code_of(root, &self.joined(root, &hunks)?)
    }

    /// Decides everything that conflicts; of a function both rewrote, all of it.
    pub fn take_all(&mut self, side: Side) {
        for i in (0..self.hunks.len()).filter(|i| self.hunks[*i].clashes() > 0).collect::<Vec<_>>() {
            self.choose(i, side);
        }
    }

    /// The line called `what`, to decide about it.
    pub fn line(&mut self, what: &str) -> Option<&mut Line> {
        self.hunks.iter_mut().flat_map(|h| &mut h.lines).find(|l| l.what.ends_with(what))
    }
}

pub(crate) fn code_of(root: &Path, list: &[Loaded]) -> Result<Vec<u8>, String> {
    let game = std::fs::read(game_path(root, CODE)).map_err(|e| e.to_string())?;
    match list.iter().find(|l| l.record.file == CODE) {
        Some(Loaded { stored: Some(d), .. }) => Ok(d.clone()),
        Some(l) => apply_bytes(&l.record, &game),
        None => Ok(game),
    }
}

/// Puts this program into `list`.
pub(crate) fn set_code(root: &Path, list: &mut Vec<Loaded>, code: &[u8]) -> Result<(), String> {
    let game = std::fs::read(game_path(root, CODE)).map_err(|e| e.to_string())?;
    let mut names = Names::load(root);
    names.functions = gv::functions(root);
    names.functions.sort_by_key(|f| f.address);
    list.retain(|l| l.record.file != CODE);
    list.extend(describe(&names, CODE, Some(&game), code));
    Ok(())
}

/// Name and size of what is in a package.
type Files = Vec<(String, Vec<u8>)>;

/// Where the mod is in a package: `luma/titles/<id>/` or an emulator's `mods/<id>/`, a folder around everything, or none.
fn top_of(names: &[String]) -> String {
    let after = |n: &str, id: &dyn Fn(&str) -> bool| {
        let mut at = 0;
        n.split_inclusive('/').find_map(|p| {
            at += p.len();
            p.strip_suffix('/').filter(|p| id(p)).map(|_| n[..at].to_string())
        })
    };
    let ours = |p: &str| p.eq_ignore_ascii_case(crate::azahar::TITLE);
    let any = |p: &str| p.len() == 16 && p.chars().all(|c| c.is_ascii_hexdigit());
    if let Some(p) = names.iter().find_map(|n| after(n, &ours)).or_else(|| names.iter().find_map(|n| after(n, &any))) {
        return p;
    }
    let start = |n: &String| {
        let mut at = 0;
        n.split_inclusive('/').find_map(|p| {
            let here = at;
            at += p.len();
            (["romfs/", "exefs/", "edits/", "code/"].contains(&p) || ["code.ips", "code.bin", "mod.json"].contains(&p)).then(|| n[..here].to_string())
        })
    };
    names.iter().filter_map(start).min_by_key(String::len).unwrap_or_default()
}

/// The files of the mod in a folder or .zip, or a `code.ips` by itself. `exefs/code.ips` and `code.ips` are the same.
fn read_package(path: &Path) -> Result<Files, String> {
    let wanted = |rel: &str| ["romfs/", "edits/", "code/", "exefs/"].iter().any(|p| rel.starts_with(p)) || ["code.ips", "code.bin", "mod.json"].contains(&rel);
    let mut files: Files = if path.is_dir() {
        let mut all = Vec::new();
        gv::walk_files(path, &mut all);
        let names: Vec<String> = all.iter().map(|p| p.strip_prefix(path).unwrap_or(p).to_string_lossy().replace('\\', "/")).collect();
        let top = top_of(&names);
        // whatever else is in the folder does not belong to the mod
        let of_mod = names.iter().zip(&all).filter_map(|(n, p)| Some((n.strip_prefix(&top).filter(|n| wanted(n))?.to_string(), p)));
        of_mod.map(|(n, p)| std::fs::read(p).map(|d| (n, d)).map_err(|e| format!("{}: {e}", p.shown()))).collect::<Result<_, _>>()?
    } else {
        let data = std::fs::read(path).map_err(|e| e.to_string())?;
        if is_ips(&data) {
            return Ok(vec![("code.ips".into(), data)]);
        }
        if !data.starts_with(b"PK") {
            return Err("it is not a mod: choose a .zip, a code.ips or a folder".into());
        }
        let all = gv::read_zip_entries(&data)?;
        if let Some((bad, _)) = all.iter().find(|(n, _)| !safe(n)) {
            return Err(format!("it has a file outside its folder: {bad:?}"));
        }
        let top = top_of(&all.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>());
        all.into_iter().filter_map(|(n, d)| Some((n.strip_prefix(&top).filter(|n| wanted(n))?.to_string(), d))).collect()
    };
    if let Some((bad, _)) = files.iter().find(|(n, _)| !safe(n)) {
        return Err(format!("it has a file outside its folder: {bad:?}"));
    }
    for (n, _) in &mut files {
        if ["exefs/code.ips", "exefs/code.bin"].contains(&n.as_str()) {
            *n = n["exefs/".len()..].to_string();
        }
    }
    Ok(files)
}

fn is_ips(data: &[u8]) -> bool {
    data.starts_with(b"PATCH")
}

/// The name of a mod that does not say it: the folder or file it came in, not the "exefs" or "0004…" inside of it.
fn name_from(path: &Path) -> String {
    let of_any_mod = |p: &str| ["luma", "titles", "exefs", "romfs", "mods", "load", "mod"].contains(&p) || p.len() == 16 && p.chars().all(|c| c.is_ascii_hexdigit());
    // where files are put that have no folder of their own
    let anywhere = |p: &str| ["downloads", "desktop", "documents"].contains(&p);
    let names = path.ancestors().enumerate().filter_map(|(i, a)| if i == 0 && path.is_file() { a.file_stem() } else { a.file_name() });
    let name = names.filter_map(|n| n.to_str()).find(|n| !of_any_mod(&n.to_lowercase()) && !(path.is_file() && n.eq_ignore_ascii_case("code"))).unwrap_or_default();
    if path.is_file() && anywhere(&name.to_lowercase()) { path.file_name().unwrap_or_default().to_string_lossy().into_owned() } else { name.into() }
}

/// The game's files of each installed version.
struct Bases {
    root: PathBuf,
    active: String,
    manifests: HashMap<String, Value>,
    /// files of the levels this project added: they look like the game's, but other people do not have them
    own: BTreeSet<String>,
}

impl Bases {
    fn load(root: &Path) -> Bases {
        let manifests = gv::installed(root).into_iter().filter_map(|n| Some((n.clone(), gv::load_manifest(root, &n).ok()?))).collect();
        let own = rows::new_levels(root).iter().flat_map(|l| merge_levels::files_of(l)).map(|f| f.0).collect();
        Bases { root: root.into(), active: gv::active(root), manifests, own }
    }

    fn file(&self, version: &str, file: &str) -> Option<Vec<u8>> {
        if file == CODE {
            return std::fs::read(gv::code_path(&self.root, Some(version))).ok();
        }
        if self.own.contains(file) {
            return None;
        }
        if version != self.active && self.manifests.contains_key(version) {
            let key = format!("game_data/romfs/{file}");
            if let Some(d) = gv::expected(&key, version, &self.manifests) {
                return std::fs::read(gv::blob_path(&self.root, d)).ok();
            }
        }
        std::fs::read(self.root.join("game_data/romfs").join(file)).ok()
    }

    /// The version whose files are the closest to these.
    fn closest(&self, files: &[(String, Vec<u8>)]) -> String {
        let far = |version: &str| -> usize {
            files
                .iter()
                .filter_map(|(f, now)| {
                    let was = self.file(version, f)?;
                    if f == CODE {
                        return Some(gv::runs(&was, now, 0).iter().map(|(a, b)| b - a).sum());
                    }
                    let (Ok(w), Ok(n)) = (Pack::parse(&was), Pack::parse(now)) else { return Some(usize::from(was != *now)) };
                    let parts = w.entries.iter().zip(&n.entries).map(|(a, b)| (w.data(a), n.data(b))).filter(|(a, b)| a != b);
                    Some(parts.map(|(a, b)| 1 + a.len().abs_diff(b.len()) + gv::runs(a, b, 0).iter().map(|(x, y)| y - x).sum::<usize>()).sum())
                })
                .sum()
        };
        let mut others: Vec<&String> = self.manifests.keys().filter(|n| **n != self.active).collect();
        others.sort();
        std::iter::once(&self.active).chain(others).min_by_key(|v| far(v)).cloned().unwrap_or_default()
    }
}

/// What adding the mod at `path` (a folder or .zip: an edit package, a `mod` folder, or a console's `luma` folder) would
/// do. Nothing is written.
pub fn plan(root: &Path, path: &Path) -> Result<Plan, String> {
    // the parsers of the game's files expect files that are whole
    std::panic::catch_unwind(|| plan_inner(root, path)).unwrap_or_else(|_| Err("the file is damaged or not a mod for this game".into()))
}

fn plan_inner(root: &Path, path: &Path) -> Result<Plan, String> {
    let waiting = refresh(root)?.outside;
    if !waiting.is_empty() {
        return Err(format!("the edit files of {} were changed outside the editor: decide about them first (File > Changes in the mod)", waiting.join(", ")));
    }
    let files = read_package(path)?;
    let get = |name: &str| files.iter().find(|(n, _)| n == name).map(|(_, d)| d);
    let info: Value = get("mod.json").and_then(|d| serde_json::from_slice(d).ok()).unwrap_or_default();
    let said = |k: &str| info[k].as_str().unwrap_or("").to_string();
    let mut plan = Plan { name: said("name"), version: said("version"), author: said("author"), description: said("description"), made_for: said("made_for"), ..Default::default() };
    let below = |dir: &str| -> Files { files.iter().filter_map(|(n, d)| Some((n.strip_prefix(dir)?.to_string(), d.clone()))).collect() };
    let mut whole = below("romfs/");
    let bases = Bases::load(root);
    if whole.is_empty() && get("code.bin").or(get("code/code.bin")).or(get("code.ips")).is_none() {
        plan.theirs = load(below("edits/"))?;
    } else {
        let program = get("code.bin").or(get("code/code.bin"));
        if let Some(ips) = get("code.ips") {
            // made on the cartridge's code, or on the code.bin next to it
            let code = program.cloned().map_or_else(|| std::fs::read(gv::retail_code_path(root)).map_err(|e| e.to_string()), Ok)?;
            whole.push((CODE.into(), gv::apply_ips(&code, ips).map_err(|e| format!("code.ips: {e}"))?));
        } else if let Some(d) = program {
            whole.push((CODE.into(), d.clone()));
        }
        plan.made_for = bases.closest(&whole);
        let mut names = Names::load(root);
        names.functions = if whole.iter().any(|(f, _)| f == CODE) { gv::functions(root) } else { Vec::new() };
        names.functions.sort_by_key(|f| f.address);
        for (f, now) in &whole {
            plan.theirs.extend(describe(&names, f, bases.file(&plan.made_for, f).as_deref(), now));
        }
    }
    if plan.name.is_empty() {
        plan.name = name_from(path);
    }
    if plan.theirs.is_empty() {
        return Err("it changes nothing in the game, or it is not a mod for this game".into());
    }
    if plan.made_for.is_empty() {
        plan.made_for = bases.active.clone();
    }
    if path.is_file() && is_ips(files.first().map_or(&[], |(_, d)| d)) && path.parent().is_some_and(|p| p.join("romfs").is_dir()) {
        plan.notes.push("Only the code.ips is added. There is a romfs folder next to it: to add that too, choose the folder that both are in".into());
    }
    plan.mine = list(root)?;
    plan.lines = merge_lines::split(&plan.mine);
    plan.theirs = merge_lines::split(&plan.theirs);
    let mut game = merge_new::Game::new(root);
    for l in plan.theirs.iter().filter(|l| merge_new::is_first(&l.record)) {
        let space = merge_new::space_of(&l.record).unwrap_or("");
        plan.names.extend(l.record.edits.iter().filter_map(|e| Some(((space, e.row?), e.name.clone()?))));
    }
    let code = if plan.theirs.iter().any(|l| l.record.file == CODE) { std::fs::read(game_path(root, CODE)).ok() } else { None };
    let code = code.map(|c| merge_lines::Code::load(root, c));
    (plan.levels, _) = match merge_levels::take_out(root, &mut game, &plan.mine, &mut plan.theirs, &info["levels"])? {
        (levels, true) => {
            plan.same_new.push("map");
            (levels, true)
        }
        other => other,
    };
    plan.my_levels = rows::new_levels(root);
    for (n, l) in plan.levels.iter().enumerate() {
        let row = game.count("map")? + n;
        plan.names.insert(("map", row), l.title.clone());
    }
    check(root, &mut plan);
    merge_new::strip(&mut game, &mut plan.lines)?;
    if let Err(e) = merge_new::strip(&mut game, &mut plan.theirs) {
        plan.notes.push(format!("Its new entries may not work: {e}"));
    }
    plan.same_new.extend(merge_new::same(&plan.lines, &plan.theirs));
    let chests = |list: &[Loaded]| list.iter().any(|l| merge_new::space_of(&l.record) == Some("chest"));
    if chests(&plan.lines) && chests(&plan.theirs) && let Some(used) = crate::editor_index::chest_users(root) {
        merge_levels::part_chests(&mut game, &plan.lines, &mut plan.theirs, |row| !used.contains_key(&row.to_string()))?;
    }
    compare(&mut plan, code.as_ref());
    merge_new::names(&mut game, &mut plan.hunks, &plan.theirs);
    let titles = |m: &Py| Some(m.get("title").or(m.get("name"))?.as_str()?.to_string());
    let my_titles = rows::registry(root).get("maps").and_then(Py::as_list).unwrap_or(&[]).iter().filter_map(titles).collect();
    merge_new::tell(&mut game, &mut plan.hunks, [&plan.lines, &plan.theirs], [my_titles, plan.levels.iter().map(|l| l.title.clone()).collect()]);
    if plan.hunks.iter().any(|h| h.new && h.both) {
        let list = merge_new::unclear(&mut game, &plan.theirs);
        if !list.is_empty() {
            plan.notes.push(format!("Its new entries get new numbers. These parts may still use the old ones, so check them in the game: {}", list.join(", ")));
        }
    }
    let changed: BTreeSet<&String> = plan.theirs.iter().chain(plan.levels.iter().flat_map(|l| &l.files)).map(|l| &l.record.file).collect();
    plan.files = changed.into_iter().cloned().collect();
    let levels: BTreeSet<&str> = plan.theirs.iter().filter(|l| !by_value(l)).filter_map(|l| level_of(&l.record.file)).collect();
    if !levels.is_empty() {
        let list = levels.into_iter().collect::<Vec<_>>().join(", ");
        plan.notes.push(format!("The Level Editor does not show everything this mod changes in {list}. Saving such a level here replaces the mod's version of it"));
    }
    // a code.ips for the Japanese game is fine in a translation when all of it fits
    let only_code = plan.theirs.iter().all(|l| l.record.file == CODE) && plan.problems.is_empty();
    if version_differs(&bases, &plan.made_for) && !only_code {
        plan.notes.push(format!("It was made for another version of the game ({})", plan.made_for));
    }
    Ok(plan)
}

fn version_differs(b: &Bases, made_for: &str) -> bool {
    made_for != b.active
}

/// Puts what both mods change next to each other.
fn compare(plan: &mut Plan, code: Option<&merge_lines::Code>) {
    let c = merge_lines::compare(&plan.lines, &plan.theirs, code);
    (plan.added, plan.same, plan.hunks, plan.own_code) = (c.added, c.same, c.hunks, c.own);
    plan.room = c.room.map(Arc::new);
    // both keep working, so there is nothing to ask
    if plan.can_move() {
        plan.hunks.iter_mut().filter(|h| h.region.is_some()).for_each(|h| h.take(Side::Both));
    }
    let (lines, theirs) = (&plan.lines, &plan.theirs);
    for h in plan.hunks.iter_mut().filter(|h| !h.code && (h.new || h.row.is_some())) {
        h.both = h.space.is_some_and(|s| merge_new::can_keep_both(s, h.new, [lines, theirs])) && (!h.new || h.clashes() > 0);
        // nothing is lost, so there is nothing to ask
        if h.new && h.both {
            h.take(Side::Both);
        }
    }
}

/// Leaves out what does not fit this version of the game, and says so.
fn check(root: &Path, plan: &mut Plan) {
    let names = Names::load(root);
    let mut bad = Vec::new();
    for (i, l) in plan.theirs.iter().enumerate() {
        let f = &l.record.file;
        let fits = if f != CODE && !safe(f) { Err("not a file of the game".to_string()) } else { make(&names, std::fs::read(game_path(root, f)).ok().as_deref(), &[l], false).map(|_| ()) };
        if let Err(e) = fits {
            plan.problems.push(e);
            bad.push(i);
        }
    }
    if bad.is_empty() {
        return;
    }
    let mut i = 0;
    plan.theirs.retain(|_| {
        i += 1;
        !bad.contains(&(i - 1))
    });
}

/// Adds the other mod with the choices made in `plan.hunks`.
pub fn install(root: &Path, plan: &Plan) -> Result<Installed, String> {
    if !refresh(root)?.outside.is_empty() || list(root)? != plan.mine {
        return Err("your mod changed since the comparison: compare again".into());
    }
    let damaged = "a file of the other mod is damaged";
    let mut all = std::panic::catch_unwind(|| plan.joined(root, &plan.hunks)).unwrap_or_else(|_| Err(damaged.into()))?;
    let keep = plan.levels_from(&plan.hunks);
    // the files of their levels do not go over the game's: there are none
    let new_files: BTreeSet<String> = plan.levels.iter().filter(|_| keep != Side::Mine).flat_map(|l| &l.files).map(|l| l.record.file.clone()).collect();
    let (level_files, rest) = all.into_iter().partition::<Vec<_>, _>(|l| new_files.contains(&l.record.file));
    all = rest;
    let of = |list: &[Loaded], f: &str| list.iter().filter(|l| l.record.file == f).cloned().collect::<Vec<_>>();
    // new entries also change files that the other mod does not
    let files: BTreeSet<String> = plan.theirs.iter().chain(&all).chain(&plan.lines).map(|l| l.record.file.clone()).filter(|f| of(&plan.lines, f) != of(&all, f)).collect();
    if files.contains(CODE) && all.iter().any(|l| l.record.file == CODE && l.stored.is_none()) {
        let code = code_of(root, &all)?;
        set_code(root, &mut all, &code)?;
    }
    // what it does not touch stays word for word; `lines` has the code in pieces
    all.retain(|l| files.contains(&l.record.file));
    all.extend(plan.mine.iter().filter(|l| !files.contains(&l.record.file)).cloned());
    let mut entries = Vec::new();
    let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<Installed, String> {
        let rows = if level_files.is_empty() { Vec::new() } else { merge_levels::names(&mut merge_new::Game::new(root), &all)? };
        for l in plan.levels.iter().filter(|_| keep != Side::Mine) {
            let of_level: BTreeSet<&String> = l.files.iter().map(|f| &f.record.file).collect();
            let files: Vec<(String, Vec<u8>)> = level_files.iter().filter(|f| of_level.contains(&f.record.file)).filter_map(|f| Some((f.record.file.clone(), f.stored.clone()?))).collect();
            let row = rows.iter().position(|n| *n == l.name).ok_or_else(|| format!("the new level {} has no entry", l.name))?;
            let donor = merge_levels::donor_of(root, l).ok_or("the game's levels are not there")?;
            entries.push(rows::derive_level(root, &l.name, merge_new::first_new("map") + row, &l.title, &donor, &files)?);
        }
        write_mod(root, &all.iter().collect::<Vec<_>>(), &files)
    }))
    .unwrap_or_else(|_| Err(damaged.into()));
    let mut done = match made {
        Ok(d) => d,
        Err(e) => {
            // the game's files have none of these names
            for p in entries.iter().flat_map(rows::derived_of) {
                let p = root.join(p);
                let _ = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
            }
            return Err(e);
        }
    };
    for l in level_files {
        if let Some(d) = l.stored {
            write_file(&mod_path(root, &l.record.file), &d)?;
            done.files.push(l.record.file);
        }
    }
    let gone: &[String] = if keep == Side::Theirs { &plan.my_levels } else { &[] };
    if !gone.is_empty() {
        let backup = if done.backup.is_empty() { new_backup(root) } else { root.join(&done.backup) };
        take_away(root, gone, &backup)?;
        done.backup = backup.strip_prefix(root).unwrap_or(&backup).to_string_lossy().replace('\\', "/");
    }
    let new = merge_new::added(&all);
    if !entries.is_empty() || !new.is_empty() || plan.mine.iter().any(|l| merge_new::space_of(&l.record).is_some_and(|_| l.record.edits.iter().any(|e| e.add_row.is_some()))) {
        rows::register(root, &new, (entries, gone))?;
    }
    refresh(root)?;
    Ok(done)
}

/// Moves all files of levels that this project added into the backup.
fn take_away(root: &Path, levels: &[String], backup: &Path) -> Result<(), String> {
    let list = rows::registry(root);
    for level in levels {
        let entry = list.get("maps").and_then(|m| m.as_list()?.iter().find(|m| m.get("name").and_then(Py::as_str) == Some(level)).cloned());
        let own = merge_levels::files_of(level).map(|(f, _)| format!("mod/romfs/{f}"));
        let all = entry.iter().flat_map(rows::derived_of).chain(own).chain([format!("editor_projects/{level}.json")]);
        for p in all.filter(|p| p.contains(level.as_str())) {
            let from = root.join(&p);
            let mut files = Vec::new();
            if from.is_dir() {
                gv::walk_files(&from, &mut files);
            } else if from.is_file() {
                files.push(from.clone());
            }
            for f in files {
                set_aside(&f, &backup.join(f.strip_prefix(root).unwrap_or(&f)))?;
            }
            if from.is_dir() {
                std::fs::remove_dir_all(&from).map_err(|e| format!("{p}: {e}"))?;
            }
        }
    }
    Ok(())
}

/// Writes the mod as one file for others: its description and the edits, not the game's packs.
pub fn share(root: &Path, to: &Path) -> Result<usize, String> {
    if !refresh(root)?.outside.is_empty() {
        return Err("edit files were changed outside the editor: decide about them first".into());
    }
    let mut list = list(root)?;
    // nobody else has the files that the edits of a new level belong to
    let mut titles = serde_json::Map::new();
    for m in rows::registry(root).get("maps").and_then(Py::as_list).unwrap_or(&[]) {
        let Some(level) = m.get("name").and_then(Py::as_str) else { continue };
        titles.insert(level.into(), m.get("title").and_then(Py::as_str).unwrap_or(level).into());
        for (f, _) in merge_levels::files_of(level) {
            if let Ok(d) = std::fs::read(mod_path(root, &f)) {
                list.retain(|l| l.record.file != f);
                list.push(whole(Record::new(&f, None, None), &d));
            }
        }
    }
    if list.is_empty() {
        return Err("the mod has no edits yet".into());
    }
    let mut info = gv::read_json(&root.join("mod/mod.json")).filter(Value::is_object).unwrap_or_else(|| json!({}));
    info["made_for"] = gv::active(root).into();
    if !titles.is_empty() {
        info["levels"] = titles.into();
    }
    let mut files = vec![("mod.json".to_string(), serde_json::to_vec_pretty(&info).map_err(|e| e.to_string())?)];
    files.extend(list.iter().flat_map(files_of).map(|(p, d)| (format!("edits/{p}"), d)));
    write_file(to, &write_zip(&files)?)?;
    Ok(list.iter().map(|l| l.record.edits.len().max(1)).sum())
}

pub fn write_zip(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let (mut out, mut index) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        let packed = z.write_all(data).and_then(|()| z.finish()).map_err(|e| e.to_string())?;
        let too_big = |_| format!("{name} is too big for a zip");
        let (size, full) = (u32::try_from(packed.len()).map_err(too_big)?, u32::try_from(data.len()).map_err(too_big)?);
        let at = u32::try_from(out.len()).map_err(too_big)?;
        // version 2.0, UTF-8 name, deflate, 1 January 1980
        let mut head = Vec::new();
        for v in [20u16, 0x0800, 8, 0, 0x21] {
            head.extend(v.to_le_bytes());
        }
        for v in [crate::bps::crc32(data), size, full] {
            head.extend(v.to_le_bytes());
        }
        head.extend((name.len() as u16).to_le_bytes());
        head.extend([0, 0]);
        out.extend(b"PK\x03\x04");
        out.extend(&head);
        out.extend(name.as_bytes());
        out.extend(packed);
        index.extend(b"PK\x01\x02\x14\x00");
        index.extend(&head);
        index.extend([0; 10]);
        index.extend(at.to_le_bytes());
        index.extend(name.as_bytes());
    }
    let count = u16::try_from(files.len()).map_err(|_| "too many files for a zip")?;
    let (at, size) = (out.len() as u32, index.len() as u32);
    out.extend(index);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0, 0]);
    Ok(out)
}
