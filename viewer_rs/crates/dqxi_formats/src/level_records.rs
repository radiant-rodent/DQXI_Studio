//! Add, duplicate, import and delete records in a level BXON without moving existing data: port of
//! `tools/level_records.py`. An array is copied to the end of the file with the element appended or removed, its
//! descriptor re-aimed, the copied elements' own pointers recomputed (a duplicate deep-copies its child arrays), and
//! the result is decoded again and compared with the old tree plus exactly the intended change.

use crate::paths::Shown;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::bxon::{py_int16, StructDecoder};
use crate::json::Py;

const MARK: &[u8; 4] = b"&&&&";
pub const MAX_WRAPPER: usize = 256;
const SPAWN_KEY_BASE: u16 = 0xA12B;

type R<T> = Result<T, String>;

fn u32_at(d: &[u8], o: usize) -> R<u32> {
    d.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| format!("unpack_from requires a buffer of at least {} bytes", o + 4))
}

fn put_u32(d: &mut [u8], o: usize, v: u32) {
    d[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

fn rel(field: usize, target: usize) -> u32 {
    (target as u64).wrapping_sub(field as u64) as u32
}

#[derive(Clone, Debug)]
pub struct Array {
    pub desc: usize,
    pub block: usize,
    pub count: usize,
    pub esize: usize,
    /// index of the parent in `Level::arrays`
    pub parent: Option<usize>,
    pub parent_index: usize,
}

impl Array {
    fn contains(&self, off: usize) -> bool {
        self.block <= off && off < self.block + self.count * self.esize
    }
    fn element_of(&self, off: usize) -> usize {
        (off - self.block) / self.esize
    }
}

enum Ptr {
    Array { off: usize, target: usize, count: usize, esize: usize },
    Ref { off: usize, target: usize },
}

pub struct Level {
    pub raw: Vec<u8>,
    pub base_len: usize,
    pub known: HashSet<usize>,
    redirect: HashMap<usize, usize>,
    pub new_ranges: Vec<(usize, usize)>,
    dec: StructDecoder<'static>,
    pub arrays: Vec<Array>,
    by_desc: HashMap<usize, usize>,
}

impl Level {
    pub fn new(raw: &[u8]) -> R<Level> {
        let mut l = Level {
            raw: raw.to_vec(),
            base_len: raw.len(),
            known: HashSet::new(),
            redirect: HashMap::new(),
            new_ranges: vec![],
            dec: StructDecoder::guided(raw.to_vec(), HashSet::new(), raw.len())?,
            arrays: vec![],
            by_desc: HashMap::new(),
        };
        l.refresh()?;
        Ok(l)
    }

    pub fn decoder(&self) -> R<StructDecoder<'static>> {
        StructDecoder::guided(self.raw.clone(), self.known.clone(), self.base_len)
    }

    fn refresh(&mut self) -> R<()> {
        self.dec = self.decoder()?;
        self.arrays.clear();
        self.by_desc.clear();
        let count = u32_at(&self.raw, 0x20)? as usize;
        let ptr = u32_at(&self.raw, 0x24)?;
        let block = self.dec.target(0x24, ptr);
        let Some(block) = block.filter(|_| count != 0) else { return Err("this BXON has no root array".into()) };
        let size = self.dec.block_size(block).unwrap_or(0);
        let fits = size % count == 0;
        let esize = if fits { size / count } else { size };
        self.visit(Array { desc: 0x20, block, count: if fits { count } else { 1 }, esize, parent: None, parent_index: 0 });
        Ok(())
    }

    fn visit(&mut self, arr: Array) {
        if self.by_desc.contains_key(&arr.desc) {
            return;
        }
        let me = self.arrays.len();
        self.by_desc.insert(arr.desc, me);
        self.arrays.push(arr.clone());
        for i in 0..arr.count {
            let base = arr.block + i * arr.esize;
            let mut off = 0;
            while off + 4 <= arr.esize {
                let sub = if off + 8 <= arr.esize { self.dec.array_descriptor(base, off) } else { None };
                if let Some((target, count, esize)) = sub {
                    self.visit(Array { desc: base + off, block: target, count, esize, parent: Some(me), parent_index: i });
                    off += 8;
                    continue;
                }
                off += 4;
            }
        }
    }

    fn pointer_fields(&self, base: usize, size: usize) -> R<Vec<Ptr>> {
        let mut out = vec![];
        let mut off = 0;
        while off + 4 <= size {
            let sub = if off + 8 <= size { self.dec.array_descriptor(base, off) } else { None };
            if let Some((target, count, esize)) = sub {
                out.push(Ptr::Array { off, target, count, esize });
                off += 8;
                continue;
            }
            let v = u32_at(&self.raw, base + off)?;
            if let Some(target) = self.dec.target(base + off, v) {
                out.push(Ptr::Ref { off, target });
            }
            off += 4;
        }
        Ok(out)
    }

    fn resolve(&self, mut off: usize) -> usize {
        let mut seen = 0;
        while let Some(&n) = self.redirect.get(&off) {
            if seen >= 64 {
                break;
            }
            off = n;
            seen += 1;
        }
        off
    }

    pub fn array_of(&self, off: usize) -> R<usize> {
        let mut best: Option<usize> = None;
        for (k, a) in self.arrays.iter().enumerate() {
            if a.contains(off) && best.is_none_or(|b| a.esize < self.arrays[b].esize) {
                best = Some(k);
            }
        }
        best.ok_or_else(|| format!("offset 0x{off:X} is not inside any live array of this level"))
    }

    /// (array index, element index) copied or removed for the record at `off`.
    pub fn unit_for(&self, off: usize) -> R<(usize, usize)> {
        let off = self.resolve(off);
        let k = self.array_of(off)?;
        let a = &self.arrays[k];
        if a.count == 1
            && let Some(p) = a.parent
                && self.arrays[p].esize <= MAX_WRAPPER {
                    return Ok((p, a.parent_index));
                }
        Ok((k, a.element_of(off)))
    }

    /// Where the record that was at `off` lives now (records moved by earlier operations are followed).
    pub fn resolve_offset(&self, off: usize) -> usize {
        self.resolve(off)
    }

    /// A new block at the end of the file (after a `&&&&` mark); returns its offset.
    pub fn append_raw_block(&mut self, payload: &[u8]) -> usize {
        self.append_block(payload)
    }

    fn append_block(&mut self, payload: &[u8]) -> usize {
        while self.raw.len() % 4 != 0 {
            self.raw.push(0);
        }
        self.raw.extend_from_slice(MARK);
        let start = self.raw.len();
        self.raw.extend_from_slice(payload);
        start
    }

    fn fix_pointers(&mut self, src_base: usize, esize: usize, dst_base: usize, deep: bool) -> R<()> {
        for p in self.pointer_fields(src_base, esize)? {
            let (field, new_target) = match p {
                Ptr::Array { off, target, count, esize } => {
                    let t = if deep { self.clone_array_block(target, count, esize)? } else { target };
                    (dst_base + off + 4, t)
                }
                Ptr::Ref { off, target } => (dst_base + off, target),
            };
            put_u32(&mut self.raw, field, rel(field, new_target));
            self.known.insert(field);
        }
        Ok(())
    }

    fn clone_array_block(&mut self, block: usize, count: usize, esize: usize) -> R<usize> {
        let payload = self.raw[block..block + count * esize].to_vec();
        let nb = self.append_block(&payload);
        self.new_ranges.push((nb, nb + payload.len()));
        for i in 0..count {
            self.fix_pointers(block + i * esize, esize, nb + i * esize, true)?;
        }
        Ok(nb)
    }

    /// `_rewrite`: the array copied to the end with the elements in `order` ((copy?, old index)).
    fn rewrite(&mut self, ak: usize, order: &[(bool, usize)]) -> R<usize> {
        let a = self.arrays[ak].clone();
        let mut payload = vec![];
        for &(_, i) in order {
            payload.extend_from_slice(&self.raw[a.block + i * a.esize..a.block + (i + 1) * a.esize]);
        }
        let nb = self.append_block(&payload);
        for (j, &(copy, i)) in order.iter().enumerate() {
            let src = a.block + i * a.esize;
            let dst = nb + j * a.esize;
            self.fix_pointers(src, a.esize, dst, copy)?;
            if !copy {
                self.redirect.insert(src, dst);
            }
        }
        put_u32(&mut self.raw, a.desc, order.len() as u32);
        put_u32(&mut self.raw, a.desc + 4, rel(a.desc + 4, nb));
        self.known.insert(a.desc + 4);
        Ok(nb)
    }

    pub fn duplicate(&mut self, off: usize) -> R<usize> {
        let (ak, index) = self.unit_for(off)?;
        let a = self.arrays[ak].clone();
        if a.esize > MAX_WRAPPER * 2 {
            return Err("refusing to duplicate a whole layer container: the game crashes on it".into());
        }
        let mut order: Vec<(bool, usize)> = (0..a.count).map(|i| (false, i)).collect();
        order.push((true, index));
        self.new_ranges.clear();
        let nb = self.rewrite(ak, &order)?;
        let element = nb + a.count * a.esize;
        self.new_ranges.push((element, element + a.esize));
        Ok(element)
    }

    fn container_of(&self, off: Option<usize>) -> R<(usize, usize)> {
        if let Some(o) = off {
            let r = self.resolve(o);
            let mut k = self.array_of(r)?;
            let mut index = self.arrays[k].element_of(r);
            while self.arrays[k].esize <= MAX_WRAPPER * 2 {
                let Some(p) = self.arrays[k].parent else { return Err(format!("0x{o:X} is not inside a layer container")) };
                index = self.arrays[k].parent_index;
                k = p;
            }
            let a = &self.arrays[k];
            return Ok((a.block + index * a.esize, a.esize));
        }
        let first = self.arrays.iter().filter(|a| a.esize > MAX_WRAPPER * 2).fold(None::<&Array>, |b, a| match b {
            Some(b) if b.block <= a.block => Some(b),
            _ => Some(a),
        });
        let f = first.ok_or("this level has no layer container")?;
        Ok((f.block, f.esize))
    }

    fn import_block(&mut self, donor: &Level, src: usize, size: usize) -> R<usize> {
        let dst = self.append_block(&donor.raw[src..src + size]);
        self.new_ranges.push((dst, dst + size));
        for p in donor.pointer_fields(src, size)? {
            let (field, child) = match p {
                Ptr::Array { off, target, count, esize } => (dst + off + 4, self.import_block(donor, target, count * esize)?),
                Ptr::Ref { off, target } => {
                    let bs = donor.dec.block_size(target).unwrap_or(0);
                    (dst + off, self.import_block(donor, target, bs)?)
                }
            };
            put_u32(&mut self.raw, field, rel(field, child));
            self.known.insert(field);
        }
        Ok(dst)
    }

    pub fn import_record(&mut self, donor: &Level, donor_offset: usize, anchor: Option<usize>) -> R<usize> {
        let (ak, index) = donor.unit_for(donor_offset)?;
        let a = donor.arrays[ak].clone();
        let parent = a.parent.map(|p| donor.arrays[p].clone());
        let Some(parent) = parent.filter(|p| p.esize > MAX_WRAPPER * 2) else {
            return Err("the donor record does not sit directly in a layer container".into());
        };
        let field = a.desc - (parent.block + a.parent_index * parent.esize);
        let (base, size) = self.container_of(anchor)?;
        if size != parent.esize || field + 8 > size {
            return Err("the donor level's container layout differs from this level's".into());
        }
        let desc = base + field;
        self.new_ranges.clear();
        let existing = self.by_desc.get(&desc).map(|&k| self.arrays[k].clone());
        let count = u32_at(&self.raw, desc)?;
        if existing.is_none() && (count != 0 || u32_at(&self.raw, desc + 4)? != 0) {
            return Err(format!("field +0x{field:X} of the container is not an empty array"));
        }
        if existing.as_ref().is_some_and(|e| e.esize != a.esize) {
            return Err("the donor record has another size than this level's records of that kind".into());
        }
        let src = a.block + index * a.esize;
        let Some(ex) = existing else {
            let element = self.import_block(donor, src, a.esize)?;
            put_u32(&mut self.raw, desc, 1);
            put_u32(&mut self.raw, desc + 4, rel(desc + 4, element));
            self.known.insert(desc + 4);
            return Ok(element);
        };
        let mut payload = self.raw[ex.block..ex.block + ex.count * ex.esize].to_vec();
        payload.extend_from_slice(&donor.raw[src..src + a.esize]);
        let nb = self.append_block(&payload);
        for i in 0..ex.count {
            let old = ex.block + i * ex.esize;
            self.fix_pointers(old, ex.esize, nb + i * ex.esize, false)?;
            self.redirect.insert(old, nb + i * ex.esize);
        }
        let element = nb + ex.count * ex.esize;
        self.new_ranges.push((element, element + a.esize));
        for p in donor.pointer_fields(src, a.esize)? {
            let (fld, child) = match p {
                Ptr::Array { off, target, count, esize } => (element + off + 4, self.import_block(donor, target, count * esize)?),
                Ptr::Ref { off, target } => {
                    let bs = donor.dec.block_size(target).unwrap_or(0);
                    (element + off, self.import_block(donor, target, bs)?)
                }
            };
            put_u32(&mut self.raw, fld, rel(fld, child));
            self.known.insert(fld);
        }
        put_u32(&mut self.raw, desc, ex.count as u32 + 1);
        put_u32(&mut self.raw, desc + 4, rel(desc + 4, nb));
        self.known.insert(desc + 4);
        Ok(element)
    }

    pub fn delete(&mut self, off: usize) -> R<()> {
        let (ak, index) = self.unit_for(off)?;
        let a = &self.arrays[ak];
        if a.count <= 1 {
            return Err("cannot delete the only element of an array".into());
        }
        let order: Vec<(bool, usize)> = (0..a.count).filter(|&i| i != index).map(|i| (false, i)).collect();
        self.rewrite(ak, &order)?;
        Ok(())
    }

    pub fn finish(&mut self) -> R<Vec<u8>> {
        self.refresh()?;
        Ok(self.raw.clone())
    }

    /// (desc, parent_index) from the root array down to array `k`.
    fn chain(&self, k: usize) -> Vec<(usize, usize)> {
        let mut out = vec![];
        let mut cur = Some(k);
        while let Some(c) = cur {
            out.push((self.arrays[c].desc, self.arrays[c].parent_index));
            cur = self.arrays[c].parent;
        }
        out.reverse();
        out
    }
}

// ---------------------------------------------------------------------------------------------- verification

/// `normalise`: the decoded tree without file offsets.
fn normalise(node: &Py) -> Py {
    let t = |s: &str| Py::Str(s.into());
    match node {
        Py::Dict(items) => {
            if node.contains("$array") {
                let its = node.get("items").cloned().unwrap_or(Py::Null);
                let list = match its {
                    Py::List(l) => l,
                    other => vec![other],
                };
                return Py::List(vec![t("A"), Py::List(list.iter().map(normalise).collect())]);
            }
            if let Some(s) = node.get("$string") {
                return Py::List(vec![t("S"), s.clone()]);
            }
            if node.contains("$ref") && node.contains("$size") && !node.contains("$count") {
                return Py::List(vec![t("R"), node.get("$size").cloned().unwrap(), node.get("$preview").cloned().unwrap_or(Py::Null)]);
            }
            if node.contains("$ref") {
                return Py::List(vec![t("RR"), node.get("$count").cloned().unwrap_or(Py::Null), node.get("$size").cloned().unwrap_or(Py::Null)]);
            }
            Py::List(items.iter().filter(|(k, _)| !k.starts_with('$')).map(|(k, v)| Py::List(vec![Py::Str(k.clone()), normalise(v)])).collect())
        }
        Py::List(l) => Py::List(l.iter().map(normalise).collect()),
        other => other.clone(),
    }
}

fn element_list(node: Py) -> Vec<Py> {
    match node {
        Py::List(l) => l,
        other => vec![other],
    }
}

fn elem_mut(node: &mut Py, i: usize) -> R<&mut Py> {
    match node {
        Py::List(l) => l.get_mut(i).ok_or_else(|| "list index out of range".to_string()),
        other if i == 0 => Ok(other),
        _ => Err("list index out of range".into()),
    }
}

fn change(elems: &mut Vec<Py>, dup: bool, index: usize) -> R<()> {
    if dup {
        let e = elems.get(index).cloned().ok_or("list index out of range")?;
        elems.push(e);
    } else {
        if index >= elems.len() {
            return Err("pop index out of range".into());
        }
        elems.remove(index);
    }
    Ok(())
}

fn apply_change(node: &mut Py, chain: &[(usize, usize)], dup: bool, index: usize) -> R<()> {
    let (desc, parent_index) = chain[0];
    let rec = elem_mut(node, parent_index)?;
    let base = rec.get("$offset").and_then(|o| o.as_str()).and_then(py_int16).ok_or("KeyError: '$offset'")? as usize;
    let key = format!("+0x{:02X}", desc - base);
    let field = rec.get_mut(&key).ok_or_else(|| format!("KeyError: '{key}'"))?;
    if chain.len() == 1 {
        let items = field.get("items").cloned().unwrap_or(Py::Null);
        let mut elems = element_list(items);
        change(&mut elems, dup, index)?;
        let n = elems.len();
        field.set("items", if n != 1 { Py::List(elems) } else { elems.pop().unwrap() });
        field.set("count", n);
        return Ok(());
    }
    apply_change(field.get_mut("items").ok_or("KeyError: 'items'")?, &chain[1..], dup, index)
}

fn root_of(raw: &[u8], known: &HashSet<usize>, base_len: usize) -> R<Py> {
    let mut d = StructDecoder::guided(raw.to_vec(), known.clone(), base_len)?.no_seen();
    Ok(d.decode_mut()?.get("root").cloned().unwrap_or(Py::Null))
}

fn verify(before: &[u8], after: &[u8], level: &Level, known_before: &HashSet<usize>, chain: &[(usize, usize)], op: &str, index: usize) -> R<()> {
    let old_root = root_of(before, known_before, level.base_len)?;
    let got = root_of(after, &level.known, level.base_len)?;
    let dup = op == "duplicate";
    let same = if chain.len() == 1 {
        let mut elems = element_list(old_root);
        change(&mut elems, dup, index)?;
        let a: Vec<Py> = elems.iter().map(normalise).collect();
        let b: Vec<Py> = element_list(got).iter().map(normalise).collect();
        a == b
    } else {
        let mut expected = old_root;
        apply_change(&mut expected, &chain[1..], dup, index)?;
        normalise(&expected) == normalise(&got)
    };
    if !same {
        return Err(format!("{op}: the rebuilt level does not decode to the expected tree"));
    }
    let desc = chain.last().unwrap().0;
    for i in 0..before.len() {
        if before[i] != after.get(i).copied().unwrap_or(!before[i]) && !(desc..desc + 8).contains(&i) {
            return Err(format!("{op}: existing data was modified outside the array descriptor"));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------- spawn keys

fn is_monster_spawn_array(level: &Level, a: &Array) -> bool {
    let Some(p) = a.parent.map(|p| &level.arrays[p]) else { return false };
    a.esize == 136 && p.esize > MAX_WRAPPER * 2 && a.desc - (p.block + a.parent_index * p.esize) == 0x08
}

fn ensure_unique_spawn_key(level: &mut Level, element: usize) {
    let Ok(k) = level.array_of(element) else { return };
    if !is_monster_spawn_array(level, &level.arrays[k]) {
        return;
    }
    let mut used: HashSet<u16> = HashSet::new();
    for a in &level.arrays {
        if !is_monster_spawn_array(level, a) {
            continue;
        }
        for i in 0..a.count {
            let rec = a.block + i * a.esize;
            if rec != element {
                used.insert(u16::from_le_bytes([level.raw[rec + 0x84], level.raw[rec + 0x85]]));
            }
        }
    }
    let cur = u16::from_le_bytes([level.raw[element + 0x84], level.raw[element + 0x85]]);
    if !used.contains(&cur) {
        return;
    }
    let mut cand = SPAWN_KEY_BASE;
    for _ in 0..0x1000 {
        if !used.contains(&cand) {
            level.raw[element + 0x84..element + 0x86].copy_from_slice(&cand.to_le_bytes());
            return;
        }
        cand = cand.wrapping_add(0x10);
    }
    if let Some(c) = (0..=0xFFFFu16).find(|c| !used.contains(c)) {
        level.raw[element + 0x84..element + 0x86].copy_from_slice(&c.to_le_bytes());
    }
}

// ---------------------------------------------------------------------------------------------- operations

fn hex_of(v: &Py) -> R<usize> {
    let s = match v {
        Py::Str(s) => s.clone(),
        Py::Int(i) => i.to_string(),
        other => crate::json::dumps_compact(other, false),
    };
    py_int16(&s).filter(|&v| v >= 0).map(|v| v as usize).ok_or_else(|| format!("invalid literal for int() with base 16: {}", crate::bxon_grow::py_repr_str(&s)))
}

fn truthy(v: Option<&Py>) -> Option<&Py> {
    v.filter(|v| !matches!(v, Py::Null | Py::Bool(false)) && *v != &Py::Str(String::new()) && *v != &Py::Int(0) && *v != &Py::List(vec![]) && *v != &Py::Dict(vec![]))
}

/// `_set_new_transform`: position / scale / rotation / typed props (`op["set"]`) into the copied record.
fn set_new_transform(root: &Path, level: &Level, raw: &[u8], op: &Py) -> R<Vec<u8>> {
    let wanted = op.get("set").cloned().unwrap_or(Py::Null);
    let shape = op.get("shape").filter(|s| !matches!(s, Py::Null));
    let structure = level.decoder()?.decode()?;
    let in_new = |o: usize| level.new_ranges.iter().any(|&(a, b)| a <= o && o < b);
    let found: Vec<Py> = crate::maps::candidates(root, &structure, raw)?
        .into_iter()
        .filter(|o| o.get("record_offset").and_then(|r| r.as_str()).and_then(py_int16).is_some_and(|r| in_new(r as usize)) && shape.is_none_or(|s| o.get("shape") == Some(s)))
        .collect();
    let Some(target) = found.first() else { return Err("the duplicate has no record to place (no matching shape in the new region)".into()) };
    let mut out = raw.to_vec();
    let empty = Py::List(vec![]);
    let fo = target.get("field_offsets").cloned().unwrap_or(Py::dict());
    for key in ["position", "scale", "rotation"] {
        let (Some(values), Some(offsets)) = (wanted.get(key).filter(|v| !matches!(v, Py::Null)), fo.get(key).filter(|v| !matches!(v, Py::Null))) else { continue };
        let vals = values.as_list().unwrap_or(&[]);
        let write = |out: &mut Vec<u8>, offs: &Py| -> R<()> {
            for (v, o) in vals.iter().zip(offs.as_list().unwrap_or(&[])) {
                let at = hex_of(o)?;
                let f = v.as_float().ok_or("must be real number")? as f32;
                out.get_mut(at..at + 4).ok_or("pack_into out of range")?.copy_from_slice(&f.to_le_bytes());
            }
            Ok(())
        };
        write(&mut out, offsets)?;
        if key == "position" {
            write(&mut out, fo.get("position_shadow").unwrap_or(&empty))?;
        }
    }
    let wanted_props = truthy(wanted.get("props")).cloned().unwrap_or(Py::dict());
    for prop in target.get("props").and_then(|p| p.as_list()).unwrap_or(&[]) {
        let name = prop.get("name").and_then(|n| n.as_str()).unwrap_or("");
        let editable = prop.get("editable").is_none_or(|e| truthy(Some(e)).is_some());
        if let (Some(v), true) = (wanted_props.get(name), editable) {
            let mut e = Py::dict();
            e.set("type", prop.get("type").cloned().unwrap_or(Py::Null)).set("value", v.clone());
            crate::maps::write_edit(&mut out, hex_of(prop.get("offset").ok_or("KeyError: 'offset'")?)?, &e)?;
        }
    }
    Ok(out)
}

/// A 3D level file of the game with one layer and nothing in it.
fn bare_layer(root: &Path) -> R<Vec<u8>> {
    let path = root.join("game_data/packs/level3d/x004_001a/level3d.bxon");
    std::fs::read(&path).map_err(|e| format!("{}: {e}", path.shown()))
}

/// `apply_ops`: duplicate / delete / import operations in order (offsets of the original file). Returns the new bytes
/// and, per operation, where its new data starts.
pub fn apply_ops(root: &Path, raw: &[u8], ops: &[Py]) -> R<(Vec<u8>, Vec<Py>)> {
    let mut level = Level::new(raw)?;
    // 180 levels have a 3D file without any layer, so there is nothing to put a first object into
    let imports = ops.iter().any(|o| o.get("op").and_then(|k| k.as_str()) == Some("import") && o.get("pack").and_then(|p| p.as_str()).is_none_or(|p| p == "level3d"));
    if imports && raw.get(12..24) == Some(b"Level3DBin\0\0") && !crate::start_here::has_layer(&level) {
        level = Level::new(&bare_layer(root)?)?;
    }
    let mut results = vec![];
    for op in ops {
        let kind = op.get("op").and_then(|k| k.as_str()).ok_or("KeyError: 'op'")?.to_string();
        let offset = hex_of(op.get("offset").ok_or("KeyError: 'offset'")?)?;
        if kind == "import" {
            let pack = op.get("pack").and_then(|p| p.as_str()).unwrap_or("level3d").to_string();
            let donor_id = op.get("donor").and_then(|d| d.as_str()).ok_or("KeyError: 'donor'")?.to_string();
            let donor_path: PathBuf = root.join("game_data").join("packs").join(&pack).join(&donor_id).join(format!("{pack}.bxon"));
            if !donor_path.is_file() {
                return Err(format!("donor level {donor_id} not found"));
            }
            let donor = Level::new(&std::fs::read(&donor_path).map_err(|e| e.to_string())?)?;
            let before = level.finish()?;
            let region_start = before.len();
            let anchor = truthy(op.get("anchor")).map(hex_of).transpose()?;
            let mut ranges = vec![];
            for comp in op.get("with").and_then(|w| w.as_list()).unwrap_or(&[]) {
                level.import_record(&donor, hex_of(comp)?, anchor)?;
                ranges.extend(level.new_ranges.iter().copied());
                level.finish()?;
            }
            let element = level.import_record(&donor, offset, anchor)?;
            ranges.extend(level.new_ranges.iter().copied());
            level.new_ranges = ranges;
            level.finish()?;
            level.decoder()?.decode().map_err(|e| format!("the level does not decode after the import: {e}"))?;
            ensure_unique_spawn_key(&mut level, element);
            let mut after = level.finish()?;
            if truthy(op.get("set")).is_some() {
                level.raw = set_new_transform(root, &level, &after, op)?;
                after = level.finish()?;
            }
            if op.get("path").is_some() {
                crate::npc_path::write(&mut level, element, crate::npc_path::path_of(op)?.as_ref(), crate::npc_path::Dim::D3)?;
                after = level.finish()?;
            }
            let mut r = Py::dict();
            r.set("op", kind.as_str()).set("source", format!("{donor_id}:0x{offset:X}")).set("new_region", Py::List(vec![Py::from(region_start), Py::from(after.len())]));
            results.push(r);
            continue;
        }
        if kind == "npc_path" {
            // a character's walk path (crate::npc_path): new blocks at the end, the actor's +0x10 re-aimed
            let path = crate::npc_path::path_of(op)?;
            let before = level.finish()?;
            crate::npc_path::write(&mut level, offset, path.as_ref(), crate::npc_path::Dim::D3)?;
            let after = level.finish()?;
            let mut r = Py::dict();
            r.set("op", kind.as_str()).set("source", format!("0x{offset:X}")).set("new_region", Py::List(vec![Py::from(before.len()), Py::from(after.len())]));
            results.push(r);
            continue;
        }
        let before = level.finish()?;
        let known_before = level.known.clone();
        let (ak, index) = level.unit_for(offset)?;
        let arr = level.arrays[ak].clone();
        let chain = level.chain(ak);
        let region_start = before.len();
        let mut element = None;
        let masked = kind == "delete" && arr.esize == 100 && arr.count == 1;
        match kind.as_str() {
            "duplicate" => element = Some(level.duplicate(offset)?),
            "delete" if masked => level.raw[arr.block + index * arr.esize + 0x5F] = 0,
            "delete" => level.delete(offset)?,
            other => return Err(format!("unknown operation {}", crate::bxon_grow::py_repr_str(other))),
        }
        let mut after = level.finish()?;
        if !masked {
            verify(&before, &after, &level, &known_before, &chain, &kind, index)?;
        }
        if kind == "duplicate" {
            if let Some(e) = element {
                ensure_unique_spawn_key(&mut level, e);
                after = level.finish()?;
            }
            if truthy(op.get("set")).is_some() {
                level.raw = set_new_transform(root, &level, &after, op)?;
                after = level.finish()?;
            }
            if let (Some(e), true) = (element, op.get("path").is_some()) {
                crate::npc_path::write(&mut level, e, crate::npc_path::path_of(op)?.as_ref(), crate::npc_path::Dim::D3)?;
                after = level.finish()?;
            }
        }
        let mut r = Py::dict();
        r.set("op", kind.as_str()).set("source", format!("0x{offset:X}")).set("new_region", Py::List(vec![Py::from(region_start), Py::from(after.len())]));
        results.push(r);
    }
    Ok((level.finish()?, results))
}
