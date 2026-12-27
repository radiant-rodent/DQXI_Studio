//! Level packs -> editable scene description: port of `tools/map_tool.py export` (candidate objects from
//! the structural BXON graph of `level3d.bxon`, scene.json / structure.json / source copies, summary).

use crate::bxon::StructDecoder;
use crate::json::Py;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

struct Raw<'a>(&'a [u8]);

fn unpack_err(size: usize, off: usize, len: usize) -> String {
    format!("unpack_from requires a buffer of at least {} bytes for unpacking {size} bytes at offset {off} (actual buffer size is {len})", off + size)
}

impl Raw<'_> {
    fn len(&self) -> usize {
        self.0.len()
    }
    fn u32(&self, off: usize) -> Result<u32, String> {
        if off + 4 > self.0.len() {
            return Err(unpack_err(4, off, self.0.len()));
        }
        Ok(u32::from_le_bytes(self.0[off..off + 4].try_into().unwrap()))
    }
    fn f32(&self, off: usize) -> Result<f64, String> {
        Ok(f32::from_bits(self.u32(off)?) as f64)
    }
    fn f3(&self, off: usize) -> Result<[f64; 3], String> {
        Ok([self.f32(off)?, self.f32(off + 4)?, self.f32(off + 8)?])
    }
    /// `raw[i]`
    fn b(&self, i: usize) -> Result<u8, String> {
        self.0.get(i).copied().ok_or_else(|| "index out of range".to_string())
    }
    /// `int.from_bytes(raw[a:a+n], "little")` (a short slice gives a smaller number, like Python)
    fn le(&self, a: usize, n: usize) -> u64 {
        let end = (a + n).min(self.0.len());
        if a >= end {
            return 0;
        }
        self.0[a..end].iter().rev().fold(0u64, |acc, &b| (acc << 8) | b as u64)
    }
}

fn plausible(v: f64) -> bool {
    v.is_finite() && v.abs() < 1e7
}
fn hex(v: usize) -> String {
    format!("0x{v:X}")
}
fn hexes(base: usize, step: usize) -> Py {
    Py::List((0..3).map(|i| Py::Str(hex(base + i * step))).collect())
}
fn floats(v: &[f64]) -> Py {
    Py::List(v.iter().map(|&x| Py::Float(x)).collect())
}
fn prop(name: &str, offset: String, ty: &str, value: impl Into<Py>, editable: bool, hint: &str) -> Py {
    let mut p = Py::dict();
    p.set("name", name).set("offset", offset).set("type", ty).set("value", value).set("editable", editable).set("hint", hint);
    p
}
fn base_obj(kind: &str, shape: usize, path: &str, off: usize) -> Py {
    let mut o = Py::dict();
    o.set("kind", kind).set("shape", shape).set("path", path).set("record_offset", hex(off));
    o
}

/// Lookup tables the decoder reads from other game files (fieldcmn / gamecmn).
pub struct Tables {
    glitter: Vec<u64>,
    enc_keys: HashSet<u32>,
}

impl Tables {
    pub fn load(data: &Path) -> Result<Tables, String> {
        let glitter = match std::fs::read(data.join("packs/fieldcmn/glitter_drop_param.bxon")) {
            Ok(raw) => {
                let r = Raw(&raw);
                (0..r.u32(0x20)? as usize).map(|i| r.le(0x2C + 4 * i, 2)).collect()
            }
            Err(_) => vec![],
        };
        let enc_keys = match std::fs::read(data.join("packs/gamecmn/encount_table.bxon")) {
            Ok(raw) => {
                let r = Raw(&raw);
                (0..r.u32(0x20)? as usize).map(|i| r.u32(0x2C + i * 96 + 0x5C)).collect::<Result<_, _>>()?
            }
            Err(_) => HashSet::new(),
        };
        Ok(Tables { glitter, enc_keys })
    }
    fn glitter_item(&self, row: u64) -> u64 {
        self.glitter.get(row as usize).copied().unwrap_or(0xFFFF)
    }
}

/// `re.search(r"/\+0x04/items(\[\d+\])?/\+<field>/items", path)`
fn enc_path(path: &str, field: &str) -> bool {
    let head = "/+0x04/items";
    let tail = format!("/+{field}/items");
    let mut from = 0;
    while let Some(i) = path[from..].find(head) {
        let mut rest = &path[from + i + head.len()..];
        if rest.starts_with(&tail) {
            return true;
        }
        if let Some(r) = rest.strip_prefix('[') {
            let digits = r.bytes().take_while(u8::is_ascii_digit).count();
            if digits > 0 && r[digits..].starts_with(']') {
                rest = &r[digits + 1..];
                if rest.starts_with(&tail) {
                    return true;
                }
            }
        }
        from += i + 1;
    }
    false
}

fn encounter_object(path: &str, size: i64, off: usize, raw: &Raw, t: &Tables) -> Result<Option<Py>, String> {
    let (kind, field, at_pos, at_size, at_key): (&str, &str, usize, Option<usize>, usize) = match size {
        88 => ("monster_zone", "0x00", 0x18, Some(0x24), 0x54),
        136 => ("monster_spawn", "0x08", 0x30, None, 0x84),
        60 => ("encounter_area", "0x18", 0x18, Some(0x24), 0x38),
        _ => return Ok(None),
    };
    if !enc_path(path, field) || off + size as usize > raw.len() {
        return Ok(None);
    }
    let mut props = vec![];
    for (phase, so) in [(1, 0x00usize), (2, 0x08), (3, 0x10)] {
        let (count, ptr) = (raw.u32(off + so)?, raw.u32(off + so + 4)?);
        if count == 0 {
            continue;
        }
        let base = ((off + so + 4) as u64 + ptr as u64) as u32 as usize;
        if count > 40 || base + 12 * count as usize > raw.len() {
            return Ok(None);
        }
        for j in 0..count as usize {
            let e = base + 12 * j;
            let (a, b) = (raw.u32(e)?, raw.u32(e + 4)?);
            if [a, b].iter().any(|v| *v != 0xFFFFFFFF && !t.enc_keys.contains(v)) {
                return Ok(None);
            }
            let tag = format!("story {phase}{}", if count > 1 { format!(" #{}", j + 1) } else { String::new() });
            let hint = format!(
                "encounter id (row +0x5C of gamecmn/encount_table) of list +0x{so:02X} entry {j}; 4294967295 = none. List 1/2/3 hold ids starting x0/x1/x2: read as story phase (unproven)"
            );
            props.push(prop(&format!("{tag} · A"), hex(e), "u32", a, true, &format!("{hint}. Set A is the default")));
            props.push(prop(&format!("{tag} · B"), hex(e + 4), "u32", b, true, &format!("{hint}. The game takes B instead of A when a spawn flag is 1 (code 0x62AA7C; maybe night, unproven)")));
            props.push(prop(&format!("{tag} · when"), hex(e + 8), "u8", raw.b(e + 8)?, true, "condition bits: the entry is used when they share a bit with the spawn context (code 0x62FA90); 7 on most, 1 and 2 on paired entries"));
        }
    }
    if props.is_empty() {
        return Ok(None);
    }
    let pos = raw.f3(off + at_pos)?;
    if !pos.iter().all(|v| plausible(*v)) {
        return Ok(None);
    }
    let mut scale = [1.0f64; 3];
    let mut offsets = Py::dict();
    offsets.set("position", hexes(off + at_pos, 4));
    if let Some(at) = at_size {
        scale = raw.f3(off + at)?;
        if scale.iter().all(|v| plausible(*v) && *v > 0.0) {
            offsets.set("scale", hexes(off + at, 4));
        } else {
            scale = [1.0; 3];
        }
    }
    for (phase, so) in [(1, 0x00usize), (2, 0x08), (3, 0x10)] {
        props.push(prop(&format!("phase {phase} list count"), hex(off + so), "u32", raw.u32(off + so)?, true, &format!("number of entries of story phase {phase}")));
        props.push(prop(&format!("phase {phase} list pointer"), hex(off + so + 4), "u32", raw.u32(off + so + 4)?, true, &format!("self-relative pointer (from this word + 4) to the entries of story phase {phase}")));
    }
    if kind == "monster_spawn" {
        let floats_spec: [(usize, &str, &str); 7] = [
            (0x48, "spread", "wander radius: symbols appear (without a fixed spawn point) and wander this far from the point; retail 2..10. Wander targets ignore walls, so keep it inside the walkable area"),
            (0x4C, "activation distance", "20 in retail; read as the distance at which the point spawns symbols (unproven)"),
            (0x54, "extra leash", "added to the wander radius for how far a symbol may chase before turning back"),
            (0x5C, "float +0x5C", "unknown float"),
            (0x60, "spread 3", "third radius (retail like +0x48; unproven)"),
            (0x64, "float +0x64", "unknown float"),
            (0x68, "float +0x68", "always 10 in retail"),
        ];
        for (rel, name, hint) in floats_spec {
            let bits = raw.u32(off + rel)?;
            if plausible(f32::from_bits(bits) as f64) {
                props.push(prop(name, hex(off + rel), "f32", bits, true, &format!("{hint}. Stored as a float; Save to mod writes it as one")));
            }
        }
        for (field, label) in [(0x18usize, "walk"), (0x20, "spawn at")] {
            let (n, rel) = (raw.u32(off + field)?, raw.u32(off + field + 4)?);
            if n == 0 {
                continue;
            }
            let head = ((off + field + 4) as u64 + rel as u64) as u32 as usize;
            if head + 12 > raw.len() {
                continue;
            }
            let (mut count, prel) = (raw.u32(head)? as usize, raw.u32(head + 4)?);
            let pts = ((head + 4) as u64 + prel as u64) as u32 as usize;
            if !(0 < count && count <= 32) || pts + 12 * count > raw.len() {
                continue;
            }
            if label == "spawn at" {
                count = 1;
            }
            for j in 0..count {
                for (a, axis) in ["x", "y", "z"].iter().enumerate() {
                    let at = pts + 12 * j + 4 * a;
                    let name = if label == "walk" { format!("walk {} {axis}", j + 1) } else { format!("spawn at {axis}") };
                    let what = if label == "walk" {
                        format!("walk path point {} of {count}: symbols of this point patrol through the points in order (and ignore the leash)", j + 1)
                    } else {
                        "fixed spawn position: symbols appear here instead of scattering".to_string()
                    };
                    props.push(prop(&name, hex(at), "f32", raw.u32(at)?, true, &format!("{what}. Drawn in the viewport; moves with the spawn point")));
                }
            }
            if label == "walk" {
                props.push(prop("walk mode", hex(head + 8), "u8", raw.b(head + 8)?, true, "0 = symbols follow the path (code 0x179430); other values: not traced"));
            }
        }
        let has_path = props.iter().any(|p| matches!(p.get("name"), Some(Py::Str(n)) if n.starts_with("walk ") || n.starts_with("spawn at ")));
        if has_path {
            for (a, axis) in ["x", "y", "z"].iter().enumerate() {
                props.push(prop(&format!("anchor {axis}"), String::new(), "f32", raw.u32(off + at_pos + 4 * a)?, false, "position at export; the editor moves the path by position - anchor"));
            }
        }
    }
    props.push(prop("key", hex(off + at_key), "u32", raw.u32(off + at_key)?, false, "top byte = level group id (like an actor's key 60); low bytes look like a record id"));
    let mut o = base_obj(kind, size as usize, path, off);
    o.set("position", floats(&pos)).set("scale", floats(&scale)).set("rotation", floats(&[0.0; 3])).set("field_offsets", offsets).set("props", Py::List(props));
    Ok(Some(o))
}

/// `collect_records`: (path, record) for every structural record with `$offset` and `$size`, depth first.
fn collect<'a>(node: &'a Py, path: String, out: &mut Vec<(String, &'a Py)>) {
    match node {
        Py::Dict(items) => {
            if node.get("$offset").is_some() && node.get("$size").is_some() {
                out.push((path.clone(), node));
            }
            for (k, v) in items {
                if k.starts_with('$') {
                    continue;
                }
                collect(v, format!("{path}/{k}"), out);
            }
        }
        Py::List(items) => {
            for (i, v) in items.iter().enumerate() {
                collect(v, format!("{path}[{i}]"), out);
            }
        }
        _ => {}
    }
}

fn hex_of(v: Option<&Py>) -> Result<usize, String> {
    match v {
        Some(Py::Str(s)) => usize::from_str_radix(s.trim_start_matches("0x").trim_start_matches("0X"), 16).map_err(|e| e.to_string()),
        Some(Py::Int(i)) => Ok(*i as usize),
        _ => Err("KeyError: '$offset'".into()),
    }
}

/// `rec.get(key, {}).get("items")`
fn items_of<'a>(rec: &'a Py, key: &str) -> Result<Option<&'a Py>, String> {
    match rec.get(key) {
        None => Ok(None),
        Some(d @ Py::Dict(_)) => Ok(d.get("items")),
        Some(_) => Err("object has no attribute 'get'".into()),
    }
}

const PARTY: [(i64, &str); 8] = [(1, "Erik"), (2, "Veronica"), (3, "Serena"), (4, "Sylvando"), (5, "Jade"), (6, "Rab"), (7, "Hendrik"), (27, "Serena (story variant)")];

#[allow(clippy::too_many_arguments)]
fn placed(o: &mut Py, pos: [f64; 3], scale: [f64; 3], rot: [f64; 3]) {
    o.set("position", floats(&pos)).set("scale", floats(&scale)).set("rotation", floats(&rot));
}

fn candidate_objects(structure: &Py, r: &Raw, t: &Tables) -> Result<Vec<Py>, String> {
    let rot_at = |at: usize| -> Result<[f64; 3], String> {
        let v = if at + 12 <= r.len() { r.f3(at)? } else { [0.0; 3] };
        Ok(if v.iter().all(|x| x.is_finite() && x.abs() <= 7.0) { v } else { [0.0; 3] })
    };
    let mut records = vec![];
    if let Some(root) = structure.get("root") {
        collect(root, "root".into(), &mut records);
    }
    let mut exit_positions: HashMap<u32, [f64; 3]> = HashMap::new();
    let mut exit_boxes: HashMap<u32, (usize, usize)> = HashMap::new();
    for (path, rec) in &records {
        if !((path.contains("/+0x188/items") && path.ends_with(']')) || path.ends_with("/+0x188/items")) {
            continue;
        }
        let mut bx = items_of(rec, "+0x00")?;
        if let Some(Py::List(l)) = bx {
            bx = l.first();
        }
        let Some(bx) = bx.filter(|b| matches!(b, Py::Dict(_)) && b.get("$offset").is_some()) else { continue };
        let boff = hex_of(bx.get("$offset"))?;
        if boff + 12 > r.len() {
            continue;
        }
        let bpos = r.f3(boff)?;
        if !bpos.iter().all(|v| plausible(*v)) {
            continue;
        }
        let Some(evs) = items_of(rec, "+0x18")? else { continue };
        let evs: Vec<&Py> = match evs {
            Py::List(l) => l.iter().collect(),
            other => vec![other],
        };
        for ev in evs {
            if matches!(ev, Py::Dict(_)) && ev.get("$offset").is_some() {
                let eoff = hex_of(ev.get("$offset"))?;
                if eoff + 4 <= r.len() {
                    let h = r.u32(eoff)?;
                    exit_positions.entry(h).or_insert(bpos);
                    exit_boxes.entry(h).or_insert((boff, hex_of(rec.get("$offset"))?));
                }
            }
        }
    }

    let mut out: Vec<(usize, Py)> = vec![];
    for (path, rec) in &records {
        let size = match rec.get("$size") {
            Some(Py::Int(i)) => *i,
            _ => -1,
        };
        let off = hex_of(rec.get("$offset"))?;
        let path = path.as_str();
        if let Some(enc) = encounter_object(path, size, off, r, t)? {
            out.push((off, enc));
            continue;
        }
        let ok3 = |v: &[f64; 3]| v.iter().all(|x| plausible(*x));
        let zero_bad = |v: [f64; 3]| if v.iter().all(|x| plausible(*x)) { v } else { [0.0; 3] };
        let u16p = |a: usize| r.le(a, 2);
        match size {
            100 if path.contains("/+0x1F0/items") => {
                let p = r.f3(off + 0x20)?;
                let rot = r.f3(off + 0x2C)?;
                if ok3(&p) {
                    let entity = r.u32(off + 0x5C)?;
                    let mut o = base_obj("actor", 100, path, off);
                    placed(&mut o, p, [1.0; 3], zero_bad(rot));
                    let mut fo = Py::dict();
                    fo.set("position", hexes(off + 0x20, 4)).set("rotation", hexes(off + 0x2C, 4));
                    o.set("field_offsets", fo);
                    o.set("props", Py::List(vec![
                        prop("entity id", hex(off + 0x5C), "u16", entity & 0xFFFF, true, "which character or monster this is; scripts call GetActorID(id)"),
                        prop("entity class", hex(off + 0x5E), "u16", entity >> 16, true, "0x300 usual, 0x100 / 0x200 variants (unknown meaning)"),
                        prop("flags 54", hex(off + 0x54), "u32", r.u32(off + 0x54)?, false, "unknown"),
                        prop("pose", hex(off + 0x59), "u8", r.b(off + 0x59)?, true, "idle pose: 0 = standing (4,442 records), 1 = sitting cross-legged (emulator: a character added from the seated donor sat down until this was 0). Other values (2, 3, 10, 23 ... on 1,500 records) are other poses, not checked one by one"),
                        prop("flags 58", hex(off + 0x58), "u32", r.u32(off + 0x58)?, false, "the whole word; its second byte is the pose above, 0xFF0000 on most characters"),
                        prop("key 60", hex(off + 0x60), "u32", r.u32(off + 0x60)?, false, "unknown"),
                    ]));
                    out.push((off, o));
                }
            }
            116 if path.contains("/+0x1F8/items") => {
                let p = r.f3(off + 0x28)?;
                if ok3(&p) {
                    let player = r.le(off + 0x6A, 2) as i64;
                    let work = r.b(off + 0x73)?;
                    let mut o = base_obj("actor", 116, path, off);
                    placed(&mut o, p, [1.0; 3], rot_at(off + 0x34)?);
                    let label = PARTY.iter().find(|(k, _)| *k == player).map(|(_, n)| n.to_string()).unwrap_or_else(|| format!("Party member {player}"));
                    o.set("label", label).set("party_member", player).set("work", work);
                    let mut fo = Py::dict();
                    fo.set("position", hexes(off + 0x28, 4)).set("rotation", hexes(off + 0x34, 4));
                    o.set("field_offsets", fo);
                    o.set("props", Py::List(vec![
                        prop("party slot", hex(off + 0x68), "u16", r.le(off + 0x68, 2), false, "1..8"),
                        prop("player id", hex(off + 0x6A), "u16", player, true, "which party member sits here: 1 Erik, 2 Veronica, 3 Serena, 4 Sylvando, 5 Jade, 6 Rab, 7 Hendrik, 27 Serena (story variant)"),
                        prop("level work", hex(off + 0x73), "u8", work, false, "the layout's level work id; the camp script picks one of 10/11/12 (13/14/15 after flag 418) at random"),
                    ]));
                    out.push((off, o));
                }
            }
            104 if path.contains("/+0x200/items") => {
                let p = r.f3(off + 0x20)?;
                if ok3(&p) {
                    let second = path.ends_with("[1]");
                    let mut o = base_obj("gimmick", 104, path, off);
                    placed(&mut o, p, [1.0; 3], rot_at(off + 0x2C)?);
                    o.set("label", if second { "Forge" } else { "Horse" }).set("camp_prop", if second { 2i64 } else { 4 }).set("work", r.b(off + 0x67)?);
                    let mut fo = Py::dict();
                    fo.set("position", hexes(off + 0x20, 4)).set("rotation", hexes(off + 0x2C, 4));
                    o.set("field_offsets", fo);
                    o.set("props", Py::List(vec![prop("level work", hex(off + 0x67), "u8", r.b(off + 0x67)?, false, "the party layout this belongs to")]));
                    out.push((off, o));
                }
            }
            108 if path.contains("/+0x240/items") => {
                let p = r.f3(off + 0x48)?;
                if ok3(&p) {
                    let obj_type = u16p(off + 0x60);
                    let variant = r.b(off + 0x62)?;
                    let label = if obj_type == 719 { "Barrel" } else { "Pot" };
                    let mut o = labelled("gimmick", label, 108, path, off);
                    placed(&mut o, p, [1.0; 3], rot_at(off + 0x54)?);
                    let mut fo = Py::dict();
                    fo.set("position", hexes(off + 0x48, 4)).set("rotation", hexes(off + 0x54, 4));
                    o.set("field_offsets", fo);
                    o.set("props", Py::List(vec![
                        prop("drop row", hex(off + 0x64), "u16", u16p(off + 0x64), true, "row of fieldcmn/fixed_drop_param (item + count inside); 65535 = empty"),
                        prop("gimmick id", hex(off + 0x66), "u16", u16p(off + 0x66), false, "per-level counter"),
                        prop("model variant", hex(off + 0x62), "u8", variant, true, "0..1 = barrel style (g3005a..b), 0..6 = pot style (g3006a..g)"),
                        prop("object type", hex(off + 0x60), "u16", obj_type, false, "719 (0x2CF) = barrel (g3005), 720 (0x2D0) = pot (g3006)"),
                    ]));
                    out.push((off, o));
                }
            }
            108 if path.contains("/+0x280/items") => {
                let p = r.f3(off + 0x48)?;
                if ok3(&p) {
                    let obj_type = u16p(off + 0x60);
                    let variant = r.b(off + 0x62)?;
                    let sign_id = r.b(off + 0x63)?;
                    let mut o = labelled("gimmick", "Sign", 108, path, off);
                    placed(&mut o, p, [1.0; 3], rot_at(off + 0x54)?);
                    let mut fo = Py::dict();
                    fo.set("position", hexes(off + 0x48, 4)).set("rotation", hexes(off + 0x54, 4));
                    o.set("field_offsets", fo);
                    o.set("props", Py::List(vec![
                        prop("sign id", hex(off + 0x63), "u8", sign_id, true, "row of the region's book_ie text bank shown when reading this sign (255 = default empty message)"),
                        prop("model variant", hex(off + 0x62), "u8", variant, true, "0 = wooden post sign (g3021a), 1 = standing sign (g3021b)"),
                        prop("object type", hex(off + 0x60), "u16", obj_type, false, "735 (0x2DF) = signboard (g3021)"),
                    ]));
                    out.push((off, o));
                }
            }
            100 if path.contains("/+0x230/items") => {
                let p = r.f3(off + 0x34)?;
                if ok3(&p) {
                    let mut o = base_obj("gimmick", 100, path, off);
                    let mut o2 = Py::dict();
                    // key order of the Python literal: kind, label, shape, path, record_offset, ...
                    if let Py::Dict(items) = &o {
                        for (k, v) in items {
                            o2.set(k, v.clone());
                            if k == "kind" {
                                o2.set("label", "Treasure chest");
                            }
                        }
                    }
                    o = o2;
                    placed(&mut o, p, [1.0; 3], rot_at(off + 0x40)?);
                    let mut fo = Py::dict();
                    fo.set("position", hexes(off + 0x34, 4)).set("rotation", hexes(off + 0x40, 4));
                    o.set("field_offsets", fo);
                    o.set("props", Py::List(vec![
                        prop("drop row", hex(off + 0x2E), "u16", u16p(off + 0x2E), true, "row of fieldcmn/fixed_drop_param (item + count in the chest); same row as the 2D chest"),
                        prop("word 2C", hex(off + 0x2C), "u16", u16p(off + 0x2C), false, "unknown (0x40FF on most chests)"),
                        prop("object type", hex(off + 0x30), "u16", u16p(off + 0x30), false, "0x2CB = treasure chest"),
                    ]));
                    out.push((off, o));
                }
            }
            88 if path.contains("/+0x2E0/items") => {
                let p = r.f3(off + 0x08)?;
                if ok3(&p) {
                    let mut o = labelled("gimmick", "Tockle spot", 88, path, off);
                    placed(&mut o, p, [1.0; 3], [0.0; 3]);
                    let mut fo = Py::dict();
                    fo.set("position", hexes(off + 0x08, 4));
                    if r.u32(off)? >= 1 && off as u64 + 4 + r.u32(off + 4)? as u64 + 12 <= r.len() as u64 {
                        fo.set("position_shadow", hexes(off + 4 + r.u32(off + 4)? as usize, 4));
                    }
                    o.set("field_offsets", fo);
                    o.set("props", Py::List(vec![
                        prop("spirit row", hex(off + 0x50), "u16", u16p(off + 0x50), true, "row of fieldcmn/spirit_generator_table (which Tockle appears here); not decoded further"),
                        prop("word 44", hex(off + 0x44), "u32", r.u32(off + 0x44)?, false, "120 / 180 / 240 in d007_001a's three story groups (unknown)"),
                    ]));
                    out.push((off, o));
                }
            }
            104 if path.contains("/+0x218/items") => {
                let p = r.f3(off + 0x20)?;
                if ok3(&p) {
                    let mut o = base_obj("symbol", 104, path, off);
                    placed(&mut o, p, [1.0; 3], [0.0; 3]);
                    let mut fo = Py::dict();
                    fo.set("position", hexes(off + 0x20, 4));
                    o.set("field_offsets", fo);
                    o.set("props", Py::List(vec![
                        prop("type", hex(off + 0x5C), "u16", u16p(off + 0x5C), false, "2 on every record seen"),
                        prop("group", hex(off + 0x5E), "u16", u16p(off + 0x5E), true, "unknown id (0x8F..0xDC in d001_001a). NOT an encounter: monsters come from the Monster zone / spawn point records (docs/reference/ENCOUNTERS.md)"),
                        prop("flags 54", hex(off + 0x54), "u32", r.u32(off + 0x54)?, false, "0x1010000 / 0x1010001"),
                        prop("key 64", hex(off + 0x64), "u32", r.u32(off + 0x64)?, false, "0x0A...... like the actor key"),
                    ]));
                    out.push((off, o));
                }
            }
            120 | 124 if (size == 120 && path.contains("/+0x248/items")) || (size == 124 && (path.contains("/+0x250/items") || path.contains("/+0x260/items"))) => {
                let p = r.f3(off + 0x50)?;
                let rot = r.f3(off + 0x5C)?;
                if ok3(&p) {
                    let obj_type = u16p(off + 0x68);
                    let variant = r.b(off + 0x6A)?;
                    let label = match obj_type {
                        717 => "Double door",
                        718 => "Gate",
                        _ => "Door",
                    };
                    let mut o = labelled("gimmick", label, size as usize, path, off);
                    placed(&mut o, p, [1.0; 3], zero_bad(rot));
                    let mut fo = Py::dict();
                    fo.set("position", hexes(off + 0x50, 4)).set("rotation", hexes(off + 0x5C, 4));
                    o.set("field_offsets", fo);
                    o.set("props", Py::List(vec![
                        prop("object type", hex(off + 0x68), "u16", obj_type, false, "716 = Door (g3002), 717 = Double door (g3003), 718 = Gate (g3004)"),
                        prop("variant", hex(off + 0x6A), "u8", variant, true, "door style / model variant"),
                    ]));
                    out.push((off, o));
                }
            }
            72 if path.contains("/+0x268/items") || path.contains("/+0x270/items") || path.contains("/+0x2A0/items") => {
                let p = r.f3(off + 0x24)?;
                let rot = r.f3(off + 0x30)?;
                if ok3(&p) {
                    let (label, props) = if path.contains("/+0x268/items") {
                        ("Dresser / Wardrobe", vec![
                            prop("drop row", hex(off + 0x40), "u16", u16p(off + 0x40), true, "row of fieldcmn/fixed_drop_param (item / gold / coins in this dresser or wardrobe); 65535 = empty"),
                            prop("gimmick id", hex(off + 0x42), "u16", u16p(off + 0x42), false, "1023 = none"),
                            prop("model variant", hex(off + 0x3E), "u8", r.b(off + 0x3E)?, true, "0..17 = dresser / wardrobe style (g3007a..r)"),
                            prop("object type", hex(off + 0x3C), "u16", u16p(off + 0x3C), false, "0x2D1 = dresser / wardrobe"),
                        ])
                    } else if path.contains("/+0x270/items") {
                        ("Drawer", vec![
                            prop("drop row", hex(off + 0x40), "u16", u16p(off + 0x40), true, "row of fieldcmn/fixed_drop_param (item / gold / coins in this drawer); 65535 = empty"),
                            prop("gimmick id", hex(off + 0x42), "u16", u16p(off + 0x42), false, "1023 = none"),
                            prop("model variant", hex(off + 0x3E), "u8", r.b(off + 0x3E)?, true, "0..16 = drawer style (g3008a..q)"),
                            prop("object type", hex(off + 0x3C), "u16", u16p(off + 0x3C), false, "0x2D2 = drawer"),
                        ])
                    } else {
                        ("Bookshelf", vec![prop("book item", hex(off + 0x3C), "u16", u16p(off + 0x3C), true, "item id (recipe book / item found on this bookshelf); 65535 = none")])
                    };
                    let mut o = labelled("gimmick", label, 72, path, off);
                    placed(&mut o, p, [1.0; 3], zero_bad(rot));
                    let mut fo = Py::dict();
                    fo.set("position", hexes(off + 0x24, 4)).set("rotation", hexes(off + 0x30, 4));
                    o.set("field_offsets", fo);
                    o.set("props", Py::List(props));
                    out.push((off, o));
                }
            }
            24 if path.contains("/+0x298/items") => {
                let p = r.f3(off)?;
                if ok3(&p) {
                    let row = u16p(off + 0x10);
                    let mut o = labelled("gimmick", "Sparkly spot", 24, path, off);
                    placed(&mut o, p, [1.0; 3], [0.0; 3]);
                    let mut fo = Py::dict();
                    fo.set("position", hexes(off, 4));
                    o.set("field_offsets", fo);
                    o.set("props", Py::List(vec![
                        prop("glitter row", hex(off + 0x10), "u16", row, true, "row of fieldcmn/glitter_drop_param: the item the spot gives (65535 in the table = random materials of the area)"),
                        prop("glitter item", String::new(), "u16", t.glitter_item(row), false, "item of that row in the game's table (65535 = random materials)"),
                        prop("gimmick id", hex(off + 0x12), "u16", u16p(off + 0x12), false, "1023 = none"),
                    ]));
                    out.push((off, o));
                }
            }
            24 if path.contains("/+0x68/items") => {
                if r.u32(off + 0x08)? == 0xFFFFFFFF {
                    let word = r.u32(off + 0x0C)?;
                    let h = r.u32(off + 0x14)?;
                    let mut o = base_obj("exit", 24, path, off);
                    placed(&mut o, exit_positions.get(&h).copied().unwrap_or([0.0; 3]), [1.0; 3], [0.0; 3]);
                    let mut fo = Py::dict();
                    if let Some((b, _)) = exit_boxes.get(&h) {
                        fo.set("position", hexes(*b, 4)).set("position_shadow", hexes(b + 0x0C, 4));
                    }
                    o.set("field_offsets", fo);
                    o.set("companion", exit_boxes.get(&h).map(|(_, v)| Py::Str(hex(*v))).unwrap_or(Py::Null));
                    o.set("props", Py::List(vec![
                        prop("destination map", hex(off + 0x0C), "u16", word & 0xFFFF, true, "row of syscmn/level_map: the level this exit leads to"),
                        prop("locator", hex(off + 0x0E), "u16", word >> 16, true, "where the player arrives / exit kind (high half of the word)"),
                        prop("word 10", hex(off + 0x10), "u32", r.u32(off + 0x10)?, false, "unknown (0x30001FF on most exits)"),
                        prop("word 14", hex(off + 0x14), "u32", r.u32(off + 0x14)?, false, "unknown (looks like a hash / id)"),
                    ]));
                    out.push((off, o));
                }
            }
            48 if path.contains("/+0x1B8/items") => {
                let tag = r.le(off + 0x2A, 2);
                let dest = r.le(off + 0x28, 2);
                let p = r.f3(off + 0x10)?;
                if tag == 0x4003 && (0x100..0x1000).contains(&dest) && ok3(&p) {
                    let ry = r.f32(off + 0x20)?;
                    let mut o = base_obj("trigger", 48, path, off);
                    placed(&mut o, p, [1.0; 3], [0.0, if plausible(ry) { ry } else { 0.0 }, 0.0]);
                    let mut fo = Py::dict();
                    fo.set("position", hexes(off + 0x10, 4)).set("rotation", hexes(off + 0x1C, 4));
                    o.set("field_offsets", fo);
                    o.set("props", Py::List(vec![
                        prop("trigger id", hex(off + 0x28), "u16", dest, true, "level-local trigger id (not a map id); see docs/reference/LEVEL_FORMAT.md, Warps"),
                        prop("tag", hex(off + 0x2A), "u16", tag, false, "0x4003 on every trigger seen"),
                        prop("word 08", hex(off + 0x08), "u32", r.u32(off + 0x08)?, false, "unknown"),
                        prop("word 0C", hex(off + 0x0C), "u32", r.u32(off + 0x0C)?, false, "unknown"),
                        prop("word 2C", hex(off + 0x2C), "u32", r.u32(off + 0x2C)?, false, "unknown (looks like a hash)"),
                    ]));
                    out.push((off, o));
                }
            }
            68 => {
                let p = r.f3(off)?;
                let s = r.f3(off + 0x30)?;
                let kind = r.u32(off + 0x3C)?;
                if ok3(&p) && ok3(&s) {
                    let mut o = base_obj("placement", 68, path, off);
                    placed(&mut o, p, s, [0.0; 3]);
                    o.set("type", format!("0x{kind:08X}"));
                    let mut fo = Py::dict();
                    fo.set("position", hexes(off, 4)).set("position_shadow", hexes(off + 0x0C, 4)).set("scale", hexes(off + 0x30, 4));
                    o.set("field_offsets", fo);
                    out.push((off, o));
                }
            }
            120 => {
                let p = r.f3(off)?;
                let s = r.f3(off + 0x18)?;
                let rot = r.f3(off + 0x60)?;
                if ok3(&p) && ok3(&s) {
                    let mut o = base_obj("transform", 120, path, off);
                    placed(&mut o, p, s, zero_bad(rot));
                    let mut fo = Py::dict();
                    fo.set("position", hexes(off, 4)).set("scale", hexes(off + 0x18, 4)).set("rotation", hexes(off + 0x60, 4));
                    o.set("field_offsets", fo);
                    out.push((off, o));
                }
            }
            _ => {}
        }
    }
    out.sort_by_key(|(off, _)| *off);
    let own_id = ["Treasure chest", "Tockle spot", "Sparkly spot", "Dresser / Wardrobe", "Drawer", "Bookshelf", "Sign", "Door", "Double door", "Gate"];
    let mut i = 0;
    let mut objs = Vec::with_capacity(out.len());
    for (off, mut o) in out {
        let label_own = matches!(o.get("label"), Some(Py::Str(l)) if own_id.contains(&l.as_str()));
        if label_own || o.get("party_member").is_some() || o.get("camp_prop").is_some() {
            o.set("id", format!("g_{}", hex(off)));
        } else {
            o.set("id", format!("{i:03}_{}", hex(off)));
            i += 1;
        }
        objs.push(o);
    }
    Ok(objs)
}

/// An object whose Python literal has "label" right after "kind".
fn labelled(kind: &str, label: &str, shape: usize, path: &str, off: usize) -> Py {
    let mut o = Py::dict();
    o.set("kind", kind).set("label", label).set("shape", shape).set("path", path).set("record_offset", hex(off));
    o
}

/// `str(path.relative_to(PROJECT_ROOT))` on Windows.
fn rel_win(p: &Path, root: &Path) -> String {
    let s = p.strip_prefix(root).unwrap_or(p).to_string_lossy().into_owned();
    if cfg!(windows) { s.replace('/', "\\") } else { s }
}

/// The folders below `3d/bg` with their names in lower case: listing them for every level took most of the export.
fn background_dirs(data: &Path) -> Vec<(String, PathBuf)> {
    std::fs::read_dir(data.join("packs").join("3d").join("bg"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|d| d.path().is_dir())
        .map(|d| (d.file_name().to_string_lossy().to_lowercase(), d.path()))
        .collect()
}

fn find_background(data: &Path, root: &Path, id: &str, dirs: &[(String, PathBuf)]) -> Option<String> {
    let bg = data.join("packs").join("3d").join("bg");
    let p = bg.join(id).join(format!("{id}.bch"));
    if p.is_file() {
        return Some(rel_win(&p, root));
    }
    // glob(f"{id}*/*.bch"), sorted like WindowsPath (case-insensitive parts)
    let lid = id.to_lowercase();
    let mut matches: Vec<PathBuf> = vec![];
    for (_, dir) in dirs.iter().filter(|(name, _)| name.starts_with(&lid)) {
        for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if f.path().is_file() && f.file_name().to_string_lossy().to_lowercase().ends_with(".bch") {
                matches.push(f.path());
            }
        }
    }
    matches.sort_by_key(|p| p.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>());
    matches.first().map(|p| rel_win(p, root))
}

/// `map_tool.py export [--all] [--only ID] [--limit N]`.
pub fn export_maps(root: &Path, only: Option<&str>, limit: Option<usize>, log: &(dyn Fn(String) + Sync)) -> std::io::Result<usize> {
    use rayon::prelude::*;
    let data = root.join("game_data");
    let out_dir = root.join("game_assets").join("maps");
    crate::extract::mkdirs(&out_dir)?;
    let level3d = data.join("packs").join("level3d");
    let mut ids: Vec<String> = std::fs::read_dir(&level3d)
        .map(|rd| rd.flatten().filter(|d| d.path().join("level3d.bxon").is_file()).map(|d| d.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    ids.sort();
    if let Some(o) = only {
        ids.retain(|i| i == o);
    }
    if let Some(n) = limit {
        ids.truncate(n);
    }
    log(format!("Decoding {} level packs into {}...", ids.len(), rel_win(&out_dir, Path::new(""))));
    let tables = Tables::load(&data).map_err(std::io::Error::other)?;
    let bg_dirs = background_dirs(&data);
    let rows: Vec<Result<Py, String>> = ids
        .par_iter()
        .map(|id| -> Result<Py, String> {
            let src = level3d.join(id).join("level3d.bxon");
            let raw = std::fs::read(&src).map_err(|e| e.to_string())?;
            let structure = StructDecoder::new(&raw)?.decode()?;
            let objects = candidate_objects(&structure, &Raw(&raw), &tables)?;
            let l2d = data.join("packs").join("level2d").join(id).join("level2d.bxon");
            let bg = find_background(&data, root, id, &bg_dirs);
            let mut scene = Py::dict();
            scene
                .set("format", "DQXI_LEVEL3D")
                .set("id", id.as_str())
                .set("source", rel_win(&src, root))
                .set("background_bch", bg.clone().map(Py::Str).unwrap_or(Py::Null))
                .set("level2d_source", if l2d.is_file() { Py::Str(rel_win(&l2d, root)) } else { Py::Null })
                .set("size", raw.len())
                .set("objects", Py::List(objects.clone()));
            let target = out_dir.join(id);
            crate::extract::mkdirs(&target).map_err(|e| e.to_string())?;
            crate::extract::write_text(&target.join("scene.json"), &crate::json::dumps_indent2_utf8(&scene)).map_err(|e| e.to_string())?;
            crate::extract::write_text(&target.join("structure.json"), &crate::json::dumps_indent2(&structure)).map_err(|e| e.to_string())?;
            std::fs::write(target.join("level3d.source.bxon"), &raw).map_err(|e| e.to_string())?;
            for member in ["level2d.bxon", "leveldmap.bxon"] {
                let p = data.join("packs").join("level2d").join(id).join(member);
                if p.is_file() {
                    std::fs::copy(&p, target.join(member)).map_err(|e| e.to_string())?;
                }
            }
            let mut row = Py::dict();
            row.set("map", id.as_str()).set("objects", objects.len()).set("background", bg.map(Py::Str).unwrap_or(Py::Null));
            Ok(row)
        })
        .collect();
    let mut ok_rows = vec![];
    for (id, r) in ids.iter().zip(rows) {
        match r {
            Ok(row) => ok_rows.push(row),
            Err(e) => log(format!("  [ERROR] {id}: {e}")),
        }
    }
    let total: i64 = ok_rows.iter().map(|r| if let Some(Py::Int(n)) = r.get("objects") { *n } else { 0 }).sum();
    let mut summary = Py::dict();
    summary.set("maps", ok_rows.len()).set("objects", total).set("rows", Py::List(ok_rows.clone()));
    crate::extract::write_text(&out_dir.join("maps_summary.json"), &crate::json::dumps_indent2(&summary))?;
    log(format!("Exported {} maps with {total} candidate objects", ok_rows.len()));
    Ok(ids.len() - ok_rows.len())
}

#[cfg(test)]
mod tests {
    #[test]
    fn encounter_paths() {
        assert!(super::enc_path("root/+0x04/items[3]/+0x00/items[1]", "0x00"));
        assert!(super::enc_path("root/a/+0x04/items/+0x08/items", "0x08"));
        assert!(!super::enc_path("root/+0x04/items[x]/+0x00/items", "0x00"));
    }
}

/// `map_tool.candidate_objects(struct_data, raw)` for other modules (tables from `<root>/game_data`).
pub fn candidates(root: &Path, structure: &Py, raw: &[u8]) -> Result<Vec<Py>, String> {
    let t = Tables::load(&root.join("game_data"))?;
    candidate_objects(structure, &Raw(raw), &t)
}

/// `map_tool.write_edit`: one edit of a project file, a float by default or `"type"` u8 / u16 / u32 / f32.
pub fn write_edit(raw: &mut [u8], off: usize, edit: &Py) -> Result<(), String> {
    let kind = edit.get("type").and_then(|t| t.as_str()).unwrap_or("f32");
    let value = edit.get("value").ok_or("KeyError: 'value'")?;
    let put = |raw: &mut [u8], b: &[u8]| -> Result<(), String> {
        raw.get_mut(off..off + b.len()).ok_or_else(|| format!("pack_into requires a buffer of at least {} bytes", off + b.len()))?.copy_from_slice(b);
        Ok(())
    };
    match kind {
        "f32" => put(raw, &(value.as_float().ok_or("could not convert the value to float")? as f32).to_le_bytes()),
        "u8" | "u16" | "u32" => {
            let size = match kind { "u8" => 1, "u16" => 2, _ => 4 };
            let number = crate::text::py_int(value).ok_or("invalid literal for int()")?;
            if !(0..(1i64 << (8 * size))).contains(&number) {
                return Err(format!("offset 0x{off:X}: {number} does not fit {kind}"));
            }
            put(raw, &(number as u32).to_le_bytes()[..size])
        }
        _ => Err(format!("unknown edit type {}", crate::bxon_grow::py_repr_str(kind))),
    }
}
