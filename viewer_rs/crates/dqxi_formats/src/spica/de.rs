//! SPICA's BinaryDeserializer + H3DRelocator.ToAbsolute + H3D.Open.

use std::collections::HashMap;
use std::rc::Rc;

use super::graph::*;
use super::hooks;
use super::schema::{Cls, El, F, T};

pub type R<T> = Result<T, String>;

#[derive(Clone, Debug, Default)]
pub struct Header {
    pub bc: u8,
    pub fc: u8,
    pub conv: u16,
    pub contents_addr: i32,
    pub strings_addr: i32,
    pub commands_addr: i32,
    pub raw_data_addr: i32,
    pub raw_ext_addr: i32,
    pub reloc_addr: i32,
    pub contents_len: i32,
    pub strings_len: i32,
    pub commands_len: i32,
    pub raw_data_len: i32,
    pub raw_ext_len: i32,
    pub reloc_len: i32,
    pub uninit_data_len: i32,
    pub uninit_cmd_len: i32,
    pub flags: u8,
    pub address_count: u16,
}

pub struct De<'g> {
    pub buf: Vec<u8>,
    pub pos: usize,
    pub rev: u32,
    pub g: &'g mut Graph,
    objects: HashMap<u32, Id>,
    list_objs: HashMap<usize, V>,
}

impl<'g> De<'g> {
    pub fn new(buf: Vec<u8>, g: &'g mut Graph) -> Self {
        De { buf, pos: 0, rev: 0, g, objects: HashMap::new(), list_objs: HashMap::new() }
    }

    fn eos<X>(&self) -> R<X> { Err(format!("unexpected end of stream at 0x{:x}", self.pos)) }
    pub fn bytes(&mut self, n: usize) -> R<&[u8]> {
        if self.pos + n > self.buf.len() { return self.eos(); }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    /// BinaryReader.ReadBytes: as many as there are
    pub fn read_bytes_upto(&mut self, n: usize) -> Vec<u8> {
        let start = self.pos.min(self.buf.len());
        let end = (self.pos + n).min(self.buf.len());
        self.pos = end.max(self.pos);
        self.buf[start..end].to_vec()
    }
    pub fn u8(&mut self) -> R<u8> { Ok(self.bytes(1)?[0]) }
    pub fn u16(&mut self) -> R<u16> { let b = self.bytes(2)?; Ok(u16::from_le_bytes([b[0], b[1]])) }
    pub fn u32(&mut self) -> R<u32> { let b = self.bytes(4)?; Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]])) }
    pub fn i32(&mut self) -> R<i32> { Ok(self.u32()? as i32) }
    pub fn f32(&mut self) -> R<f32> { Ok(f32::from_bits(self.u32()?)) }
    pub fn u24(&mut self) -> R<u32> { let b = self.bytes(3)?; Ok(b[0] as u32 | (b[1] as u32) << 8 | (b[2] as u32) << 16) }
    fn floats<const N: usize>(&mut self) -> R<[f32; N]> {
        let mut a = [0f32; N];
        for x in a.iter_mut() { *x = self.f32()?; }
        Ok(a)
    }
    pub fn align(&mut self, n: u8) {
        if n > 1 {
            let r = self.pos % n as usize;
            if r != 0 { self.pos += n as usize - r; }
        }
    }

    /// BinaryReader.ReadChar loop (UTF-8) until '\0'
    pub fn read_string(&mut self) -> R<Rc<str>> {
        let start = self.pos;
        let Some(len) = self.buf.get(start..).and_then(|s| s.iter().position(|&b| b == 0)) else { return self.eos() };
        let raw = &self.buf[start..start + len];
        self.pos = start + len + 1;
        if raw.is_ascii() {
            // SAFETY-free: ASCII is UTF-8
            return Ok(Rc::from(std::str::from_utf8(raw).unwrap()));
        }
        Ok(Rc::from(String::from_utf8_lossy(raw).as_ref()))
    }

    pub fn read_header(&mut self) -> R<Header> {
        self.pos = 0;
        let magic = self.read_string()?;
        if &*magic != "BCH" { return Err(format!("not a BCH file (magic {magic:?})")); }
        let mut h = Header { bc: self.u8()?, fc: self.u8()?, conv: self.u16()?, ..Default::default() };
        self.rev = h.bc as u32;
        let v21 = h.bc >= 0x21;
        h.contents_addr = self.i32()?;
        h.strings_addr = self.i32()?;
        h.commands_addr = self.i32()?;
        h.raw_data_addr = self.i32()?;
        if v21 { h.raw_ext_addr = self.i32()?; }
        h.reloc_addr = self.i32()?;
        h.contents_len = self.i32()?;
        h.strings_len = self.i32()?;
        h.commands_len = self.i32()?;
        h.raw_data_len = self.i32()?;
        if v21 { h.raw_ext_len = self.i32()?; }
        h.reloc_len = self.i32()?;
        h.uninit_data_len = self.i32()?;
        h.uninit_cmd_len = self.i32()?;
        if h.bc >= 8 {
            h.flags = self.u8()?;
            self.align(2);
            h.address_count = self.u16()?;
        }
        Ok(h)
    }

    /// H3DRelocator.ToAbsolute
    pub fn to_absolute(&mut self, h: &Header) -> R<()> {
        let mut off = 0;
        while off < h.reloc_len {
            let at = (h.reloc_addr + off) as usize;
            let Some(b) = self.buf.get(at..at + 4) else { return Err("relocation table out of range".into()) };
            let value = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            let mut ptr = value & 0x1ff_ffff;
            let mut target = (value >> 25) & 0xf;
            let source = value >> 29;
            target = (target as i32 + legacy_diff(target, h.bc as i32)) as u32;
            if target != 1 { ptr <<= 2; }
            let addr = section_addr(h, source).wrapping_add(ptr) as usize;
            let add = section_addr(h, target);
            let Some(b) = self.buf.get_mut(addr..addr + 4) else { return Err(format!("relocated pointer 0x{addr:x} out of range")) };
            let v = u32::from_le_bytes([b[0], b[1], b[2], b[3]]).wrapping_add(add);
            b.copy_from_slice(&v.to_le_bytes());
            off += 4;
        }
        Ok(())
    }

    // ---------------------------------------------------------------- generic reader (BinaryDeserializer)

    pub fn read_value(&mut self, t: T, is_ref: bool) -> R<V> {
        Ok(match t {
            T::U8 => V::U8(self.u8()?),
            T::I8 => V::I8(self.u8()? as i8),
            T::U16 => V::U16(self.u16()?),
            T::I16 => V::I16(self.u16()? as i16),
            T::U32 => V::U32(self.u32()?),
            T::I32 => V::I32(self.i32()?),
            T::F32 => V::F32(self.f32()?),
            T::Bool => V::Bool(self.u32()? != 0),
            T::Vec2 => V::Vec2(self.floats::<2>()?),
            T::Vec3 => V::Vec3(self.floats::<3>()?),
            T::Vec4 => V::Vec4(self.floats::<4>()?),
            T::M33 => V::M33(Box::new(self.floats::<9>()?)),
            T::M34 => V::M34(Box::new(self.floats::<12>()?)),
            T::M44 => V::M44(Box::new(self.floats::<16>()?)),
            T::Rgba => { let b = self.bytes(4)?; V::Rgba([b[0], b[1], b[2], b[3]]) }
            T::Str => V::Str(self.read_string()?),
            T::List(_) | T::Array(_) => {
                let n = self.i32()?;
                V::N(self.read_list(t, false, n as i64)?)
            }
            T::Obj(c) => V::N(self.read_object(c, is_ref)?),
            T::IList | T::Object => return Err("unresolved TypeChoice".into()),
        })
    }

    pub fn read_object(&mut self, c: Cls, is_ref: bool) -> R<Id> {
        let info = c.info();
        if info.unsupported { return Err(format!("{} is not ported (no game BCH uses it)", info.name)); }
        let pos = self.pos as u32;
        let id = self.g.new_obj(c);
        if is_ref { self.objects.insert(pos, id); }
        for (fi, f) in info.fields.iter().enumerate() {
            if !f.ver_ok(self.rev) { continue; }
            let t = self.chosen_type(id, f);
            let inline = f.inline() || t.type_inline();
            let v = if t.is_value_type() || inline {
                if t.is_list() {
                    let len = match f.fixed { Some(n) => n as i64, None => self.i32()? as i64 };
                    V::N(self.read_list(t, f.range(), len)?)
                } else {
                    self.read_value(t, false)?
                }
            } else {
                self.read_reference(t, Some(f))?
            };
            if !v.is_null()
                && let Data::Obj(fields) = &mut self.g.node_mut(id).data { fields[fi] = v; }
            self.align(f.pad);
        }
        if info.custom { hooks::deserialize(self, id, c)?; }
        Ok(id)
    }

    fn chosen_type(&self, id: Id, f: &F) -> T {
        if let Some((field, opts)) = &f.choice {
            let tid = self.g.get(id, field).as_u32();
            if let Some(&(_, t)) = opts.iter().find(|(v, _)| *v == tid) { return t; }
        }
        f.t
    }

    fn elem(t: T) -> (El, bool) {
        match t { T::List(e) => (e, false), T::Array(e) => (e, true), _ => unreachable!() }
    }

    /// ReadList(Type, Range, Length)
    pub fn read_list(&mut self, t: T, range: bool, length: i64) -> R<Id> {
        let (el, array) = Self::elem(t);
        let ty = if array { Ty::Array(el) } else { Ty::List(el) };
        let mut seq = Seq::empty_for(el);
        let is_value = el.is_value();
        let track = el.is_class();
        let mut bits = 0u32;
        let mut index = 0i64;
        while (if range { self.pos as i64 } else { index }) < length {
            let position = self.pos;
            if el == El::Bool {
                if index & 0x1f == 0 { bits = self.u32()?; }
                let b = bits & 1 != 0;
                bits >>= 1;
                if let Seq::Bool(v) = &mut seq { v.push(b); }
                index += 1;
                continue;
            }
            match (&mut seq, el) {
                (Seq::U8(v), _) => v.push(self.u8()?),
                (Seq::I8(v), _) => v.push(self.u8()? as i8),
                (Seq::U16(v), _) => v.push(self.u16()?),
                (Seq::I16(v), _) => v.push(self.u16()? as i16),
                (Seq::U32(v), _) => v.push(self.u32()?),
                (Seq::I32(v), _) => v.push(self.i32()?),
                (Seq::F32(v), _) => v.push(self.f32()?),
                _ => {
                    let mut val = if is_value { self.read_value(el.t(), false)? } else { self.read_reference(el.t(), None)? };
                    if track {
                        match self.list_objs.get(&position) {
                            None => { self.list_objs.insert(position, val.clone()); }
                            Some(o) if range => val = o.clone(),
                            _ => {}
                        }
                    }
                    if let Seq::Vals(v) = &mut seq { v.push(val); }
                }
            }
            index += 1;
        }
        Ok(self.g.new_seq(ty, seq))
    }

    fn pointer(&mut self) -> R<u32> { self.u32() }

    fn read_length(&mut self, t: T, f: Option<&F>) -> R<i64> {
        if !t.is_list() { return Ok(0); }
        if let Some(n) = f.and_then(|f| f.fixed) { return Ok(n as i64); }
        if f.map(|f| f.short_before).unwrap_or(false) { return Ok(self.u16()? as i64); }
        Ok(self.i32()? as i64)
    }

    /// ReadReference(Type, Info)
    pub fn read_reference(&mut self, t: T, f: Option<&F>) -> R<V> {
        let before = f.map(|f| f.short_before).unwrap_or(false);
        let (addr, len) = if before {
            let l = self.read_length(t, f)?;
            (self.pointer()?, l)
        } else {
            let a = self.pointer()?;
            (a, self.read_length(t, f)?)
        };
        let range = f.map(|f| f.range()).unwrap_or(false);
        if f.map(|f| f.repeat()).unwrap_or(false) { self.pos += 4; }
        let list = t.is_list();
        if addr != 0 && (!list || len > 0) {
            if let Some(&o) = self.objects.get(&addr) {
                if list || matches!(t, T::Str) { return Err(format!("object at 0x{addr:x} read as {t:?}")); }
                return Ok(V::N(o));
            }
            let back = self.pos;
            self.pos = addr as usize;
            let v = if list { V::N(self.read_list(t, range, len)?) } else { self.read_value(t, true)? };
            self.pos = back;
            return Ok(v);
        }
        Ok(V::Null)
    }
}

pub fn legacy_diff(section: u32, bc: i32) -> i32 {
    if bc > 7 && bc < 0x21 && section >= 6 { -1 } else if bc < 7 && section >= 3 { 1 } else { 0 }
}

fn section_addr(h: &Header, s: u32) -> u32 {
    match s {
        0 => h.contents_addr as u32,
        1 => h.strings_addr as u32,
        2 | 3 => h.commands_addr as u32,
        4 | 5 | 6 | 8 => h.raw_data_addr as u32,
        7 => h.raw_data_addr as u32 | (1 << 31),
        9 | 10 | 11 | 13 => h.raw_ext_addr as u32,
        12 => h.raw_ext_addr as u32 | (1 << 31),
        _ => 0,
    }
}

/// H3D.Open: the scene root node
pub fn open(data: &[u8], g: &mut Graph) -> R<Id> {
    let mut de = De::new(data.to_vec(), g);
    let h = de.read_header()?;
    de.to_absolute(&h)?;
    let root = de.read_object(Cls::H3D, false)?;
    g_finish_open(de.g, root, &h);
    Ok(root)
}

fn g_finish_open(g: &mut Graph, root: Id, h: &Header) {
    g.set(root, "UninitShaderDataSize", V::I32(h.uninit_data_len));
    g.set(root, "UninitShaderCommandSize", V::I32(h.uninit_cmd_len));
    *g.ext_mut(root) = Ext::H3D { bc: h.bc, fc: h.fc, conv: h.conv, flags: h.flags };
}
