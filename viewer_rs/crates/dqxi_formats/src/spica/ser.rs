//! SPICA's BinarySerializer + H3DRelocator.ToRelative + H3D.Save.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use super::de::{legacy_diff, R};
use super::graph::*;
use super::hooks;
use super::schema::{Cls, El, F, T};
use super::sort::net_sort;

/// MemoryStream: seeking past the end leaves a gap that a later write fills with zeros
#[derive(Default)]
pub struct Stream { pub buf: Vec<u8>, pub pos: usize }

impl Stream {
    pub fn write(&mut self, b: &[u8]) {
        let end = self.pos + b.len();
        if end > self.buf.len() { self.buf.resize(end, 0); }
        self.buf[self.pos..end].copy_from_slice(b);
        self.pos = end;
    }
    pub fn u8(&mut self, v: u8) { self.write(&[v]) }
    pub fn u16(&mut self, v: u16) { self.write(&v.to_le_bytes()) }
    pub fn u32(&mut self, v: u32) { self.write(&v.to_le_bytes()) }
    pub fn i32(&mut self, v: i32) { self.write(&v.to_le_bytes()) }
    pub fn f32(&mut self, v: f32) { self.write(&v.to_bits().to_le_bytes()) }
    pub fn u24(&mut self, v: u32) { self.write(&[v as u8, (v >> 8) as u8, (v >> 16) as u8]) }
    pub fn floats(&mut self, v: &[f32]) { for &x in v { self.f32(x) } }
    pub fn align(&mut self, n: usize) {
        if n > 1 {
            let r = self.pos % n;
            if r != 0 { self.pos += n - r; }
        }
    }
    pub fn len(&self) -> usize { self.buf.len() }
}

pub struct RefV {
    pub value: V,
    pub parent: Option<Id>,
    pub info: Option<&'static F>,
    pub pos: i64,
    pub has_len: bool,
    pub two_ptr: bool,
    pub ptr_off: u32,
    pub padding: usize,
    pub childs: usize,
}

#[derive(Clone, Copy, Debug)]
struct ObjInfo { pos: u32, len: i32 }

#[derive(PartialEq, Eq, Hash, Clone, Debug)]
enum Key { N(Id), S(Rc<str>), U(u32) }

pub const CONTENTS: usize = 0;
pub const STRINGS: usize = 1;
pub const COMMANDS: usize = 2;
pub const RAW_DATA: usize = 3;
pub const RAW_EXT: usize = 4;
pub const RELOCATION: usize = 5;

pub struct Section { pub list: usize, cmp: u8, header: bool, pub position: i32, pub length: i32, padding: usize }

pub struct Ser<'g> {
    pub g: &'g mut Graph,
    pub w: Stream,
    pub refs: Vec<RefV>,
    pub lists: Vec<Vec<usize>>,
    pub sec: Vec<Section>,
    objp: HashMap<Key, ObjInfo>,
    /// byte[] keys of `objp` by content hash (SPICA keeps only the first byte[] of any content)
    bytes_seen: HashMap<u64, Vec<Id>>,
    pub pointers: Vec<usize>,
    current: Option<usize>,
    pub rev: u32,
}

fn hash_bytes(b: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.hash(&mut h);
    h.finish()
}

impl<'g> Ser<'g> {
    pub fn new(g: &'g mut Graph, rev: u32) -> Self {
        let mut s = Ser {
            g, w: Stream::default(), refs: vec![], lists: vec![], sec: vec![], objp: HashMap::new(), bytes_seen: HashMap::new(),
            pointers: vec![], current: None, rev,
        };
        for (cmp, header, padding) in [(0u8, true, 1usize), (1, false, 0x10), (0, false, 0x80), (2, false, 0x80), (2, false, 0x80), (0, false, 1)] {
            let list = s.new_list();
            s.sec.push(Section { list, cmp, header, position: 0, length: 0, padding });
        }
        s
    }
    fn new_list(&mut self) -> usize {
        self.lists.push(vec![]);
        self.lists.len() - 1
    }
    pub fn new_ref(&mut self, value: V) -> RefV {
        let childs = self.new_list();
        RefV { value, parent: None, info: None, pos: -1, has_len: false, two_ptr: false, ptr_off: 0, padding: 0, childs }
    }
    /// Sections[id].Values.Add(Ref)
    pub fn push_section(&mut self, sid: usize, r: RefV) {
        self.refs.push(r);
        let i = self.refs.len() - 1;
        let l = self.sec[sid].list;
        self.lists[l].push(i);
    }

    // ------------------------------------------------------------------ identity / dedup (ObjPointers)

    fn key(&self, v: &V) -> Option<Key> {
        match v { V::N(i) => Some(Key::N(*i)), V::Str(s) => Some(Key::S(s.clone())), V::U32(x) => Some(Key::U(*x)), _ => None }
    }
    fn byte_array<'a>(&'a self, v: &V) -> Option<&'a [u8]> {
        if let V::N(i) = v {
            let n = self.g.node(*i);
            if let (Ty::Array(El::U8), Data::Seq(Seq::U8(b))) = (n.ty, &n.data) { return Some(b); }
        }
        None
    }
    fn find_bytes(&self, content: &[u8]) -> Option<Id> {
        let ids = self.bytes_seen.get(&hash_bytes(content))?;
        ids.iter().copied().find(|&i| matches!(self.g.seq(i), Seq::U8(b) if b.as_slice() == content))
    }
    fn add_obj_info(&mut self, v: &V, position: usize) {
        let mut is_bytes = false;
        if let Some(b) = self.byte_array(v) {
            if self.find_bytes(b).is_some() { return; }
            is_bytes = true;
        }
        let Some(k) = self.key(v) else { return };
        if !self.objp.contains_key(&k) {
            self.objp.insert(k, ObjInfo { pos: position as u32, len: (self.w.pos as i64 - position as i64) as i32 });
            if is_bytes {
                let h = hash_bytes(self.byte_array(v).unwrap());
                self.bytes_seen.entry(h).or_default().push(v.id().unwrap());
            }
        }
    }
    fn get_obj_info(&self, v: &V, info: Option<&F>) -> R<ObjInfo> {
        let out = ObjInfo { pos: self.w.pos as u32, len: 0 };
        if info.map(|f| f.name == "Program").unwrap_or(false)
            && let Some(b) = self.byte_array(v) {
                if let Some(first) = self.find_bytes(b) { return Ok(self.objp[&Key::N(first)]); }
                return Ok(out);
            }
        if let Some(k) = self.key(v)
            && let Some(o) = self.objp.get(&k) { return Ok(*o); }
        if let V::N(id) = v
            && let Data::Seq(Seq::Vals(items)) = &self.g.node(*id).data {
                let (mut start, mut end, mut matches) = (0u32, 0i64, 0usize);
                for e in items {
                    let Some(k) = self.key(e) else {
                        if e.is_null() { return Err("ContainsKey(null): a list holds a null element".into()); }
                        break;
                    };
                    match self.objp.get(&k) {
                        Some(o) if end == o.pos as i64 || end == 0 => {
                            if matches == 0 {
                                start = o.pos;
                                end = o.pos as i64;
                            }
                            matches += 1;
                            end += o.len as i64;
                        }
                        _ => break,
                    }
                }
                if matches > 0 && matches == items.len() { return Ok(ObjInfo { pos: start, len: end as i32 }); }
            }
        Ok(out)
    }

    // ------------------------------------------------------------------ sections

    fn write_section_id(&mut self, sid: usize) -> R<()> {
        let list = self.sec[sid].list;
        if self.sec[sid].cmp != 0 {
            let mut vals = std::mem::take(&mut self.lists[list]);
            vals.retain(|&r| !self.refs[r].value.is_null());
            let raw = self.sec[sid].cmp == 2;
            let mut err = None;
            {
                let refs = &self.refs;
                let g = &*self.g;
                if raw {
                    net_sort(&mut vals, |&l, &r| {
                        let (Some(pl), Some(pr)) = (refs[l].parent, refs[r].parent) else {
                            err = Some("RawData reference without a parent".to_string());
                            return 0;
                        };
                        let (cl, cr) = (g.cls(pl), g.cls(pr));
                        if cl == cr { 0 } else if cl == Some(Cls::Texture) { -1 } else { 1 }
                    });
                } else {
                    let s: Vec<Vec<u16>> = (0..refs.len()).map(|_| vec![]).collect();
                    let mut keyed = s;
                    for &r in &vals { keyed[r] = to_string_units(g, &refs[r].value); }
                    net_sort(&mut vals, |&l, &r| compare_string(&keyed[l], &keyed[r]));
                }
            }
            if let Some(e) = err { return Err(e); }
            self.lists[list] = vals;
        }
        let header_pos = self.w.pos;
        if self.sec[sid].header {
            // H3DHeader is written twice; this first copy only matters for its inline "BCH" magic string
            let rev = self.rev;
            let size = 4 + 4 + 4 * (if rev >= 0x21 { 5 } else { 4 }) * 2 + 4 + 4 + 8 + if rev >= 8 { 4 } else { 0 };
            self.w.write(&vec![0u8; size]);
            self.objp.entry(Key::S(Rc::from("BCH"))).or_insert(ObjInfo { pos: header_pos as u32, len: 4 });
        }
        self.sec[sid].position = self.w.pos as i32;
        self.write_section(list, 0)?;
        self.sec[sid].length = self.w.pos as i32 - self.sec[sid].position;
        let pad = self.sec[sid].padding;
        self.w.align(pad);
        Ok(())
    }

    fn is_list_ref(&self, r: usize) -> bool { self.refs[r].info.map(|f| f.t.is_list()).unwrap_or(false) }

    fn write_section(&mut self, list: usize, start: usize) -> R<()> {
        let mut i = start;
        while i < self.lists[list].len() {
            let r = self.lists[list][i];
            if self.is_list_ref(r) {
                self.current = Some(r);
                self.write_ref(r)?;
            }
            i += 1;
        }
        let mut i = start;
        while i < self.lists[list].len() {
            let r = self.lists[list][i];
            if !self.is_list_ref(r) {
                self.current = Some(r);
                self.write_ref(r)?;
            }
            i += 1;
        }
        let last = self.lists[list].len();
        let mut i = start;
        while i < self.lists[list].len() {
            let c = self.refs[self.lists[list][i]].childs;
            self.write_section(c, 0)?;
            i += 1;
        }
        if self.lists[list].len() > last { self.write_section(list, last)?; }
        Ok(())
    }

    fn list_count(&self, v: &V) -> Option<usize> {
        if let V::N(i) = v
            && let Data::Seq(s) = &self.g.node(*i).data { return Some(s.len()); }
        None
    }

    /// WriteValue(RefValue)
    fn write_ref(&mut self, r: usize) -> R<()> {
        let value = self.refs[r].value.clone();
        let info = self.refs[r].info;
        let parent = self.refs[r].parent;
        let range = info.map(|f| f.range()).unwrap_or(false);
        let before = info.map(|f| f.short_before).unwrap_or(false);
        if self.refs[r].padding != 0 { let p = self.refs[r].padding; self.w.align(p); }
        let count = self.list_count(&value);
        if value.is_null() || !(count.is_none() || count.unwrap() > 0 || range) { return Ok(()); }
        let oi = self.get_obj_info(&value, info)?;
        let position = self.w.pos;
        if oi.pos as usize == position {
            if let (Some(p), Some(f)) = (parent, info)
                && f.t == T::Array(El::U32) && self.g.cls(p).map(|c| c.info().cmd).unwrap_or(false) {
                    hooks::serialize_cmd(self, p, &value)?;
                }
            self.add_obj_info(&value, position);
            self.write_value(&value)?;
        }
        let slot = self.refs[r].pos;
        if slot != -1 {
            let end = self.w.pos;
            self.w.pos = slot as usize;
            let pointer = oi.pos.wrapping_add(self.refs[r].ptr_off);
            if !before { self.write_pointer(pointer); }
            if self.refs[r].has_len {
                if range {
                    self.write_pointer(if oi.len != 0 { oi.len as u32 } else { end as u32 });
                } else if before {
                    self.w.u16(count.unwrap_or(0) as u16);
                } else {
                    self.w.i32(count.unwrap_or(0) as i32);
                }
            }
            if before { self.write_pointer(pointer); }
            if self.refs[r].two_ptr { self.write_pointer(pointer); }
            self.w.pos = end;
        }
        Ok(())
    }

    pub fn write_pointer(&mut self, p: u32) {
        self.pointers.push(self.w.pos);
        self.w.u32(p);
    }

    fn is_class(&self, v: &V) -> bool {
        match v {
            V::Str(_) => true,
            V::N(i) => match self.g.node(*i).ty { Ty::Obj(c) => c.info().class, _ => true },
            _ => false,
        }
    }

    /// WriteValue(object)
    pub fn write_value(&mut self, v: &V) -> R<()> {
        let position = self.w.pos;
        match v {
            V::Null => return Err("WriteValue(null)".into()),
            V::U8(x) => self.w.u8(*x),
            V::I8(x) => self.w.u8(*x as u8),
            V::U16(x) => self.w.u16(*x),
            V::I16(x) => self.w.u16(*x as u16),
            V::U32(x) => self.w.u32(*x),
            V::I32(x) => self.w.i32(*x),
            V::F32(x) => self.w.f32(*x),
            V::Bool(b) => self.w.u32(*b as u32),
            V::Vec2(a) => self.w.floats(a),
            V::Vec3(a) => self.w.floats(a),
            V::Vec4(a) => self.w.floats(a),
            V::M33(a) => self.w.floats(&a[..]),
            V::M34(a) => self.w.floats(&a[..]),
            V::M44(a) => self.w.floats(&a[..]),
            V::Rgba(b) => self.w.write(b),
            V::Str(s) => {
                let b = ascii(s);
                self.w.write(&b);
                self.w.u8(0);
            }
            V::N(id) => {
                let id = *id;
                if matches!(self.g.node(id).data, Data::Seq(_)) { self.write_list(id)?; } else { self.write_object(id)?; }
            }
        }
        if self.byte_array(v).is_some() { self.add_obj_info(v, position); }
        if self.is_class(v) { self.add_obj_info(v, position); }
        Ok(())
    }

    fn write_list(&mut self, id: Id) -> R<()> {
        let el = match self.g.node(id).ty { Ty::List(e) | Ty::Array(e) => e, _ => unreachable!() };
        match self.g.seq(id).clone() {
            Seq::U8(v) => self.w.write(&v),
            Seq::I8(v) => for x in v { self.w.u8(x as u8) },
            Seq::U16(v) => for x in v { self.w.u16(x) },
            Seq::I16(v) => for x in v { self.w.u16(x as u16) },
            Seq::U32(v) => for x in v { self.w.u32(x) },
            Seq::I32(v) => for x in v { self.w.i32(x) },
            Seq::F32(v) => for x in v { self.w.f32(x) },
            Seq::Bool(v) => {
                let (mut bits, mut n) = (0u32, 0);
                for b in v {
                    bits |= (b as u32) << n;
                    n += 1;
                    if n == 32 {
                        self.w.u32(bits);
                        bits = 0;
                        n = 0;
                    }
                }
                if n != 0 { self.w.u32(bits); }
            }
            Seq::Vals(v) => {
                if v.is_empty() { return Ok(()); }
                for e in v {
                    if !el.is_value() {
                        let mut r = self.new_ref(e);
                        r.pos = self.w.pos as i64;
                        self.add_reference(el.t(), r)?;
                        self.w.pos += 4;
                    } else {
                        self.write_value(&e)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn write_object(&mut self, id: Id) -> R<()> {
        let c = self.g.cls(id).unwrap();
        let info = c.info();
        if info.unsupported { return Err(format!("{} is not ported (no game BCH uses it)", info.name)); }
        if info.custom && hooks::serialize(self, id, c)? { return Ok(()); }
        for (fi, f) in info.fields.iter().enumerate() {
            if !f.ver_ok(self.rev) { continue; }
            let fv = self.g.fields(id)[fi].clone();
            let t = f.t;
            if t.is_value_type() || f.inline() || t.type_inline() {
                if t.is_list() && f.fixed.is_none() {
                    let n = self.list_count(&fv).ok_or("inline list field is null")?;
                    self.w.i32(n as i32);
                }
                self.write_value(&fv)?;
            } else {
                let has_len = f.fixed.is_none() && t.is_list();
                let mut r = self.new_ref(fv);
                r.parent = Some(id);
                r.info = Some(f);
                r.pos = self.w.pos as i64;
                r.has_len = has_len;
                r.two_ptr = f.repeat();
                self.add_reference(t, r)?;
                self.w.pos += 4 + if has_len { f.len_size() } else { 0 } + if f.repeat() { 4 } else { 0 };
            }
            self.w.align(f.pad as usize);
        }
        Ok(())
    }

    pub fn add_reference(&mut self, t: T, r: RefV) -> R<()> {
        let sid = match t { T::Str | T::Obj(Cls::Utf16) => Some(STRINGS), T::Array(El::U32) => Some(COMMANDS), _ => None };
        match sid {
            Some(s) => self.push_section(s, r),
            None => {
                let cur = self.current.ok_or("reference outside a section")?;
                self.refs.push(r);
                let i = self.refs.len() - 1;
                let l = self.refs[cur].childs;
                self.lists[l].push(i);
            }
        }
        Ok(())
    }

    /// H3DRelocator.AddCmdReloc
    pub fn add_cmd_reloc(&mut self, target: u32, pointer: usize) -> R<()> {
        let addr = ((pointer as i64 - self.sec[COMMANDS].position as i64) as u32) >> 2;
        let target = (target as i32 - legacy_diff(target, self.rev as i32)) as u32;
        let flags = target | (2 << 4);
        if addr > 0x1ff_ffff { return Err(format!("Pointer address {addr:08X} doesn't fit on 25-bits space!")); }
        let r = self.new_ref(V::U32(addr | (flags << 25)));
        self.push_section(RELOCATION, r);
        Ok(())
    }
}

pub fn ascii(s: &str) -> Vec<u8> {
    if s.is_ascii() { return s.as_bytes().to_vec(); }
    s.chars().map(|c| if (c as u32) < 0x80 { c as u8 } else { b'?' }).collect()
}

/// Value.ToString() as UTF-16 code units (string / H3DStringUtf16)
fn to_string_units(g: &Graph, v: &V) -> Vec<u16> {
    match v {
        V::Str(s) => s.encode_utf16().collect(),
        V::N(i) => match g.ext(*i) { Ext::Utf16(Some(s)) => s.encode_utf16().collect(), _ => vec![] },
        _ => vec![],
    }
}

/// H3DComparers.CompareString: chars compared as (byte)
fn compare_string(l: &[u16], r: &[u16]) -> i32 {
    for (a, b) in l.iter().zip(r) {
        let (a, b) = (*a as u8, *b as u8);
        if a != b { return if a < b { -1 } else { 1 }; }
    }
    if l.len() == r.len() { 0 } else if l.len() < r.len() { -1 } else { 1 }
}

#[derive(Default)]
struct Hdr {
    contents: (i32, i32),
    strings: (i32, i32),
    commands: (i32, i32),
    raw_data: (i32, i32),
    raw_ext: (i32, i32),
    reloc_addr: i32,
}

impl Hdr {
    fn section_of(&self, p: i64) -> R<u32> {
        let inr = |(s, l): (i32, i32)| p >= s as i64 && p < s as i64 + l as i64;
        if inr(self.contents) { Ok(0) }
        else if inr(self.strings) { Ok(1) }
        else if inr(self.commands) { Ok(2) }
        else if inr(self.raw_data) { Ok(4) }
        else if inr(self.raw_ext) { Ok(9) }
        else { Err(format!("pointer 0x{p:x} outside every section")) }
    }
    fn rel(&self, p: i64, s: u32) -> u32 {
        let base = match s { 0 => self.contents.0, 1 => self.strings.0, 2 => self.commands.0, 4 => self.raw_data.0, 9 => self.raw_ext.0, _ => 0 };
        (p - base as i64) as u32
    }
}

/// H3D.Save
pub fn save(g: &mut Graph, root: Id) -> R<Vec<u8>> {
    let Ext::H3D { bc, fc, conv, flags } = *g.ext(root) else { return Err("root is not an H3D".into()) };
    if bc == 7 { return Err("BackwardCompatibility 7 (Pokemon bounding boxes) is not ported".into()); }
    // shader fix: every shader takes the Program of the first shader with its name
    let shaders_dict = g.get(root, "Shaders").id().unwrap();
    let shaders = g.list_ids(g.get(shaders_dict, "Values").id().unwrap());
    for &s in &shaders {
        let name = g.get(s, "_Name").clone();
        let first = shaders.iter().copied().find(|&o| *g.get(o, "_Name") == name).unwrap();
        let prog = g.get(first, "Program").clone();
        g.set(s, "Program", prog);
    }
    let uninit_data = if let V::I32(x) = g.get(root, "UninitShaderDataSize") { *x } else { 0 };
    let uninit_cmd = if let V::I32(x) = g.get(root, "UninitShaderCommandSize") { *x } else { 0 };
    let mut s = Ser::new(g, bc as u32);
    let r = s.new_ref(V::N(root));
    s.push_section(CONTENTS, r);
    for sid in 0..6 { s.write_section_id(sid)?; }
    let address_count = (s.lists[s.sec[RAW_DATA].list].len() + s.lists[s.sec[RAW_EXT].list].len()) as u16;
    let uninit_data = if shaders.is_empty() { address_count as i32 * 4 } else { uninit_data };
    let sp = |i: usize| (s.sec[i].position, s.sec[i].length);
    let h = Hdr {
        contents: sp(CONTENTS), strings: sp(STRINGS), commands: sp(COMMANDS), raw_data: sp(RAW_DATA), raw_ext: sp(RAW_EXT),
        reloc_addr: s.sec[RELOCATION].position,
    };
    // ToRelative
    for p in s.pointers.clone() {
        let position = s.w.pos;
        let b = &s.w.buf[p..p + 4];
        let target_addr = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let target = h.section_of(target_addr as i64)?;
        let source = h.section_of(p as i64)?;
        let mut paddr = h.rel(p as i64, source);
        if target != 1 { paddr >>= 2; }
        s.w.pos = p;
        s.w.u32(h.rel(target_addr as i64, target));
        let target = (target as i32 - legacy_diff(target, bc as i32)) as u32;
        let fl = target | (source << 4);
        if paddr > 0x1ff_ffff { return Err(format!("Pointer address {paddr:08X} doesn't fit on 25-bits space!")); }
        s.w.pos = position;
        if source != 2 { s.w.u32(paddr | (fl << 25)); }
    }
    let reloc_len = s.w.len() as i32 - h.reloc_addr;
    // the header
    s.w.pos = 0;
    s.w.write(b"BCH\0");
    s.w.u8(bc);
    s.w.u8(fc);
    s.w.u16(conv);
    let v21 = bc >= 0x21;
    for (i, a) in [h.contents.0, h.strings.0, h.commands.0, h.raw_data.0].into_iter().enumerate() {
        s.w.i32(a);
        if i == 3 && v21 { s.w.i32(h.raw_ext.0); }
    }
    s.w.i32(h.reloc_addr);
    for (i, l) in [h.contents.1, h.strings.1, h.commands.1, h.raw_data.1].into_iter().enumerate() {
        s.w.i32(l);
        if i == 3 && v21 { s.w.i32(h.raw_ext.1); }
    }
    s.w.i32(reloc_len);
    s.w.i32(uninit_data);
    s.w.i32(uninit_cmd);
    if bc >= 8 {
        s.w.u8(flags);
        s.w.align(2);
        s.w.u16(address_count);
    }
    Ok(std::mem::take(&mut s.w.buf))
}
