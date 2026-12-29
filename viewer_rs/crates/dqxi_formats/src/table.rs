//! BXON parameter tables by row and field name: port of `Schemas` / `Table` in `tools/table_edit.py`
//! (schema expansion, row geometry, typed reads, in-place scalar writes, string blocks).

use crate::json::Py;
use std::path::Path;

const MARK: &[u8] = b"&&&&";

pub(crate) fn width(kind: &str) -> Option<usize> {
    match kind {
        "u8" => Some(1),
        "u16" => Some(2),
        "u32" | "s32" | "f32" => Some(4),
        _ => None,
    }
}

/// One field of a resolved schema.
#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub offset: usize,
    pub kind: String,
    /// the whole schema entry (range, enum, ref, ...)
    pub spec: Py,
}

/// `_expand`: a schema entry with `count` becomes numbered fields (u8: `_00` hex from 0, else `_01` from 1).
fn expand(spec: &Py) -> Vec<Field> {
    let get_i = |k: &str| spec.get(k).and_then(Py::as_int);
    let name = spec.get("name").and_then(Py::as_str).unwrap_or("").to_string();
    let kind = spec.get("type").and_then(Py::as_str).unwrap_or("").to_string();
    let offset = get_i("offset").unwrap_or(0) as usize;
    let count = get_i("count").unwrap_or(1).max(1) as usize;
    let mut base = spec.clone();
    if let Py::Dict(items) = &mut base {
        items.retain(|(k, _)| k != "count");
    }
    if count <= 1 {
        return vec![Field { name, offset, kind, spec: base }];
    }
    let w = width(&kind).unwrap_or(1);
    (0..count)
        .map(|i| {
            let n = if kind == "u8" { format!("{name}_{i:02x}") } else { format!("{name}_{:02}", i + 1) };
            let mut s = base.clone();
            s.set("offset", (offset + i * w) as i64).set("name", n.as_str());
            Field { name: n, offset: offset + i * w, kind: kind.clone(), spec: s }
        })
        .collect()
}

/// `fnmatch.fnmatchcase` for `*` and `?` (the only wildcards the schema file uses).
fn fnmatch(name: &str, pat: &str) -> bool {
    fn go(n: &[char], p: &[char]) -> bool {
        match p.first() {
            None => n.is_empty(),
            Some('*') => (0..=n.len()).any(|i| go(&n[i..], &p[1..])),
            Some('?') => !n.is_empty() && go(&n[1..], &p[1..]),
            Some(c) => n.first() == Some(c) && go(&n[1..], &p[1..]),
        }
    }
    go(&name.chars().collect::<Vec<_>>(), &pat.chars().collect::<Vec<_>>())
}

/// `tools/table_schemas.json` with exact entries and wildcard patterns.
pub struct Schemas {
    doc: Py,
}

/// A resolved schema: the entry plus its expanded field list.
#[derive(Clone, Debug)]
pub struct Schema {
    pub entry: Py,
    pub fields: Vec<Field>,
}

impl Schemas {
    pub fn load(root: &Path) -> Result<Schemas, String> {
        Ok(Schemas { doc: crate::json::load_file(&root.join("tools").join("table_schemas.json"))? })
    }

    pub fn get(&self, table: &str) -> Option<Schema> {
        let table = table.replace('\\', "/");
        let entry = self.doc.get("tables").and_then(|t| t.get(&table)).cloned().or_else(|| {
            self.doc.get("patterns")?.items().iter().find(|(p, _)| fnmatch(&table, p)).map(|(_, v)| v.clone())
        })?;
        let fields = entry.get("fields").and_then(Py::as_list).unwrap_or(&[]).iter().flat_map(expand).collect();
        Some(Schema { entry, fields })
    }
}

/// A typed field value (`Table.read`).
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Int(i64),
    Float(f64),
    Str(String),
}

impl Val {
    pub fn as_i64(&self) -> i64 {
        match self {
            Val::Int(i) => *i,
            Val::Float(f) => *f as i64,
            Val::Str(_) => 0,
        }
    }
    pub fn text(&self) -> String {
        match self {
            Val::Str(s) => s.clone(),
            Val::Int(i) => i.to_string(),
            Val::Float(f) => crate::json::py_float(*f),
        }
    }
}

/// `decode_string`: ASCII asset ids vs UTF-16 text (ruby tags reduced to their base text).
pub fn decode_string(payload: &[u8]) -> String {
    let mut end = payload.len();
    while end > 0 && payload[end - 1] == b'@' {
        end -= 1;
    }
    let mut body = &payload[..end];
    // an id in ASCII ends with one zero byte, UTF-16 with two; hiragana can be printable ASCII byte by byte
    let utf16 = body.ends_with(b"\0\0");
    if utf16 {
        body = &body[..body.len() - 2];
    } else if body.ends_with(b"\0") {
        body = &body[..body.len() - 1];
    }
    if body.is_empty() {
        return String::new();
    }
    if !utf16 && body.iter().all(|&b| (0x20..0x7F).contains(&b)) {
        return String::from_utf8_lossy(body).into_owned();
    }
    let units: Vec<u16> = body.chunks(2).map(|c| if c.len() == 2 { u16::from_le_bytes([c[0], c[1]]) } else { 0xFFFD }).collect();
    // a dangling odd byte became one U+FFFD above, like Python's "replace"
    crate::catalogs::plain_jp(&String::from_utf16_lossy(&units))
}

/// One table: the raw BXON bytes, where each row starts, and its schema.
pub struct Table {
    pub name: String,
    pub schema: Option<Schema>,
    pub raw: Vec<u8>,
    pub rows: Vec<usize>,
    pub row_size: usize,
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from > hay.len() {
        return None;
    }
    hay[from..].windows(needle.len()).position(|w| w == needle).map(|i| i + from)
}

impl Table {
    pub fn new(schemas: &Schemas, table: &str, data: Vec<u8>) -> Result<Table, String> {
        let name = table.replace('\\', "/");
        let schema = schemas.get(&name);
        if data.len() < 0x28 || &data[..4] != b"BXON" {
            return Err(format!("{name} is not a BXON file"));
        }
        let count = u32::from_le_bytes(data[0x20..0x24].try_into().unwrap()) as usize;
        let rel = u32::from_le_bytes(data[0x24..0x28].try_into().unwrap()) as usize;
        let root = 0x24 + rel;
        let (rows, row_size) = if count == 0 || count > 1_000_000 {
            (vec![], 0)
        } else {
            let end = find(&data, MARK, root).unwrap_or(data.len());
            let size = (end as i64 - root as i64) / count as i64;
            if size <= 0 || end as i64 - root as i64 != size * count as i64 {
                let s = size.max(4) as usize;
                ((0..count).map(|i| root + i * s).collect(), s)
            } else {
                ((0..count).map(|i| root + i * size as usize).collect(), size as usize)
            }
        };
        Ok(Table { name, schema, raw: data, rows, row_size })
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn fields(&self) -> &[Field] {
        self.schema.as_ref().map(|s| &s.fields[..]).unwrap_or(&[])
    }

    pub fn field(&self, name: &str) -> Result<&Field, String> {
        self.fields().iter().find(|f| f.name == name).ok_or_else(|| format!("{} has no field {name:?}", self.name))
    }

    fn u32_at(&self, at: usize) -> Result<u32, String> {
        self.raw.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| "unpack_from out of range".to_string())
    }

    fn string_at(&self, row: usize, offset: usize) -> Result<String, String> {
        let at = self.rows[row] + offset;
        let rel = self.u32_at(at)?;
        if rel == 0 {
            return Ok(String::new());
        }
        let target = (at as u64 + rel as u64) as u32 as usize;
        if target + 2 > self.raw.len() {
            return Ok(String::new());
        }
        let end = find(&self.raw, MARK, target).unwrap_or(self.raw.len());
        Ok(decode_string(&self.raw[target..end]))
    }

    /// `Table.read`: the value of `f` at `row`, in the schema's type.
    pub fn read(&self, row: usize, f: &Field) -> Result<Val, String> {
        if f.kind == "string" {
            return self.string_at(row, f.offset).map(Val::Str);
        }
        let w = width(&f.kind).ok_or_else(|| format!("unknown field type {}", f.kind))?;
        let word = self.u32_at(self.rows[row] + (f.offset & !3))? as u64;
        let raw = (word >> ((f.offset & 3) * 8)) & ((1u64 << (w * 8)) - 1);
        Ok(match f.kind.as_str() {
            "f32" => Val::Float(f32::from_bits(raw as u32) as f64),
            "s32" => Val::Int(raw as u32 as i32 as i64),
            _ => Val::Int(raw as i64),
        })
    }

    /// `Table.value` by field name.
    pub fn value(&self, row: usize, field: &str) -> Result<Val, String> {
        let f = self.field(field)?.clone();
        if row >= self.len() {
            return Err(format!("{} has {} rows, no row {row}", self.name, self.len()));
        }
        self.read(row, &f)
    }

    /// `Table.write` for scalars: a same-size write into the row (sub-word fields keep their neighbours).
    pub fn write(&mut self, row: usize, f: &Field, value: &Val) -> Result<(), String> {
        let w = width(&f.kind).ok_or_else(|| format!("{} is {}; not a scalar", f.name, f.kind))?;
        let pos = self.rows[row] + f.offset;
        if w == 4 {
            let bytes = match (f.kind.as_str(), value) {
                ("f32", v) => (match v { Val::Float(x) => *x, other => other.as_i64() as f64 } as f32).to_le_bytes(),
                ("s32", v) => (v.as_i64() as i32).to_le_bytes(),
                (_, v) => (v.as_i64() as u32).to_le_bytes(),
            };
            self.raw.get_mut(pos..pos + 4).ok_or("write past the end")?.copy_from_slice(&bytes);
            return Ok(());
        }
        let base = self.rows[row] + (f.offset & !3);
        let shift = (f.offset & 3) * 8;
        let mask = ((1u64 << (w * 8)) - 1) << shift;
        let word = self.u32_at(base)? as u64;
        let new = (word & !mask) | (((value.as_i64() as u64) & ((1u64 << (w * 8)) - 1)) << shift);
        self.raw[base..base + 4].copy_from_slice(&(new as u32).to_le_bytes());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn wildcards() {
        assert!(super::fnmatch("param/region/r001/npc_list.json", "param/region/*/npc_list.json"));
        assert!(!super::fnmatch("syscmn/item.json", "syscmn/player_param_*.json"));
    }
}
